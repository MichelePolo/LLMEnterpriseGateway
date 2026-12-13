//! `Idempotency-Key` on creation requests: a retry with the same key returns the first
//! result for 24 hours. The stored response can hold a secret shown once (a new key or
//! token), so it is sealed with the master key and bound to the access token that made
//! the request.

use std::future::Future;

use axum::body::to_bytes;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

const KEPT_HEADERS: [&str; 3] = ["etag", "location", "x-gateway-config-version"];

/// Runs `create` at most once per (access token, key): another token of the same user,
/// even one derived from it, never sees the stored response. `fingerprint` identifies the request
/// (method, path and body): the same key with another request gives 422.
pub async fn run<F, Fut>(
    state: &AppState,
    who: &Principal,
    headers: &HeaderMap,
    fingerprint: &str,
    create: F,
) -> ApiResult<Response>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ApiResult<Response>>,
{
    let Some(key) = headers.get("idempotency-key").and_then(|v| v.to_str().ok()) else {
        return create().await;
    };
    if key.is_empty() || key.len() > 255 {
        return Err(ApiError::validation(
            "/Idempotency-Key",
            "1 to 255 characters",
        ));
    }
    let request_hash = hex::encode(Sha256::digest(fingerprint.as_bytes()));
    sqlx::query(
        "DELETE FROM idempotency_keys WHERE token_id = $1 AND key = $2
         AND created_at < now() - interval '24 hours'",
    )
    .bind(who.credential_id())
    .bind(key)
    .execute(&state.pool)
    .await?;
    let inserted = sqlx::query(
        "INSERT INTO idempotency_keys (token_id, key, request_hash) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(who.credential_id())
    .bind(key)
    .bind(&request_hash)
    .execute(&state.pool)
    .await?
    .rows_affected()
        == 1;
    let context = format!("idempotency:{}:{key}", who.credential_id());
    if !inserted {
        let row = sqlx::query(
            "SELECT request_hash, status, response_enc FROM idempotency_keys
             WHERE token_id = $1 AND key = $2",
        )
        .bind(who.credential_id())
        .bind(key)
        .fetch_one(&state.pool)
        .await?;
        if row.try_get::<String, _>("request_hash")? != request_hash {
            return Err(ApiError::unprocessable(
                "idempotency_key_reused",
                "This Idempotency-Key was used for a different request.",
            ));
        }
        let (Some(status), Some(sealed)) = (
            row.try_get::<Option<i32>, _>("status")?,
            row.try_get::<Option<Vec<u8>>, _>("response_enc")?,
        ) else {
            return Err(ApiError::conflict(
                "idempotency_in_progress",
                "A request with this Idempotency-Key is still running.",
            ));
        };
        let stored: Value = state
            .vault
            .open(&context, &sealed)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(ApiError::internal)?;
        return Ok(replay(status, &stored));
    }
    let res = match create().await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    };
    let status = res.status();
    if status.is_server_error() {
        // Let the client retry a failure that was not its fault.
        sqlx::query("DELETE FROM idempotency_keys WHERE token_id = $1 AND key = $2")
            .bind(who.credential_id())
            .bind(key)
            .execute(&state.pool)
            .await?;
        return Ok(res);
    }
    let (parts, body) = res.into_parts();
    let bytes = to_bytes(body, 1 << 20)
        .await
        .map_err(|_| ApiError::internal())?;
    let kept: serde_json::Map<String, Value> = KEPT_HEADERS
        .iter()
        .filter_map(|h| {
            parts
                .headers
                .get(*h)
                .and_then(|v| v.to_str().ok())
                .map(|v| ((*h).to_string(), Value::String(v.to_string())))
        })
        .collect();
    let content_type = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let stored = json!({
        "headers": kept,
        "content_type": content_type,
        "body": String::from_utf8_lossy(&bytes),
    });
    sqlx::query(
        "UPDATE idempotency_keys SET status = $3, response_enc = $4 WHERE token_id = $1 AND key = $2",
    )
    .bind(who.credential_id())
    .bind(key)
    .bind(i32::from(status.as_u16()))
    .bind(state.vault.seal(&context, stored.to_string().as_bytes()))
    .execute(&state.pool)
    .await?;
    Ok(Response::from_parts(parts, axum::body::Body::from(bytes)))
}

fn replay(status: i32, stored: &Value) -> Response {
    let status = u16::try_from(status)
        .ok()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .unwrap_or(StatusCode::OK);
    let body = stored["body"].as_str().unwrap_or_default().to_string();
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(
        stored["content_type"]
            .as_str()
            .unwrap_or("application/json"),
    ) {
        h.insert("content-type", ct);
    }
    if let Some(kept) = stored["headers"].as_object() {
        for (k, v) in kept {
            if let (Ok(name), Some(Ok(value))) = (
                HeaderName::from_bytes(k.as_bytes()),
                v.as_str().map(HeaderValue::from_str),
            ) {
                h.insert(name, value);
            }
        }
    }
    h.insert("idempotency-replayed", HeaderValue::from_static("true"));
    res
}
