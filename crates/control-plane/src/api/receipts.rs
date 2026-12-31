//! `GET /usage/receipts` (ADR-0054): one receipt per inference request, from the usage
//! ledger, newest first. The same facts as the `x-gateway-receipt` header of the response,
//! with the same scope as `GET /usage`. `lgw confine` (ADR-0055) reads them.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::{Duration, OffsetDateTime};

use crate::api::usage::scope;
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, page, parse_ts, ts};
use crate::state::AppState;

/// The widest window between `from` and `to`.
const MAX_RANGE: Duration = Duration::days(31);

#[derive(Debug, Deserialize)]
pub struct ReceiptQuery {
    #[serde(flatten)]
    page: PageParams,
    organization_id: Option<String>,
    project_id: Option<String>,
    key_id: Option<String>,
    request_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    /// A string: with `flatten` every query value reaches serde as one.
    local: Option<String>,
}

/// The receipt of one ledger row. The fields of usage event 0.1.4 (`local`, `constraints`,
/// `warnings`, `local` of each attempt) are absent on the requests recorded before it, and
/// `signed_receipt` (0.1.7) when the node did not sign, and `guardrails` (0.1.8) when no
/// content rule had anything to say.
fn receipt(r: &PgRow) -> ApiResult<Value> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        if !v.is_null() {
            out.insert(k.to_string(), v);
        }
    };
    let constraints: Option<Value> = r.try_get("constraints")?;
    let mode = constraints
        .as_ref()
        .and_then(|c| c["mode"].as_str())
        .unwrap_or("compatible")
        .to_string();
    put("request_id", json!(r.try_get::<String, _>("request_id")?));
    put("recorded_at", json!(ts(r.try_get("occurred_at")?)));
    put(
        "organization_id",
        json!(r.try_get::<String, _>("organization_id")?),
    );
    put("project_id", json!(r.try_get::<String, _>("project_id")?));
    put("key_id", json!(r.try_get::<String, _>("api_key_id")?));
    put("user_id", json!(r.try_get::<Option<String>, _>("user_id")?));
    put("model", json!(r.try_get::<String, _>("model")?));
    put("dialect", json!(r.try_get::<String, _>("dialect")?));
    put("stream", json!(r.try_get::<bool, _>("stream")?));
    put("status", json!(r.try_get::<String, _>("status")?));
    put(
        "http_status",
        json!(r.try_get::<Option<i32>, _>("http_status")?),
    );
    put(
        "error_category",
        json!(r.try_get::<Option<String>, _>("error_category")?),
    );
    let details: Option<Value> = r.try_get("attempt_details")?;
    put("attempts", attempts(details.as_ref()));
    put("local", json!(r.try_get::<Option<bool>, _>("local")?));
    put("translated", json!(r.try_get::<bool, _>("translated")?));
    put("constraints", constraints.unwrap_or(Value::Null));
    put("mode", json!(mode));
    put(
        "warnings",
        r.try_get::<Option<Value>, _>("warnings")?
            .unwrap_or(Value::Null),
    );
    put(
        "guardrails",
        r.try_get::<Option<Value>, _>("guardrails")?
            .unwrap_or(Value::Null),
    );
    put(
        "config_version",
        json!(r.try_get::<i64, _>("config_version")?),
    );
    put(
        "signed_receipt",
        json!(r.try_get::<Option<String>, _>("signed_receipt")?),
    );
    Ok(Value::Object(out))
}

/// The attempts of the contract (`ReceiptAttempt`) from those the ledger kept as they
/// arrived; empty for the requests recorded before the ledger kept them.
fn attempts(details: Option<&Value>) -> Value {
    let list = details
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|a| {
                    let mut out = Map::new();
                    for k in ["deployment_id", "status", "error_category", "local"] {
                        if !a[k].is_null() {
                            out.insert(k.to_string(), a[k].clone());
                        }
                    }
                    // Events come from nodes. Never turn arbitrary metadata into links.
                    if let Some(id) = a["trace_id"].as_str()
                        && id.len() == 32
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        && id.bytes().any(|b| b != b'0')
                    {
                        out.insert("trace_id".into(), json!(id));
                    }
                    Value::Object(out)
                })
                .collect()
        })
        .unwrap_or_default();
    Value::Array(list)
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(q): Query<ReceiptQuery>,
) -> ApiResult<Response> {
    let from = parse_ts(
        "/from",
        q.from
            .as_deref()
            .ok_or_else(|| ApiError::validation("/from", "required"))?,
    )?;
    let to = match q.to.as_deref() {
        Some(t) => parse_ts("/to", t)?,
        None => OffsetDateTime::now_utc(),
    };
    if to <= from {
        return Err(ApiError::validation("/to", "must be after from"));
    }
    if to - from > MAX_RANGE {
        return Err(ApiError::unprocessable(
            "range_too_large",
            format!(
                "Receipts are read at most {} days at a time.",
                MAX_RANGE.whole_days()
            ),
        ));
    }
    let local = match q.local.as_deref() {
        None => None,
        Some("true") => Some(true),
        Some("false") => Some(false),
        Some(_) => return Err(ApiError::validation("/local", "true or false")),
    };
    let limit = q.page.limit()?;
    // The cursor holds the position of the last item: its time and event id, unique.
    let after = match q.page.after()? {
        None => None,
        Some(c) => {
            let (t, id) = c
                .split_once('|')
                .ok_or_else(|| ApiError::validation("/cursor", "invalid cursor"))?;
            Some((parse_ts("/cursor", t)?, id.to_string()))
        }
    };
    let scope = scope(
        &state,
        &who,
        q.organization_id.as_deref(),
        q.project_id.as_deref(),
    )
    .await?;
    let rows = sqlx::query(
        "SELECT event_id, request_id, occurred_at, organization_id, project_id, api_key_id,
            user_id, model, dialect, stream, status, http_status, error_category,
            attempt_details, local, translated, constraints, warnings, config_version,
            signed_receipt, guardrails
         FROM usage_events
         WHERE (organization_id = ANY($1) OR project_id = ANY($2))
           AND occurred_at >= $3 AND occurred_at < $4
           AND ($5::text IS NULL OR project_id = $5)
           AND ($6::text IS NULL OR api_key_id = $6)
           AND ($7::boolean IS NULL OR local = $7)
           AND ($8::timestamptz IS NULL OR (occurred_at, event_id) < ($8, $9))
           AND ($10::text IS NULL OR request_id = $10)
         ORDER BY occurred_at DESC, event_id DESC LIMIT $11",
    )
    .bind(&scope.orgs)
    .bind(&scope.projects)
    .bind(from)
    .bind(to)
    .bind(&q.project_id)
    .bind(&q.key_id)
    .bind(local)
    .bind(after.as_ref().map(|a| a.0))
    .bind(after.as_ref().map(|a| a.1.clone()))
    .bind(&q.request_id)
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
        items.push(receipt(r)?);
    }
    let mut result = page(items, ids, limit);
    if std::env::var("LGW_LOCAL_JAEGER").as_deref() == Ok("1") {
        result["local_jaeger"] = json!(true);
    }
    Ok(Json(result).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_ids_stay_with_their_attempt() {
        let first = "1234567890abcdef1234567890abcdef";
        let last = "abcde123abcde123abcde123abcde123";
        let rows = json!([{"trace_id":first}, {"trace_id":last}, {"trace_id":"../path"},
            {"trace_id":"00000000000000000000000000000000"}]);
        assert_eq!(
            attempts(Some(&rows)),
            json!([{"trace_id":first},{"trace_id":last},{},{}])
        );
    }

    #[test]
    fn attempts_keep_the_fields_of_the_contract() {
        let kept = json!([
            {"deployment_id": "dep_a", "status": "error", "error_category": "provider_unavailable", "local": true, "duration_ms": 3},
            {"deployment_id": "dep_b", "status": "success"}
        ]);
        assert_eq!(
            attempts(Some(&kept)),
            json!([
                {"deployment_id": "dep_a", "status": "error", "error_category": "provider_unavailable", "local": true},
                {"deployment_id": "dep_b", "status": "success"}
            ])
        );
        assert_eq!(attempts(None), json!([]));
    }
}
