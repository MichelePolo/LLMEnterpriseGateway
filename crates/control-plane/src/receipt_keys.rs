//! The keys the nodes sign receipts with (ADR-0061): registration, state, retirement. The
//! control plane has only the public part; the private one never leaves the node.
//!
//! Whatever changes the keys of a node locks its row in `nodes` first, so a registration, a
//! rotation and a revocation of the same node happen one after the other.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use lgw_config::signed_receipt::{thumbprint, verify_registration};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::audit::{self, Event};
use crate::distribution::{authenticate_node, node_token};
use crate::error::{ApiError, ApiResult};
use crate::http::no_content;
use crate::state::AppState;

/// The `kid` of the key a node signs with, in its snapshot requests.
pub const KEY_HEADER: &str = "x-gateway-receipt-key";
/// The state of that key, in the answers.
pub const STATUS_HEADER: &str = "x-gateway-receipt-key-status";
/// Largest body of a registration: the proof is at most 2048 characters.
pub const MAX_BODY: usize = 8 * 1024;

/// The shape of a `kid`: 32 bytes in base64url.
pub fn is_kid(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    proof: String,
}

fn refused(node_id: &str, kid: &str, why: &'static str) -> ApiError {
    tracing::warn!(node = %node_id, kid, why, "receipt key refused");
    ApiError::conflict(
        "receipt_key_refused",
        "This key was retired or revoked, or belongs to another node, or the last key of this \
         node was revoked and no administrator asked for a new one.",
    )
}

/// `PUT /distribution/v1/receipt-key`: the node proves it holds the key, and from now on it
/// is its only active one.
pub async fn register(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let node_id = authenticate_node(&state, &headers).await?;
    let token = node_token(&headers).ok_or_else(ApiError::unauthorized)?;
    let input: Registration = serde_json::from_slice(&body)
        .map_err(|e| ApiError::validation("", format!("expected a registration: {e}")))?;
    let key = verify_registration(&input.proof, token).map_err(|reason| {
        tracing::warn!(node = %node_id, reason = reason.as_str(), "receipt key registration refused");
        ApiError::unprocessable(
            "receipt_key_proof_invalid",
            "The proof of possession is not valid for this node.",
        )
    })?;
    let kid = thumbprint(&key);

    let mut tx = state.pool.begin().await?;
    // The node may have been revoked since it was authenticated.
    let live: Option<String> = sqlx::query_scalar(
        "SELECT name FROM nodes WHERE id = $1 AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(&node_id)
    .fetch_optional(&mut *tx)
    .await?;
    if live.is_none() {
        return Err(ApiError::unauthorized());
    }
    let known: Option<bool> = sqlx::query_scalar(
        "SELECT node_id = $2 AND retired_at IS NULL FROM receipt_keys WHERE kid = $1",
    )
    .bind(&kid)
    .bind(&node_id)
    .fetch_optional(&mut *tx)
    .await?;
    match known {
        Some(true) => return Ok(no_content(None)),
        Some(false) => {
            return Err(refused(
                &node_id,
                &kid,
                "retired, revoked or of another node",
            ));
        }
        None => {}
    }
    // Whoever copied a revoked key may hold the node token too: only an administrator says
    // when the node can sign again. Read after the lock, so a revocation just committed
    // counts.
    let awaits_admin: bool = sqlx::query_scalar(
        "SELECT NOT n.receipt_key_rotation_requested AND coalesce(
            (SELECT k.revoked_at IS NOT NULL FROM receipt_keys k WHERE k.node_id = n.id
             ORDER BY k.registered_at DESC, k.kid DESC LIMIT 1), false)
         FROM nodes n WHERE n.id = $1",
    )
    .bind(&node_id)
    .fetch_one(&mut *tx)
    .await?;
    if awaits_admin {
        return Err(refused(
            &node_id,
            &kid,
            "the last key was revoked and no rotation was requested",
        ));
    }
    let replaced = retire_active(&mut tx, &node_id).await?;
    let inserted = sqlx::query(
        "INSERT INTO receipt_keys (kid, public_key, node_id) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&kid)
    .bind(key.to_bytes().to_vec())
    .bind(&node_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // Another node registered the same key in this very moment.
    if inserted == 0 {
        return Err(refused(&node_id, &kid, "just registered by another node"));
    }
    sqlx::query("UPDATE nodes SET receipt_key_rotation_requested = false WHERE id = $1")
        .bind(&node_id)
        .execute(&mut *tx)
        .await?;
    let reason = replaced.map(|old| format!("replaces {old}"));
    audit::write_as(
        &mut tx,
        &json!({"type": "node", "id": node_id, "email": null}),
        None,
        Event::new("receipt_key.registered", "receipt_key")
            .resource(&kid)
            .reason(reason.as_deref()),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(node = %node_id, kid, "receipt key registered");
    Ok(no_content(None))
}

/// Retires the active key of a node, if it has one, and returns its `kid`. The caller holds
/// the lock on the node.
pub async fn retire_active(conn: &mut PgConnection, node_id: &str) -> ApiResult<Option<String>> {
    Ok(sqlx::query_scalar(
        "UPDATE receipt_keys SET retired_at = clock_timestamp()
         WHERE node_id = $1 AND retired_at IS NULL RETURNING kid",
    )
    .bind(node_id)
    .fetch_optional(conn)
    .await?)
}

/// The state of the key a node named in its request, as it is now. `None` when it named
/// none.
pub async fn status(
    state: &AppState,
    node_id: &str,
    headers: &HeaderMap,
) -> ApiResult<Option<HeaderValue>> {
    let Some(kid) = headers
        .get(KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|k| is_kid(k))
    else {
        return Ok(None);
    };
    let status: String = sqlx::query_scalar(
        "SELECT CASE
            WHEN n.receipt_key_rotation_requested THEN 'rotate'
            WHEN k.kid IS NULL THEN 'unknown'
            WHEN k.node_id = n.id AND k.retired_at IS NULL THEN 'active'
            ELSE 'retired' END
         FROM nodes n LEFT JOIN receipt_keys k ON k.kid = $2 WHERE n.id = $1",
    )
    .bind(node_id)
    .bind(kid)
    .fetch_one(&state.pool)
    .await?;
    HeaderValue::try_from(status)
        .map(Some)
        .map_err(|_| ApiError::internal())
}

/// `409` for a node that was revoked.
pub fn node_revoked() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "node_revoked",
        "The node was revoked: it cannot register a key.",
    )
}
