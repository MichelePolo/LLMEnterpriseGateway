//! Recorded payloads for payload readers: a list of metadata per organization and the
//! content of one request, decrypted for the answer only. Every read of a content, allowed
//! or not, goes into the audit log.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

use crate::audit::{self, Event};
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, page, parse_ts, ts};
use crate::payload_store::{data_key, payload_context};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(flatten)]
    page: PageParams,
    project_id: Option<String>,
    key_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

const SUMMARY_COLUMNS: &str = "request_id, organization_id, project_id, api_key_id, captured_at,
    expires_at, model, dialect, stream, status, http_status, redacted, size_bytes";

fn summary(r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "request_id": r.try_get::<String, _>("request_id")?,
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "project_id": r.try_get::<String, _>("project_id")?,
        "key_id": r.try_get::<String, _>("api_key_id")?,
        "captured_at": ts(r.try_get("captured_at")?),
        "expires_at": ts(r.try_get("expires_at")?),
        "model": r.try_get::<String, _>("model")?,
        "dialect": r.try_get::<String, _>("dialect")?,
        "stream": r.try_get::<bool, _>("stream")?,
        "status": r.try_get::<String, _>("status")?,
        "http_status": r.try_get::<Option<i32>, _>("http_status")?,
        "redacted": r.try_get::<bool, _>("redacted")?,
        "size_bytes": r.try_get::<i64, _>("size_bytes")?,
    }))
}

/// Checks the payload reader permission: 404 for a non-member, 403 for a member without it.
async fn require_reader(state: &AppState, who: &Principal, org: &str) -> ApiResult<()> {
    let access = who
        .org_access(state, org)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if access.payload_reader {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// `GET /organizations/{org}/payloads`, newest first.
pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Response> {
    require_reader(&state, &who, &org_id).await?;
    let limit = q.page.limit()?;
    // The cursor holds the position of the last item: its time and request id.
    let after = match q.page.after()? {
        None => None,
        Some(c) => {
            let (t, id) = c
                .split_once('|')
                .ok_or_else(|| ApiError::validation("/cursor", "invalid cursor"))?;
            Some((parse_ts("/cursor", t)?, id.to_string()))
        }
    };
    let from = q
        .from
        .as_deref()
        .map(|t| parse_ts("/from", t))
        .transpose()?;
    let to = q.to.as_deref().map(|t| parse_ts("/to", t)).transpose()?;
    let sql = format!(
        "SELECT {SUMMARY_COLUMNS} FROM payloads
         WHERE organization_id = $1 AND expires_at > now()
           AND ($2::text IS NULL OR project_id = $2) AND ($3::text IS NULL OR api_key_id = $3)
           AND ($4::timestamptz IS NULL OR captured_at >= $4)
           AND ($5::timestamptz IS NULL OR captured_at < $5)
           AND ($6::timestamptz IS NULL OR (captured_at, request_id) < ($6, $7))
         ORDER BY captured_at DESC, request_id DESC LIMIT $8"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&org_id)
        .bind(&q.project_id)
        .bind(&q.key_id)
        .bind(from)
        .bind(to)
        .bind(after.as_ref().map(|a| a.0))
        .bind(after.as_ref().map(|a| a.1.clone()))
        .bind(limit + 1)
        .fetch_all(&state.pool)
        .await?;
    let mut items = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for r in &rows {
        let at: OffsetDateTime = r.try_get("captured_at")?;
        ids.push(format!(
            "{}|{}",
            ts(at),
            r.try_get::<String, _>("request_id")?
        ));
        items.push(summary(r)?);
    }
    Ok(Json(page(items, ids, limit)).into_response())
}

/// `GET /payloads/{request_id}`.
pub async fn read(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(request_id): Path<String>,
) -> ApiResult<Response> {
    let sql = format!(
        "SELECT {SUMMARY_COLUMNS}, sealed FROM payloads WHERE request_id = $1 AND expires_at > now()"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&request_id)
        .fetch_optional(&state.pool)
        .await?;
    let mut conn = state.pool.acquire().await?;
    let Some(row) = row else {
        let e = Event::new("payload.read", "payload")
            .resource(&request_id)
            .outcome("failed");
        audit::write(&mut conn, &who, e).await?;
        return Err(ApiError::not_found());
    };
    let org: String = row.try_get("organization_id")?;
    let project: String = row.try_get("project_id")?;
    let event = Event::new("payload.read", "payload")
        .resource(&request_id)
        .org(&org)
        .project(&project);
    if let Err(e) = require_reader(&state, &who, &org).await {
        audit::write(&mut conn, &who, event.outcome("denied")).await?;
        // Not a reader here: the request might as well not exist.
        return Err(if e.status == 403 {
            ApiError::not_found()
        } else {
            e
        });
    }
    let key = data_key(&mut conn, &state.vault, &org).await?;
    let sealed: Vec<u8> = row.try_get("sealed")?;
    let content: Value = key
        .open(&payload_context(&org, &request_id), &sealed)
        .ok()
        .and_then(|plain| serde_json::from_slice(&plain).ok())
        .ok_or_else(|| {
            tracing::error!(
                request_id,
                "payload does not decrypt with its organization key"
            );
            ApiError::internal()
        })?;
    audit::write(&mut conn, &who, event).await?;
    let mut body = summary(&row)?;
    for k in ["redactions", "request", "response"] {
        if let Some(v) = content.get(k) {
            body[k] = v.clone();
        }
    }
    let mut res = Json(body).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
