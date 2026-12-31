//! The dry run (ADR-0054, docs/spec/inference-api.md#anteprima): with `x-gateway-dry-run:
//! ?1` a request goes through authentication, admission, content rules, capabilities, policies,
//! constraints and the translation towards every destination, and stops before calling
//! any provider. The answer is the plan document of `spec/schemas/plan/0.1`, the same in
//! every dialect. No provider call, no tokens, no cost, no usage event, and no signature:
//! «zero attempts, all in house» signed would look like the proof of a request never served.

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use lgw_canonical::{CanonicalError, ErrorCategory};
use lgw_config::{ApiKey, LogicalModel};
use lgw_spi::RouteRequest;
use serde_json::{Value, json};

use crate::REQUEST_ID_HEADER;
use crate::metering::UsageRecord;
use crate::pipeline::{self, Ctx, wire_name};
use crate::receipt::{self, Warnings};
use crate::runtime::{Removal, Routed, Runtime};

pub const HEADER: &str = "x-gateway-dry-run";

/// Whether the request asks for a dry run: `?1` yes, `?0` or no header no, anything else
/// (several values too) is `400 invalid_request`.
pub fn requested(headers: &HeaderMap) -> Result<bool, CanonicalError> {
    let mut values = headers.get_all(HEADER).iter();
    let Some(first) = values.next() else {
        return Ok(false);
    };
    match (first.to_str().map(str::trim), values.next()) {
        (Ok("?1"), None) => Ok(true),
        (Ok("?0"), None) => Ok(false),
        _ => Err(CanonicalError {
            category: ErrorCategory::InvalidRequest,
            retryable: false,
            retry_after: None,
            message: format!("L'header {HEADER} vale ?1 oppure ?0"),
            field: Some(HEADER.into()),
            provider: None,
            code: None,
        }),
    }
}

/// Refuses a dry run as the real request would be refused, receipt included when the real
/// one would carry it, but without writing the record: no usage event.
pub fn refuse(ctx: &Ctx<'_>, record: &UsageRecord, err: &CanonicalError) -> Response {
    let mut resp = ctx.reject(err);
    if let Some(v) = receipt::header(record) {
        resp.headers_mut().insert(receipt::HEADER, v);
    }
    resp
}

/// Answers a dry run with the plan of `request`. With `limited` the plan counts in the
/// rate limits when it has attempts, as the real request does (`count_tokens` passes
/// none). The record is never written: dropping it frees the admission.
pub async fn answer(
    ctx: &Ctx<'_>,
    runtime: &Runtime,
    key: &ApiKey,
    request: RouteRequest<'_>,
    mut record: UsageRecord,
    body: &Bytes,
    limited: bool,
) -> Response {
    let (model, routed) = match pipeline::route(ctx, runtime, key, request, &mut record).await {
        Ok(r) => r,
        Err(e) => return refuse(ctx, &record, &e),
    };
    if limited
        && routed.error.is_none()
        && let Err(e) = pipeline::limit(ctx.state, runtime, key, &mut record, body).await
    {
        return refuse(ctx, &record, &e);
    }
    tracing::info!(request_id = %ctx.request_id, planned = routed.targets.len(), "dry run");
    let doc = document(ctx, &record, model, request, &routed);
    let mut resp = (StatusCode::OK, axum::Json(doc)).into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&ctx.request_id) {
        h.insert(REQUEST_ID_HEADER, v);
    }
    if let Some(v) = receipt::header(&record) {
        h.insert(receipt::HEADER, v);
    }
    resp
}

/// The plan document (`spec/schemas/plan/0.1/plan.schema.json`). The deployments are named
/// only when the organization discloses them; otherwise a destination has its position.
fn document(
    ctx: &Ctx<'_>,
    record: &UsageRecord,
    model: &LogicalModel,
    request: RouteRequest<'_>,
    routed: &Routed,
) -> Value {
    let constraints = match request {
        RouteRequest::Chat(r) => r.client.constraints.as_ref(),
        RouteRequest::Embeddings(r) => r.client.constraints.as_ref(),
    };
    let mode = constraints.map(|c| c.mode).unwrap_or_default();
    let disclose = record.receipt.as_ref().is_some_and(|r| r.disclose);
    let destinations: Vec<Value> = routed
        .steps
        .iter()
        .map(|s| {
            let mut v = json!({"position": s.position});
            if disclose {
                v["deployment_id"] = json!(s.deployment_id);
                v["provider_family"] = json!(s.provider_family.as_str());
            }
            v["local"] = json!(s.local);
            match (s.attempt, &s.removed) {
                (Some(n), None) => {
                    let t = &routed.targets[n - 1];
                    // In strict and native the plan already checked there are none.
                    let warnings: Warnings = if mode.lossless() {
                        Warnings::default()
                    } else {
                        t.request_warnings(request).iter().flatten().collect()
                    };
                    v["planned"] = json!(true);
                    v["attempt"] = json!(n);
                    v["translated"] = json!(!t.speaks(record.dialect));
                    v["warnings"] = warnings.to_json();
                }
                (_, removed) => {
                    v["planned"] = json!(false);
                    v["removed_by"] = removal(removed.as_ref().unwrap_or(&Removal::MaxAttempts));
                }
            }
            v
        })
        .collect();
    let mut doc = json!({
        "object": "gateway.plan",
        "request_id": ctx.request_id,
        "model": record.model,
        "dialect": wire_name(record.dialect),
        "config_version": record.config_version,
        "strategy": model.route.strategy,
        "max_attempts": model.route.max_attempts,
        "mode": mode.as_str(),
        "destinations": destinations,
        "error": routed.error.as_ref().map_or(Value::Null, |e| json!({
            "code": lgw_dialect_chat::ingress::error_code(e),
            "message": e.message,
        })),
    });
    if !record.guardrails.is_empty() {
        doc["guardrails"] = serde_json::to_value(&record.guardrails).unwrap_or(Value::Null);
    }
    if let Some(c) = constraints {
        doc["constraints"] = serde_json::to_value(c).unwrap_or(Value::Null);
    }
    doc
}

/// `removed_by` of a destination.
fn removal(r: &Removal) -> Value {
    let mut v = json!({"reason": r.reason()});
    match r {
        Removal::Capability(missing) => v["capabilities"] = json!(missing),
        Removal::Policy(ids) => v["policy_ids"] = json!(ids),
        Removal::Strict(Some(w)) => {
            let w: Warnings = w.iter().collect();
            if !w.is_empty() {
                v["warnings"] = w.to_json();
            }
        }
        _ => {}
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(values: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for v in values {
            h.append(HEADER, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn only_question_one_asks_for_a_dry_run() {
        assert!(!requested(&headers(&[])).unwrap());
        assert!(requested(&headers(&["?1"])).unwrap());
        assert!(requested(&headers(&[" ?1 "])).unwrap());
        assert!(!requested(&headers(&["?0"])).unwrap());
        for bad in [&["1"][..], &["true"], &["?1", "?1"], &[""]] {
            let e = requested(&headers(bad)).unwrap_err();
            assert_eq!(e.category, ErrorCategory::InvalidRequest, "{bad:?}");
            assert_eq!(e.field.as_deref(), Some(HEADER));
        }
    }
}
