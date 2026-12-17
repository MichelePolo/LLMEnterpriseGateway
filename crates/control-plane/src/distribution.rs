//! Snapshot distribution to data plane nodes (spec/openapi/distribution.yaml): pull with
//! long polling, node token, signed body.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use lgw_config::signing::{APPLIED_VERSION_HEADER, SIGNATURE_HEADER, VERSION_HEADER};
use serde::Deserialize;

use crate::crypto::hash_token;
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, Published};

#[derive(Deserialize)]
pub struct WaitQuery {
    wait: Option<u64>,
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// The id of the node whose `lgw_node_...` token is in `Authorization`.
pub async fn authenticate_node(state: &AppState, headers: &HeaderMap) -> ApiResult<String> {
    let token = bearer(headers)
        .filter(|t| t.starts_with(crate::api::installation::NODE_TOKEN_PREFIX))
        .ok_or_else(ApiError::unauthorized)?;
    sqlx::query_scalar("SELECT id FROM nodes WHERE token_hash = $1 AND revoked_at IS NULL")
        .bind(hash_token(token))
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ApiError::unauthorized)
}

fn snapshot_response(p: &Published) -> Response {
    let mut res = (StatusCode::OK, p.body.clone()).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Ok(v) = HeaderValue::from_str(&p.etag) {
        h.insert(header::ETAG, v);
    }
    h.insert(VERSION_HEADER, HeaderValue::from(p.version));
    if let Ok(v) = HeaderValue::from_str(&p.signature) {
        h.insert(SIGNATURE_HEADER, v);
    }
    res
}

fn not_modified(p: &Published) -> Response {
    let mut res = StatusCode::NOT_MODIFIED.into_response();
    if let Ok(v) = HeaderValue::from_str(&p.etag) {
        res.headers_mut().insert(header::ETAG, v);
    }
    res
}

pub async fn snapshot(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<WaitQuery>,
) -> ApiResult<Response> {
    let node_id = authenticate_node(&state, &headers).await?;
    let applied: Option<i64> = headers
        .get(APPLIED_VERSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0);
    sqlx::query(
        "UPDATE nodes SET last_seen_at = now(),
            applied_snapshot_version = GREATEST(coalesce(applied_snapshot_version, 0), coalesce($2, 0))
         WHERE id = $1",
    )
    .bind(&node_id)
    .bind(applied)
    .execute(&state.pool)
    .await?;
    if let Some(v) = applied {
        sqlx::query("INSERT INTO node_applications (node_id, snapshot_version) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(&node_id)
            .bind(v)
            .execute(&state.pool)
            .await?;
    }

    let wait = q.wait.unwrap_or(30);
    if wait > 30 {
        return Err(ApiError::validation("/wait", "between 0 and 30 seconds"));
    }
    let known = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut rx = state.published.clone();
    let current = rx.borrow_and_update().clone();
    let Some(current) = current else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_snapshot",
            "No snapshot compiled yet; retry.",
        ));
    };
    if known.as_deref() != Some(current.etag.as_str()) {
        return Ok(snapshot_response(&current));
    }
    // Long poll: answer as soon as a new snapshot is published, or 304 at the deadline or
    // when the control plane stops (the node polls again on its own).
    let changed = tokio::select! {
        r = tokio::time::timeout(Duration::from_secs(wait), rx.changed()) => matches!(r, Ok(Ok(()))),
        () = state.stopping() => false,
    };
    let latest = rx.borrow().clone();
    match latest {
        Some(p) if changed && p.etag != current.etag => Ok(snapshot_response(&p)),
        _ => Ok(not_modified(&current)),
    }
}
