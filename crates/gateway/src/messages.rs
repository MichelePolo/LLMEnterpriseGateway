//! `POST /v1/messages` and `/v1/messages/count_tokens`: the Anthropic Messages dialect,
//! for Claude Code and the Anthropic SDKs.
//!
//! Faithful mode (ADR-0008, docs/clients.md#claude-code): the request is parsed to
//! canonical form for keys, routing and metering, but Anthropic receives the client's own
//! body (only `model` becomes the deployment's) with `anthropic-version` and
//! `anthropic-beta`, and the client receives Anthropic's body unchanged, streamed as it
//! arrives. The stream is read on the side to fill the usage event.
//!
//! Only deployments whose adapter offers faithful mode (Anthropic through Bifrost's
//! passthrough) can serve this dialect for now.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, ClientContext, Dialect, ErrorCategory, ProviderFamily, ProviderOrigin,
    StreamEvent, Tenant,
};
use lgw_dialect_messages::StreamParser;
use lgw_spi::{RawBody, RawRequest};
use serde_json::Value;

use crate::faithful::{
    self, Dialectal, FullSummary, SideParser, check_tenant_scope, faithful_targets, full_response,
    origin_of, with_model,
};
use crate::pipeline::{Ctx, admit, invalid, new_record, no_snapshot, simple};
use crate::runtime::Runtime;
use crate::{AppState, REQUEST_ID_HEADER, authenticate};

/// Client headers Anthropic needs. Everything else (including `x-claude-code-*`) stays here.
const FORWARDED: &[&str] = &["anthropic-version", "anthropic-beta"];

/// Fields that refer to state in the shared Anthropic account (faithful::check_tenant_scope).
const STATEFUL: &[&str] = &["container", "mcp_servers"];

/// The error in Anthropic's shape. A provider error keeps Anthropic's own status and type
/// (Claude Code reacts to them, e.g. 529 `overloaded_error`), except when Anthropic refused
/// the gateway's credentials: that is not the client's key, so it becomes a 502.
pub fn error_response(request_id: &str, err: &CanonicalError) -> Response {
    use ErrorCategory as C;
    let (mut status, mut kind) = match err.category {
        C::Authentication => (401, "authentication_error"),
        C::Permission => (403, "permission_error"),
        C::NotFound => (404, "not_found_error"),
        C::InvalidRequest | C::UnsupportedFeature | C::ContextExceeded | C::ContentFilter => {
            (400, "invalid_request_error")
        }
        C::RateLimited | C::QuotaExceeded => (429, "rate_limit_error"),
        C::ProviderOverloaded => (529, "overloaded_error"),
        C::ProviderError => (502, "api_error"),
        C::Timeout => (504, "api_error"),
        C::Internal => (500, "api_error"),
    };
    let provider_kind;
    if let Some((s, code)) = err
        .provider
        .as_ref()
        .filter(|p| p.family == Some(ProviderFamily::Anthropic))
        .and_then(|p| Some((p.http_status?, p.code.as_deref()?)))
        .filter(|(s, _)| *s != 401 && *s != 403)
    {
        status = s;
        provider_kind = code.to_string();
        kind = &provider_kind;
    }
    let body = serde_json::json!({"type": "error", "error": {"type": kind, "message": err.message}, "request_id": request_id});
    let mut resp = (
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
        axum::Json(body),
    )
        .into_response();
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(request_id) {
        h.insert(REQUEST_ID_HEADER, v);
    }
    if let Some(s) = err.retry_after {
        h.insert(header::RETRY_AFTER, HeaderValue::from(s));
    }
    h.insert(
        "x-should-retry",
        HeaderValue::from_static(if err.retryable { "true" } else { "false" }),
    );
    resp
}

fn forwardable(headers: &HeaderMap) -> BTreeMap<String, String> {
    FORWARDED
        .iter()
        .filter_map(|k| {
            headers
                .get(*k)
                .and_then(|v| v.to_str().ok())
                .map(|v| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// Origin given to signed reasoning the client sends back: the first deployment of the
/// route, the most likely author (fixture 06). Faithful mode forwards the signatures as
/// they are anyway; this only matters for the canonical view.
fn reasoning_origin(runtime: &Runtime, organization_id: &str, model: &str) -> ProviderOrigin {
    let first = runtime
        .snapshot
        .model(organization_id, model)
        .and_then(|m| m.route.targets.iter().min_by_key(|t| t.priority))
        .and_then(|t| runtime.snapshot.deployment(&t.deployment_id));
    ProviderOrigin {
        family: ProviderFamily::Anthropic,
        deployment: first.map_or_else(|| "unknown".to_string(), |d| d.id.clone()),
        model: first.map(|d| d.upstream_model.clone()),
    }
}

/// What both endpoints do before reaching a provider.
struct Admitted {
    runtime: Arc<Runtime>,
    request: lgw_canonical::CanonicalRequest,
    key: lgw_config::ApiKey,
    headers: BTreeMap<String, String>,
}

fn prepare(
    state: &AppState,
    request_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Admitted, Response> {
    let runtime = state
        .runtime()
        .ok_or_else(|| error_response(request_id, &no_snapshot()))?;
    let key = authenticate(&runtime, headers)
        .map_err(|e| error_response(request_id, &e))?
        .clone();
    let json: Value = serde_json::from_slice(body)
        .map_err(|_| error_response(request_id, &invalid("the body is not valid JSON")))?;
    let forwardable_headers = forwardable(headers);
    let client = ClientContext {
        dialect: Dialect::Messages,
        api_key_id: key.id.clone(),
        tenant: Some(Tenant {
            organization_id: key.organization_id.clone(),
            project_id: key.project_id.clone(),
        }),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        session_hint: headers
            .get("x-claude-code-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        forwardable_headers: (!forwardable_headers.is_empty()).then(|| forwardable_headers.clone()),
        metadata: None,
    };
    let origin = reasoning_origin(
        &runtime,
        &key.organization_id,
        json.get("model")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let parsed = lgw_dialect_messages::ingress::parse_request(
        &json,
        request_id.to_string(),
        client,
        &origin,
    )
    .map_err(|e| error_response(request_id, &e))?;
    if !parsed.dropped_fields.is_empty() {
        tracing::debug!(request_id, fields = ?parsed.dropped_fields, "fields outside the canonical model, forwarded unchanged");
    }
    Ok(Admitted {
        runtime,
        request: parsed.request,
        key,
        headers: forwardable_headers,
    })
}

pub async fn messages(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = Ctx {
        state: &state,
        request_id: format!("req_{}", uuid::Uuid::now_v7().simple()),
        started: Instant::now(),
        render: error_response,
    };
    let a = match prepare(&state, &ctx.request_id, &headers, &body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let dialectal = Dialectal {
        dialect: Dialect::Messages,
        path: "/v1/messages",
        headers: a.headers.clone(),
        side_parser: |t, req| {
            Box::new(MessagesSide(StreamParser::new(
                req.id.clone(),
                req.model.clone(),
                origin_of(t),
                HashSet::new(),
            )))
        },
        summarize: |v, t, req| {
            let p = lgw_dialect_messages::parse_response(
                v,
                req.id.clone(),
                req.model.clone(),
                origin_of(t),
                &HashSet::new(),
            );
            FullSummary {
                stop: p.choices.first().map(|c| c.stop_reason),
                response_id: p.provider_response_id.clone(),
                usage: p.usage,
            }
        },
        sse_error,
        stateful: STATEFUL,
        forced: &[],
    };
    faithful::serve(&ctx, &a.runtime, &a.key, &a.request, &body, dialectal).await
}

/// The Messages stream parser, read on the side of a faithful stream.
struct MessagesSide(StreamParser);

impl SideParser for MessagesSide {
    fn on_event(&mut self, data: &Value) -> Vec<StreamEvent> {
        self.0.on_event(data)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        if self.0.is_done() {
            vec![]
        } else {
            self.0.finish()
        }
    }
}

/// `count_tokens` goes to the first deployment of the route that can take it; it makes no
/// usage event (nothing is generated).
pub async fn count_tokens(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request_id = format!("req_{}", uuid::Uuid::now_v7().simple());
    let a = match prepare(&state, &request_id, &headers, &body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    // The policies apply here too: the prompt still reaches the provider. The record is
    // only a carrier for admit and is never written.
    let mut record = new_record(&a.runtime, &a.key, &a.request, Dialect::Messages);
    let targets = match check_tenant_scope(&body, STATEFUL)
        .and_then(|()| admit(&a.runtime, &a.key, &a.request, &mut record))
        .and_then(|(t, _)| faithful_targets(t, Dialect::Messages, &a.request.model))
    {
        Ok(t) => t,
        Err(e) => return error_response(&request_id, &e),
    };
    let t = &targets[0];
    let raw = match with_model(&body, &t.deployment.upstream_model, &[]) {
        Ok(b) => RawRequest {
            dialect: Dialect::Messages,
            path: "/v1/messages/count_tokens".into(),
            body: b,
            headers: a.headers,
        },
        Err(e) => return error_response(&request_id, &e),
    };
    match t.adapter.forward(&t.deployment, raw).await {
        Ok(resp) => match resp.body {
            RawBody::Full(b) => full_response(&request_id, &resp.content_type, b),
            RawBody::Stream(_) => error_response(
                &request_id,
                &simple(
                    ErrorCategory::ProviderError,
                    "unexpected stream from the provider",
                    None,
                ),
            ),
        },
        Err(e) => error_response(&request_id, &e),
    }
}

/// Anthropic's SSE error event, sent when the stream breaks after the first byte (the
/// status line is already gone).
fn sse_error(err: &CanonicalError) -> Bytes {
    let kind = if err.category == ErrorCategory::ProviderOverloaded {
        "overloaded_error"
    } else {
        "api_error"
    };
    let data =
        serde_json::json!({"type": "error", "error": {"type": kind, "message": err.message}});
    Bytes::from(format!("event: error\ndata: {data}\n\n"))
}
