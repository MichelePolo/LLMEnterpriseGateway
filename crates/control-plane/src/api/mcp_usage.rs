//! `GET /usage/mcp` and `GET /usage/mcp-calls` (ADR-0064): the calls to MCP servers from
//! the ledger, aggregated and one by one, with the scope of `GET /usage`. They have no
//! cost, and what was asked or answered is not stored.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

use crate::api::receipts::{MAX_RANGE, after_event};
use crate::api::usage::{Period, dimensions, scope, window};
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, page, ts};
use crate::state::AppState;

const DIMENSIONS: [(&str, &str); 4] = [
    ("project", "project_id"),
    ("key", "api_key_id"),
    ("server", "server_id"),
    ("item", "item"),
];

const STATUSES: [&str; 6] = [
    "success",
    "tool_error",
    "input_required",
    "denied",
    "error",
    "client_aborted",
];

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    organization_id: Option<String>,
    project_id: Option<String>,
    key_id: Option<String>,
    server_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    granularity: Option<String>,
    group_by: Option<String>,
}

pub async fn usage(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(q): Query<UsageQuery>,
) -> ApiResult<Json<Value>> {
    let period = Period::parse(q.from.as_deref(), q.to.as_deref(), q.granularity.as_deref())?;
    let dims = dimensions(q.group_by.as_deref(), &DIMENSIONS)?;
    let scope = scope(
        &state,
        &who,
        q.organization_id.as_deref(),
        q.project_id.as_deref(),
    )
    .await?;
    let table = if period.daily {
        "mcp_daily"
    } else {
        "mcp_hourly"
    };
    let (start, end, unit) = (period.start, period.end, period.unit);
    let columns: String = dims.iter().map(|(_, c)| format!(", {c}")).collect();
    // Table and column names come from the fixed lists above, values only from binds.
    let sql = format!(
        "SELECT {start} AS start_at, {end} AS end_at{columns},
            sum(calls)::bigint AS calls, sum(errors)::bigint AS errors,
            sum(denied)::bigint AS denied,
            round(sum(duration_ms) / nullif(sum(reached), 0))::bigint AS average_duration_ms
         FROM {table}
         WHERE (organization_id = ANY($1) OR project_id = ANY($2))
           AND bucket >= date_trunc('{unit}', $3::timestamptz, 'UTC') AND bucket < $4
           AND ($5::text IS NULL OR project_id = $5)
           AND ($6::text IS NULL OR api_key_id = $6)
           AND ($7::text IS NULL OR server_id = $7)
         GROUP BY 1, 2{columns} ORDER BY 1{columns}"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&scope.orgs)
        .bind(&scope.projects)
        .bind(period.from)
        .bind(period.to)
        .bind(&q.project_id)
        .bind(&q.key_id)
        .bind(&q.server_id)
        .fetch_all(&state.pool)
        .await?;
    let mut buckets = Vec::with_capacity(rows.len());
    for r in &rows {
        let mut group = Map::new();
        for (name, column) in &dims {
            group.insert((*name).into(), json!(r.try_get::<String, _>(*column)?));
        }
        buckets.push(json!({
            "start": ts(r.try_get("start_at")?),
            "end": ts(r.try_get("end_at")?),
            "group": group,
            "calls": r.try_get::<i64, _>("calls")?,
            "errors": r.try_get::<i64, _>("errors")?,
            "denied": r.try_get::<i64, _>("denied")?,
            "average_duration_ms": r.try_get::<Option<i64>, _>("average_duration_ms")?,
        }));
    }
    Ok(Json(json!({
        "from": ts(period.from),
        "to": ts(period.to),
        "granularity": period.granularity,
        "buckets": buckets,
    })))
}

#[derive(Debug, Deserialize)]
pub struct CallQuery {
    #[serde(flatten)]
    page: PageParams,
    organization_id: Option<String>,
    project_id: Option<String>,
    key_id: Option<String>,
    server_id: Option<String>,
    request_id: Option<String>,
    status: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

fn call_json(r: &PgRow) -> ApiResult<Value> {
    let mut out = json!({
        "request_id": r.try_get::<String, _>("request_id")?,
        "recorded_at": ts(r.try_get("occurred_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "project_id": r.try_get::<String, _>("project_id")?,
        "key_id": r.try_get::<String, _>("api_key_id")?,
        "server_id": r.try_get::<String, _>("server_id")?,
        "server": r.try_get::<String, _>("server")?,
        "local": r.try_get::<bool, _>("local")?,
        "operation": r.try_get::<String, _>("operation")?,
        "item": r.try_get::<Option<String>, _>("item")?,
        "status": r.try_get::<String, _>("status")?,
        "code": r.try_get::<Option<String>, _>("code")?,
        "request_bytes": r.try_get::<Option<i64>, _>("request_bytes")?,
        "response_bytes": r.try_get::<Option<i64>, _>("response_bytes")?,
        "duration_ms": r.try_get::<i64, _>("duration_ms")?,
        "guardrails": r.try_get::<Option<Value>, _>("guardrails")?,
        "config_version": r.try_get::<i64, _>("config_version")?,
    });
    // What the event did not say is absent, not null.
    if let Some(members) = out.as_object_mut() {
        members.retain(|_, v| !v.is_null());
    }
    Ok(out)
}

pub async fn calls(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(q): Query<CallQuery>,
) -> ApiResult<Json<Value>> {
    let (from, to) = window(q.from.as_deref(), q.to.as_deref())?;
    if to - from > MAX_RANGE {
        return Err(ApiError::unprocessable(
            "range_too_large",
            format!(
                "Calls are read at most {} days at a time.",
                MAX_RANGE.whole_days()
            ),
        ));
    }
    if q.status.as_deref().is_some_and(|s| !STATUSES.contains(&s)) {
        return Err(ApiError::validation(
            "/status",
            format!("one of: {}", STATUSES.join(", ")),
        ));
    }
    let limit = q.page.limit()?;
    let after = after_event(&q.page)?;
    let scope = scope(
        &state,
        &who,
        q.organization_id.as_deref(),
        q.project_id.as_deref(),
    )
    .await?;
    let rows = sqlx::query(
        "SELECT * FROM mcp_calls
         WHERE (organization_id = ANY($1) OR project_id = ANY($2))
           AND occurred_at >= $3 AND occurred_at < $4
           AND ($5::text IS NULL OR project_id = $5)
           AND ($6::text IS NULL OR api_key_id = $6)
           AND ($7::text IS NULL OR server_id = $7)
           AND ($8::text IS NULL OR status = $8)
           AND ($9::text IS NULL OR request_id = $9)
           AND ($10::timestamptz IS NULL OR (occurred_at, event_id) < ($10, $11))
         ORDER BY occurred_at DESC, event_id DESC LIMIT $12",
    )
    .bind(&scope.orgs)
    .bind(&scope.projects)
    .bind(from)
    .bind(to)
    .bind(&q.project_id)
    .bind(&q.key_id)
    .bind(&q.server_id)
    .bind(&q.status)
    .bind(&q.request_id)
    .bind(after.as_ref().map(|a| a.0))
    .bind(after.as_ref().map(|a| a.1.clone()))
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for r in &rows {
        let at: OffsetDateTime = r.try_get("occurred_at")?;
        ids.push(format!(
            "{}|{}",
            ts(at),
            r.try_get::<String, _>("event_id")?
        ));
        items.push(call_json(r)?);
    }
    Ok(Json(page(items, ids, limit)))
}
