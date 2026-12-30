//! Installation-level resources: egress allowlist, data plane nodes, snapshot signing
//! key (ADR-0020). Installation administrator only, except the client access that every
//! signed-in user reads (ADR-0033).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;

use crate::audit::{self, Event};
use crate::auth::Principal;
use crate::crypto::{new_id, new_token};
use crate::egress::InstallationSettings;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, no_content, page, parse_body, plain_name, resource,
    ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;

pub const NODE_TOKEN_PREFIX: &str = "lgw_node_";

/// Vault context of a node's key for the snapshot `secrets` (ADR-0032).
pub fn node_key_context(node_id: &str) -> String {
    format!("node-secrets-key:{node_id}")
}

pub async fn get_settings(
    State(state): State<Arc<AppState>>,
    who: Principal,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let row = sqlx::query("SELECT settings, settings_revision FROM installation")
        .fetch_one(&state.pool)
        .await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("settings_revision")?,
        None,
        None,
        row.try_get("settings")?,
    ))
}

pub async fn put_settings(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let mut settings: InstallationSettings = parse_body(body)?;
    settings.validate_and_normalize()?;
    let mut tx = state.pool.begin().await?;
    let revision: i64 = sqlx::query_scalar("SELECT settings_revision FROM installation FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    check_if_match(&headers, revision)?;
    let value = serde_json::to_value(&settings).map_err(|_| ApiError::internal())?;
    sqlx::query("UPDATE installation SET settings = $1, settings_revision = settings_revision + 1")
        .bind(&value)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("installation.settings_updated", "installation").reason(reason.as_deref()),
    )
    .await?;
    tx.commit().await?;
    // The trusted proxies apply here at once (ADR-0040).
    state.access.set_proxies(&settings);
    // So does the origin of the gateway in the console's Content-Security-Policy (ADR-0037).
    state.console.set_gateway(&settings);
    // The ledger drops what is past a shorter retention at its next hourly run.
    state.retention.set(settings.retention_months());
    // The limit without contact and the egress rules reach the nodes in the snapshot.
    state.config_changed();
    Ok(resource(StatusCode::OK, revision + 1, None, None, value))
}

/// `GET /installation/client-access`: the address clients call, for every signed-in user
/// to configure CLIs and applications (ADR-0033).
pub async fn get_client_access(
    State(state): State<Arc<AppState>>,
    _who: Principal,
) -> ApiResult<Json<Value>> {
    let settings = load_settings(&state).await?;
    Ok(Json(json!({ "gateway_url": settings.gateway_url })))
}

pub async fn load_settings(state: &AppState) -> ApiResult<InstallationSettings> {
    let v: Value = sqlx::query_scalar("SELECT settings FROM installation")
        .fetch_one(&state.pool)
        .await?;
    serde_json::from_value(v).map_err(|_| ApiError::internal())
}

/// The nodes with their active receipt key, as [`node_json`] reads them.
pub const NODES: &str = "SELECT n.*, k.kid AS receipt_kid, k.registered_at AS receipt_registered_at
     FROM nodes n LEFT JOIN receipt_keys k ON k.node_id = n.id AND k.retired_at IS NULL";

pub fn node_json(r: &PgRow) -> ApiResult<Value> {
    let receipt_key = match r.try_get::<Option<String>, _>("receipt_kid")? {
        Some(kid) => json!({
            "kid": kid,
            "registered_at": ts(r.try_get("receipt_registered_at")?),
        }),
        None => Value::Null,
    };
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "name": r.try_get::<String, _>("name")?,
        "prefix": r.try_get::<String, _>("prefix")?,
        "revoked": r.try_get::<Option<time::OffsetDateTime>, _>("revoked_at")?.is_some(),
        "last_seen_at": ts_opt(r.try_get("last_seen_at")?),
        "applied_snapshot_version": r.try_get::<Option<i64>, _>("applied_snapshot_version")?,
        "reads_credentials": r.try_get::<Option<Vec<u8>>, _>("secrets_key_enc")?.is_some(),
        "receipt_key": receipt_key,
        "receipt_key_rotation_requested": r.try_get::<bool, _>("receipt_key_rotation_requested")?,
    }))
}

pub async fn list_nodes(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_installation_admin()?;
    let limit = p.limit()?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{NODES} WHERE ($1::text IS NULL OR n.id > $1) ORDER BY n.id LIMIT $2"
    )))
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(node_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeInput {
    name: String,
}

pub async fn create_node(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let fingerprint = format!("POST /installation/nodes {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: NodeInput = parse_body(body)?;
        if input.name.trim().is_empty() || input.name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &input.name)?;
        let t = new_token(NODE_TOKEN_PREFIX);
        let id = new_id("node");
        // The token is never stored: the key derived from it is, sealed.
        let key = lgw_config::secrets::NodeKey::from_token(&t.secret);
        let sealed_key = state.vault.seal(&node_key_context(&id), &key.to_bytes());
        let mut tx = state.pool.begin().await?;
        let row = sqlx::query(
            "INSERT INTO nodes (id, name, token_hash, prefix, secrets_key_enc)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING *, NULL::text AS receipt_kid, NULL::timestamptz AS receipt_registered_at",
        )
        .bind(&id)
        .bind(input.name.trim())
        .bind(&t.hash)
        .bind(&t.prefix)
        .bind(&sealed_key)
        .fetch_one(&mut *tx)
        .await?;
        audit::write(
            &mut tx,
            &who,
            Event::new("node.created", "node").resource(&id),
        )
        .await?;
        tx.commit().await?;
        // The new node is a recipient of the provider credentials.
        state.config_changed();
        let mut body = node_json(&row)?;
        body["token"] = Value::String(t.secret);
        Ok(resource(
            StatusCode::CREATED,
            1,
            None,
            Some(format!("/admin/v1/installation/nodes/{id}")),
            body,
        ))
    })
    .await
}

pub async fn revoke_node(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(node_id): Path<String>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let mut tx = state.pool.begin().await?;
    let n = sqlx::query(
        "UPDATE nodes SET revoked_at = now(), updated_at = now(),
            receipt_key_rotation_requested = false
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(&node_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    // Whoever holds the token of a revoked node signs no more receipts dated from now on.
    crate::receipt_keys::retire_active(&mut tx, &node_id).await?;
    audit::write(
        &mut tx,
        &who,
        Event::new("node.revoked", "node").resource(&node_id),
    )
    .await?;
    tx.commit().await?;
    // The next snapshots no longer carry the credentials for this node.
    state.config_changed();
    Ok(no_content(None))
}

pub async fn signing_key(
    State(state): State<Arc<AppState>>,
    who: Principal,
) -> ApiResult<Json<Value>> {
    who.require_installation_admin()?;
    let public: Vec<u8> = sqlx::query_scalar("SELECT signing_public_key FROM installation")
        .fetch_one(&state.pool)
        .await?;
    let key: [u8; 32] = public.try_into().map_err(|_| ApiError::internal())?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key).map_err(|_| ApiError::internal())?;
    Ok(Json(json!({
        "algorithm": "ed25519",
        "public_key": lgw_config::signing::encode_public_key(&key),
    })))
}
