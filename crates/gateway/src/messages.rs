//! `POST /v1/messages` and `/v1/messages/count_tokens`: the Anthropic Messages dialect,
//! for Claude Code and the Anthropic SDKs.
//!
//! Faithful mode (ADR-0008, docs/clients.md#claude-code): the request is parsed to
//! canonical form for keys, routing and metering, but Anthropic receives the client's own
//! body (only `model` becomes the deployment's) with `anthropic-version` and
//! `anthropic-beta`, and the client receives Anthropic's body unchanged, streamed as it
//! arrives. The stream is read on the side to fill the usage event.
//!
//! Deployments without faithful mode (every family but Anthropic) are served in translated
//! mode: canonical request through their adapter, response rendered as Messages
//! (docs/spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ClientContext, Dialect, ErrorCategory,
    ProviderFamily, ProviderOrigin, StreamEvent, Tenant, ToolNames,
};
use lgw_dialect_messages::StreamParser;
use lgw_dialect_messages::ingress::{StreamRenderer, error_type, render_response, stream_error};
use lgw_spi::{RawBody, RawRequest, RouteRequest};
use serde_json::Value;
use tracing::Span;

use crate::faithful::{
    self, Dialectal, FullSummary, SideParser, check_tenant_scope, full_response, origin_of,
    with_model,
};
use crate::metering::{UsageRecord, estimate_tokens};
use crate::pipeline::{Ctx, admit, begin_attempt, invalid, new_record, record_success, simple};
use crate::runtime::{Runtime, Target};
use crate::translated::{Renderer, Translated};
use crate::{AppState, REQUEST_ID_HEADER, authenticate, authenticate_chat};

/// Client headers Anthropic needs. Everything else (including `x-claude-code-*`) stays here.
const FORWARDED: &[&str] = &["anthropic-version", "anthropic-beta"];

/// Fields that refer to state in the shared Anthropic account (faithful::check_tenant_scope).
const STATEFUL: &[&str] = &["container", "mcp_servers"];

/// The error in Anthropic's shape. A provider error keeps Anthropic's own status and type
/// (Claude Code reacts to them, e.g. 529 `overloaded_error`), except when Anthropic refused
/// the gateway's credentials: that is not the client's key, so it becomes a 502.
pub fn error_response(request_id: &str, err: &CanonicalError) -> Response {
    let (mut status, mut kind) = error_type(err.category);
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
    // `code` is the gateway's, as in the OpenAI dialects: this body is always the gateway's,
    // even when it reports Anthropic's error (inference.yaml, AnthropicErrorResponse).
    let code = lgw_dialect_chat::ingress::error_code(err);
    let body = serde_json::json!({"type": "error", "error": {"type": kind, "message": err.message, "code": code}, "request_id": request_id});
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
    /// `x-gateway-dry-run: ?1`.
    dry_run: bool,
}

/// `chat`: the endpoint also accepts a console chat token (only `/v1/messages`, ADR-0036).
fn prepare(
    state: &AppState,
    request_id: &str,
    headers: &HeaderMap,
    body: &Bytes,
    chat: bool,
) -> Result<Admitted, CanonicalError> {
    let runtime = state.serving()?;
    let key = if chat {
        authenticate_chat(&runtime, headers)?
    } else {
        authenticate(&runtime, headers)?.clone()
    };
    let json: Value =
        serde_json::from_slice(body).map_err(|_| invalid("the body is not valid JSON"))?;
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
        constraints: None,
        unknown_fields: None,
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
    )?;
    if !parsed.dropped_fields.is_empty() {
        tracing::debug!(request_id, fields = ?parsed.dropped_fields, "fields outside the canonical model, forwarded unchanged");
    }
    let mut request = parsed.request;
    request.client.constraints = crate::constraints::from_headers(headers)?;
    Ok(Admitted {
        runtime,
        request,
        key,
        headers: forwardable_headers,
        dry_run: crate::dry_run::requested(headers)?,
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
        dialect: Dialect::Messages,
        render: error_response,
        body: body.clone(),
    };
    let a = match prepare(&state, &ctx.request_id, &headers, &body, true) {
        Ok(a) => a,
        Err(e) => return ctx.reject(&e),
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
                ToolNames::default(),
            )))
        },
        watcher: |t, req| {
            let (id, model) = (req.id.clone(), req.model.clone());
            Box::new(MessagesSide(StreamParser::for_relay(
                id,
                model,
                origin_of(t),
            )))
        },
        read,
        summarize: |v, t, req| {
            let p = read(v, t, req);
            FullSummary {
                stop: p.choices.first().map(|c| c.stop_reason),
                response_id: p.provider_response_id.clone(),
                usage: p.usage,
            }
        },
        sse_error,
        stateful: STATEFUL,
        forced: &[],
        translated: Some(Translated {
            render: |resp, request_id, req| render_response(resp, request_id, &req.model),
            renderer: |request_id, req| {
                Box::new(MessagesOut(StreamRenderer::new(
                    request_id,
                    req.model.clone(),
                )))
            },
        }),
    };
    faithful::serve(
        &ctx, &a.runtime, &a.key, &a.request, &body, dialectal, a.dry_run,
    )
    .await
}

/// The Messages stream towards a client served by another family.
struct MessagesOut(StreamRenderer);

impl Renderer for MessagesOut {
    fn on_event(&mut self, ev: &StreamEvent) -> Bytes {
        let mut s = String::new();
        for e in self.0.on_event(ev) {
            s.push_str(&format!("event: {}\ndata: {}\n\n", e.event, e.data));
        }
        Bytes::from(s)
    }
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

/// `count_tokens` follows the first deployment of the route: forwarded to Anthropic, an
/// estimate for the other families (docs/spec/inference-api.md#conteggio-dei-token). It
/// makes no usage event (nothing is generated).
pub async fn count_tokens(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = Ctx {
        state: &state,
        request_id: format!("req_{}", uuid::Uuid::now_v7().simple()),
        started: Instant::now(),
        dialect: Dialect::Messages,
        render: error_response,
        body: body.clone(),
    };
    let request_id = ctx.request_id.as_str();
    let a = match prepare(&state, request_id, &headers, &body, false) {
        Ok(a) => a,
        Err(e) => return error_response(request_id, &e),
    };
    // The policies apply here too: the prompt still reaches the provider. The record is
    // only a carrier for admit and the receipt, and is never written.
    let mut record = new_record(&a.runtime, &a.key, &a.request, Dialect::Messages);
    if a.dry_run {
        // The plan of /v1/messages; counting uses its first attempt and no rate limit.
        if let Err(e) = check_tenant_scope(&body, STATEFUL) {
            return crate::dry_run::refuse(&ctx, &record, &e);
        }
        let request = RouteRequest::Chat(&a.request);
        return crate::dry_run::answer(&ctx, &a.runtime, &a.key, request, record, &body, false)
            .await;
    }
    let answer = |mut record: UsageRecord, mut resp: Response| {
        resp.headers_mut().extend(ctx.receipts(&mut record, true));
        resp
    };
    let route = RouteRequest::Chat(&a.request);
    let admitted = match check_tenant_scope(&body, STATEFUL) {
        Ok(()) => admit(&ctx, &a.runtime, &a.key, route, &mut record).await,
        Err(e) => Err(e),
    };
    let targets = match admitted {
        Ok((t, _)) => t,
        Err(e) => return answer(record, error_response(request_id, &e)),
    };
    let Some(t) = targets.first() else {
        let e = simple(ErrorCategory::Internal, "no deployment to count with", None);
        return answer(record, error_response(request_id, &e));
    };
    if !t.adapter.can_forward(&t.deployment, Dialect::Messages) {
        // An estimate: no provider sees the prompt.
        let mut out = axum::Json(serde_json::json!({"input_tokens": estimate_tokens(body.len())}))
            .into_response();
        let h = out.headers_mut();
        h.insert(
            "x-gateway-token-count",
            HeaderValue::from_static("estimated"),
        );
        if let Ok(v) = HeaderValue::from_str(request_id) {
            h.insert(REQUEST_ID_HEADER, v);
        }
        return answer(record, out);
    }
    let raw = match with_model(&body, &t.deployment.upstream_model, &[]) {
        Ok(b) => RawRequest {
            dialect: Dialect::Messages,
            path: "/v1/messages/count_tokens".into(),
            body: b,
            headers: a.headers,
        },
        Err(e) => return answer(record, error_response(request_id, &e)),
    };
    begin_attempt(&mut record, t, RouteRequest::Chat(&a.request));
    let result = t.adapter.forward(&t.deployment, raw).await;
    // Whatever it answers, the provider was sent the prompt: for the receipt it is one
    // attempt, and nothing else reads this record.
    record_success(&mut record, t, &Span::none());
    let out = match result.map(|r| (r.content_type, r.body)) {
        Ok((content_type, RawBody::Full(b))) => full_response(request_id, &content_type, b),
        Ok((_, RawBody::Stream(_))) => error_response(
            request_id,
            &simple(
                ErrorCategory::ProviderError,
                "unexpected stream from the provider",
                None,
            ),
        ),
        Err(e) => error_response(request_id, &e),
    };
    answer(record, out)
}

/// Anthropic's SSE error event, sent when the stream breaks after the first byte (the
/// status line is already gone).
fn sse_error(err: &CanonicalError) -> Bytes {
    let data = stream_error(err);
    Bytes::from(format!("event: error\ndata: {data}\n\n"))
}

/// A complete Messages body in canonical form.
fn read(v: &Value, t: &Target, req: &CanonicalRequest) -> CanonicalResponse {
    let (id, model) = (req.id.clone(), req.model.clone());
    lgw_dialect_messages::parse_response(v, id, model, origin_of(t), &ToolNames::default())
}
