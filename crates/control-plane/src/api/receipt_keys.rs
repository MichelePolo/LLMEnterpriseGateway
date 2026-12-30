//! Receipt keys in the Admin API (ADR-0061): the public key set, the list with the nodes,
//! rotation and revocation.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

use crate::api::installation::{NODES, node_json};
use crate::audit::{self, Event};
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, change_reason, page, parse_body, parse_ts, ts};
use crate::receipt_keys::{is_kid, node_revoked};
use crate::state::AppState;

/// `GET /receipt-keys`: the JWK Set that verifies receipts, without login. Ids and names of
/// the nodes stay out.
pub async fn key_set(State(state): State<Arc<AppState>>) -> ApiResult<Response> {
    let rows = sqlx::query(
        "SELECT kid, public_key, registered_at, retired_at, revoked_at, revocation_reason
         FROM receipt_keys ORDER BY registered_at DESC, kid DESC",
    )
    .fetch_all(&state.pool)
    .await?;
    let keys = rows.iter().map(jwk).collect::<ApiResult<Vec<_>>>()?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/jwk-set+json"),
            (header::CACHE_CONTROL, "public, max-age=60"),
        ],
        json!({ "keys": keys }).to_string(),
    )
        .into_response())
}

/// `iat`, `exp` and `revoked` are those of the historical keys of OpenID Federation 1.0.
fn jwk(r: &PgRow) -> ApiResult<Value> {
    let unix = |t: OffsetDateTime| t.unix_timestamp();
    let mut out = json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": URL_SAFE_NO_PAD.encode(r.try_get::<Vec<u8>, _>("public_key")?),
        "kid": r.try_get::<String, _>("kid")?,
        "use": "sig",
        "iat": unix(r.try_get("registered_at")?),
    });
    if let Some(t) = r.try_get::<Option<OffsetDateTime>, _>("retired_at")? {
        out["exp"] = json!(unix(t));
    }
    if let Some(t) = r.try_get::<Option<OffsetDateTime>, _>("revoked_at")? {
        out["revoked"] = json!({
            "revoked_at": unix(t),
            "reason": r.try_get::<Option<String>, _>("revocation_reason")?,
        });
    }
    Ok(out)
}

const KEYS: &str = "SELECT k.*, n.name AS node_name FROM receipt_keys k
     JOIN nodes n ON n.id = k.node_id";

/// `ReceiptKey` of the contract.
fn key_json(r: &PgRow) -> ApiResult<Value> {
    let retired: Option<OffsetDateTime> = r.try_get("retired_at")?;
    let revoked: Option<OffsetDateTime> = r.try_get("revoked_at")?;
    let mut out = json!({
        "kid": r.try_get::<String, _>("kid")?,
        "node_id": r.try_get::<String, _>("node_id")?,
        "node_name": r.try_get::<String, _>("node_name")?,
        "status": match (retired, revoked) {
            (_, Some(_)) => "revoked",
            (Some(_), None) => "retired",
            (None, None) => "active",
        },
        "registered_at": ts(r.try_get("registered_at")?),
    });
    if let Some(t) = retired {
        out["retired_at"] = json!(ts(t));
    }
    if let Some(t) = revoked {
        out["revoked_at"] = json!(ts(t));
        out["revocation_reason"] = json!(r.try_get::<Option<String>, _>("revocation_reason")?);
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
pub struct KeyQuery {
    #[serde(flatten)]
    page: PageParams,
    node_id: Option<String>,
}

/// `GET /installation/receipt-keys`.
pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(q): Query<KeyQuery>,
) -> ApiResult<Json<Value>> {
    who.require_installation_admin()?;
    let limit = q.page.limit()?;
    // The cursor holds the position of the last item: its time and `kid`, unique.
    let after = match q.page.after()? {
        None => None,
        Some(c) => {
            let (t, kid) = c
                .split_once('|')
                .ok_or_else(|| ApiError::validation("/cursor", "invalid cursor"))?;
            Some((parse_ts("/cursor", t)?, kid.to_string()))
        }
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{KEYS} WHERE ($1::text IS NULL OR k.node_id = $1)
           AND ($2::timestamptz IS NULL OR (k.registered_at, k.kid) < ($2, $3))
         ORDER BY k.registered_at DESC, k.kid DESC LIMIT $4"
    )))
    .bind(&q.node_id)
    .bind(after.as_ref().map(|a| a.0))
    .bind(after.as_ref().map(|a| a.1.clone()))
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for r in &rows {
        ids.push(format!(
            "{}|{}",
            ts(r.try_get("registered_at")?),
            r.try_get::<String, _>("kid")?
        ));
        items.push(key_json(r)?);
    }
    Ok(Json(page(items, ids, limit)))
}

/// `POST /installation/nodes/{node_id}/receipt-key/rotate`: the node does the work, at its
/// next snapshot request.
pub async fn rotate(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let mut tx = state.pool.begin().await?;
    let (revoked, requested): (bool, bool) = sqlx::query_as(
        "SELECT revoked_at IS NOT NULL, receipt_key_rotation_requested FROM nodes
         WHERE id = $1 FOR UPDATE",
    )
    .bind(&node_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    if revoked {
        return Err(node_revoked());
    }
    if !requested {
        sqlx::query(
            "UPDATE nodes SET receipt_key_rotation_requested = true, updated_at = now()
             WHERE id = $1",
        )
        .bind(&node_id)
        .execute(&mut *tx)
        .await?;
        audit::write(
            &mut tx,
            &who,
            Event::new("receipt_key.rotation_requested", "node")
                .resource(&node_id)
                .reason(change_reason(&headers).as_deref()),
        )
        .await?;
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{NODES} WHERE n.id = $1")))
        .bind(&node_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(node_json(&row)?)).into_response())
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RevocationReason {
    Compromised,
    Unspecified,
}

impl RevocationReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Compromised => "compromised",
            Self::Unspecified => "unspecified",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revocation {
    reason: RevocationReason,
}

/// `POST /installation/receipt-keys/{kid}/revoke`: from now on no receipt of this key is
/// valid, not even the old ones.
pub async fn revoke(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(kid): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_installation_admin()?;
    let input: Revocation = parse_body(body)?;
    if !is_kid(&kid) {
        return Err(ApiError::not_found());
    }
    let mut tx = state.pool.begin().await?;
    // The lock on the node first, like every change to its keys.
    let node: String = sqlx::query_scalar(
        "SELECT id FROM nodes WHERE id = (SELECT node_id FROM receipt_keys WHERE kid = $1)
         FOR UPDATE",
    )
    .bind(&kid)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    // Whether it was active until now; nothing when it was already revoked.
    let was_active: Option<bool> = sqlx::query_scalar(
        "UPDATE receipt_keys k SET revoked_at = clock_timestamp(), revocation_reason = $2,
            retired_at = coalesce(k.retired_at, clock_timestamp())
         FROM (SELECT kid, retired_at FROM receipt_keys WHERE kid = $1) old
         WHERE k.kid = old.kid AND k.revoked_at IS NULL
         RETURNING old.retired_at IS NULL",
    )
    .bind(&kid)
    .bind(input.reason.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    if was_active == Some(true) {
        // A rotation asked before the revocation does not let the node back in.
        sqlx::query(
            "UPDATE nodes SET receipt_key_rotation_requested = false, updated_at = now()
             WHERE id = $1 AND receipt_key_rotation_requested",
        )
        .bind(&node)
        .execute(&mut *tx)
        .await?;
    }
    if was_active.is_some() {
        audit::write(
            &mut tx,
            &who,
            Event::new("receipt_key.revoked", "receipt_key")
                .resource(&kid)
                .reason(change_reason(&headers).as_deref()),
        )
        .await?;
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{KEYS} WHERE k.kid = $1")))
        .bind(&kid)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(key_json(&row)?))
}
