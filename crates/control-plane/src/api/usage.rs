//! `GET /usage`: aggregated usage and cost from the ledger aggregates, limited to what
//! the caller may see. Buckets are UTC; `from` is rounded down to the bucket unit.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use time::{Duration, OffsetDateTime};

use crate::auth::{Credential, OrgAccess, Principal, ProjectRole, load_access};
use crate::error::{ApiError, ApiResult};
use crate::http::{parse_ts, ts};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    organization_id: Option<String>,
    project_id: Option<String>,
    key_id: Option<String>,
    model: Option<String>,
    from: Option<String>,
    to: Option<String>,
    granularity: Option<String>,
    group_by: Option<String>,
}

/// `group_by` values and their column in the aggregates.
const DIMENSIONS: [(&str, &str); 6] = [
    ("project", "project_id"),
    ("key", "api_key_id"),
    ("model", "model"),
    ("deployment", "deployment_id"),
    ("provider", "provider_family"),
    ("user", "user_id"),
];

/// Organizations visible whole, and single projects visible on top of them. Receipts
/// (`receipts.rs`) use the same.
#[derive(Debug, Default)]
pub(crate) struct Scope {
    pub orgs: Vec<String>,
    pub projects: Vec<String>,
}

impl Scope {
    fn add(&mut self, org_id: &str, access: &OrgAccess) {
        if access.is_admin() || access.is_auditor() {
            self.orgs.push(org_id.to_string());
        } else {
            self.projects.extend(
                access
                    .projects
                    .iter()
                    .filter(|(_, r)| **r >= ProjectRole::Viewer)
                    .map(|(p, _)| p.clone()),
            );
        }
    }

    fn is_empty(&self) -> bool {
        self.orgs.is_empty() && self.projects.is_empty()
    }
}

/// What `who` may see, narrowed by the `organization_id` and `project_id` filters: 404 for
/// an organization or project they do not belong to, 403 when they see nothing in it.
pub(crate) async fn scope(
    state: &AppState,
    who: &Principal,
    organization_id: Option<&str>,
    project_id: Option<&str>,
) -> ApiResult<Scope> {
    let mut scope = Scope::default();
    // A project filter alone still needs its organization for the role check.
    let org = match (organization_id, project_id) {
        (Some(o), _) => Some(o.to_string()),
        (None, Some(p)) => Some(
            sqlx::query_scalar::<_, String>("SELECT organization_id FROM projects WHERE id = $1")
                .bind(p)
                .fetch_optional(&state.pool)
                .await?
                .ok_or_else(ApiError::not_found)?,
        ),
        (None, None) => None,
    };
    if let Some(org) = org {
        if let Some(p) = project_id {
            who.require_project(state, &org, p, ProjectRole::Viewer)
                .await?;
            scope.projects.push(p.to_string());
            return Ok(scope);
        }
        let access = who
            .org_access(state, &org)
            .await?
            .ok_or_else(ApiError::not_found)?;
        scope.add(&org, &access);
        if scope.is_empty() {
            return Err(ApiError::forbidden());
        }
        return Ok(scope);
    }
    let orgs: Vec<String> = match &who.credential {
        Credential::Session {
            organization_id, ..
        } => vec![organization_id.clone()],
        Credential::AccessToken { .. } => {
            sqlx::query_scalar(
                "SELECT organization_id FROM organization_members WHERE user_id = $1",
            )
            .bind(&who.user_id)
            .fetch_all(&state.pool)
            .await?
        }
    };
    for org in orgs {
        if let Some(access) = load_access(state, &org, &who.user_id).await? {
            scope.add(&org, &access);
        }
    }
    Ok(scope)
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv(buckets: &[Value], dims: &[&str]) -> String {
    let counters = [
        "requests",
        "errors",
        "translated_requests",
        "input_tokens",
        "cached_input_tokens",
        "cache_write_tokens",
        "output_tokens",
        "reasoning_tokens",
    ];
    let mut out = String::from("start,end");
    for d in dims {
        out.push(',');
        out.push_str(d);
    }
    for c in counters {
        out.push(',');
        out.push_str(c);
    }
    out.push_str(",cost,currency,estimated\n");
    for b in buckets {
        let mut row = vec![
            b["start"].as_str().unwrap_or_default().to_string(),
            b["end"].as_str().unwrap_or_default().to_string(),
        ];
        for d in dims {
            row.push(csv_field(b["group"][*d].as_str().unwrap_or_default()));
        }
        for c in counters {
            row.push(b[c].to_string());
        }
        row.push(b["cost"]["amount"].as_str().unwrap_or("0").to_string());
        row.push(
            b["cost"]["currency"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        row.push(b["estimated"].to_string());
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

fn midnight(t: OffsetDateTime) -> bool {
    let t = t.to_offset(time::UtcOffset::UTC);
    t.hour() == 0 && t.minute() == 0 && t.second() == 0 && t.nanosecond() == 0
}

/// The `from`, `to` and `granularity` of a report on the aggregates, checked. Buckets are
/// UTC; `from` is rounded down to `unit`.
pub(crate) struct Period {
    pub from: OffsetDateTime,
    pub to: OffsetDateTime,
    pub granularity: &'static str,
    /// Read the daily aggregates, not the hourly ones.
    pub daily: bool,
    /// `hour` or `day`: the size of the buckets read.
    pub unit: &'static str,
    /// SQL of the start and end of each bucket returned; `$3` is `from` and `$4` is `to`.
    pub start: &'static str,
    pub end: &'static str,
}

impl Period {
    pub fn parse(
        from: Option<&str>,
        to: Option<&str>,
        granularity: Option<&str>,
    ) -> ApiResult<Self> {
        let (from, to) = window(from, to)?;
        let (granularity, max) = match granularity.unwrap_or("day") {
            "hour" => ("hour", 31),
            "day" => ("day", 1100),
            "month" => ("month", 1100),
            "total" => ("total", 1100),
            _ => {
                return Err(ApiError::validation(
                    "/granularity",
                    "hour, day, month or total",
                ));
            }
        };
        if to - from > Duration::days(max) {
            return Err(ApiError::unprocessable(
                "range_too_large",
                format!("With granularity {granularity} the range can span at most {max} days."),
            ));
        }
        let daily = match granularity {
            "hour" => false,
            "total" => midnight(from) && midnight(to),
            _ => true,
        };
        let (start, end) = match granularity {
            "hour" => ("bucket", "bucket + interval '1 hour'"),
            "day" => ("bucket", "bucket + interval '1 day'"),
            "month" => (
                "date_trunc('month', bucket, 'UTC')",
                "date_trunc('month', bucket, 'UTC') + interval '1 month'",
            ),
            _ => ("$3::timestamptz", "$4::timestamptz"),
        };
        Ok(Self {
            from,
            to,
            granularity,
            daily,
            unit: if daily { "day" } else { "hour" },
            start,
            end,
        })
    }
}

/// `from`, required, and `to`, now when absent.
pub(crate) fn window(
    from: Option<&str>,
    to: Option<&str>,
) -> ApiResult<(OffsetDateTime, OffsetDateTime)> {
    let from = parse_ts(
        "/from",
        from.ok_or_else(|| ApiError::validation("/from", "required"))?,
    )?;
    let to = match to {
        Some(t) => parse_ts("/to", t)?,
        None => OffsetDateTime::now_utc(),
    };
    if to <= from {
        return Err(ApiError::validation("/to", "must be after from"));
    }
    Ok((from, to))
}

/// The dimensions of `group_by`, with their columns, among those a report has.
pub(crate) fn dimensions(
    group_by: Option<&str>,
    all: &[(&'static str, &'static str)],
) -> ApiResult<Vec<(&'static str, &'static str)>> {
    let mut dims = Vec::new();
    for name in group_by.unwrap_or("").split(',').filter(|s| !s.is_empty()) {
        let Some(dim) = all.iter().find(|(n, _)| *n == name.trim()) else {
            let names: Vec<&str> = all.iter().map(|(n, _)| *n).collect();
            return Err(ApiError::validation(
                "/group_by",
                format!("one or more of: {}", names.join(", ")),
            ));
        };
        if !dims.contains(dim) {
            dims.push(*dim);
        }
    }
    Ok(dims)
}

pub async fn usage(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Query(q): Query<UsageQuery>,
) -> ApiResult<Response> {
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
        "usage_daily"
    } else {
        "usage_hourly"
    };
    let Period {
        from,
        to,
        granularity,
        unit,
        start,
        end,
        ..
    } = period;
    let mut select = format!("{start} AS start_at, {end} AS end_at, currency");
    let mut group = String::from("1, 2, currency");
    for (_, c) in &dims {
        select.push_str(&format!(", {c}"));
        group.push_str(&format!(", {c}"));
    }
    // Column names come from the fixed lists above, values only from binds.
    let sql = format!(
        "SELECT {select},
            sum(requests)::bigint AS requests, sum(errors)::bigint AS errors,
            sum(translated)::bigint AS translated,
            sum(estimated)::bigint AS estimated, sum(input_tokens)::bigint AS input_tokens,
            sum(cached_input_tokens)::bigint AS cached_input_tokens,
            sum(cache_write_tokens)::bigint AS cache_write_tokens,
            sum(output_tokens)::bigint AS output_tokens,
            sum(reasoning_tokens)::bigint AS reasoning_tokens, sum(cost)::text AS cost
         FROM {table}
         WHERE (organization_id = ANY($1) OR project_id = ANY($2))
           AND bucket >= date_trunc('{unit}', $3::timestamptz, 'UTC') AND bucket < $4
           AND ($5::text IS NULL OR project_id = $5)
           AND ($6::text IS NULL OR api_key_id = $6)
           AND ($7::text IS NULL OR model = $7)
         GROUP BY {group} ORDER BY 1, {group}"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&scope.orgs)
        .bind(&scope.projects)
        .bind(from)
        .bind(to)
        .bind(&q.project_id)
        .bind(&q.key_id)
        .bind(&q.model)
        .fetch_all(&state.pool)
        .await?;
    let mut buckets = Vec::with_capacity(rows.len());
    for r in &rows {
        let mut groups = Map::new();
        for (d, c) in &dims {
            groups.insert((*d).to_string(), json!(r.try_get::<String, _>(*c)?));
        }
        let cost: String = r.try_get("cost")?;
        let cost = lgw_config::money::parse(&cost)
            .map(lgw_config::money::format)
            .unwrap_or(cost);
        buckets.push(json!({
            "start": ts(r.try_get("start_at")?),
            "end": ts(r.try_get("end_at")?),
            "group": groups,
            "requests": r.try_get::<i64, _>("requests")?,
            "errors": r.try_get::<i64, _>("errors")?,
            "translated_requests": r.try_get::<i64, _>("translated")?,
            "input_tokens": r.try_get::<i64, _>("input_tokens")?,
            "cached_input_tokens": r.try_get::<i64, _>("cached_input_tokens")?,
            "cache_write_tokens": r.try_get::<i64, _>("cache_write_tokens")?,
            "output_tokens": r.try_get::<i64, _>("output_tokens")?,
            "reasoning_tokens": r.try_get::<i64, _>("reasoning_tokens")?,
            "estimated": r.try_get::<i64, _>("estimated")? > 0,
            "cost": {"amount": cost, "currency": r.try_get::<String, _>("currency")?},
        }));
    }
    let wants_csv = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/csv"));
    if wants_csv {
        let dims: Vec<&str> = dims.iter().map(|(d, _)| *d).collect();
        let mut res = (StatusCode::OK, csv(&buckets, &dims)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/csv; charset=utf-8"),
        );
        return Ok(res);
    }
    Ok(Json(json!({
        "from": ts(from),
        "to": ts(to),
        "granularity": granularity,
        "buckets": buckets,
    }))
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_only_when_needed() {
        let b = json!({"start": "s", "end": "e", "group": {"model": "a,b"}, "requests": 1,
            "errors": 0, "translated_requests": 1, "input_tokens": 2, "cached_input_tokens": 0, "cache_write_tokens": 0,
            "output_tokens": 3, "reasoning_tokens": 0, "estimated": false,
            "cost": {"amount": "0.5", "currency": "EUR"}});
        let out = csv(&[b], &["model"]);
        assert_eq!(
            out.lines().nth(1).unwrap(),
            "s,e,\"a,b\",1,0,1,2,0,0,3,0,0.5,EUR,false"
        );
    }
}
