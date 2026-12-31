//! `POST /v1/chat/completions`: Chat Completions in, canonical through the router and an
//! adapter, Chat Completions back; one usage event and one provider span per attempt.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use lgw_canonical::{CanonicalError, ClientContext, Dialect, ErrorCategory, StreamEvent, Tenant};
use lgw_dialect_chat::ingress::{self, SseOut, StreamRenderer};
use lgw_spi::{EventStream, RouteRequest};
use serde_json::Value;
use tracing::Instrument;

use crate::constraints;
use crate::guardrails::{self, approximate_size};
use crate::metering::Status;
use crate::pipeline::{
    Ctx, StreamMeter, admit, begin_attempt, invalid, limit, new_record, provider_span,
    record_failure, simple, span_error, span_success,
};
use crate::runtime::should_fall_back;
use crate::{AppState, REQUEST_ID_HEADER, authenticate, unix_now};

/// The error in the Chat Completions shape, with the request id and `Retry-After`.
pub fn error_response(request_id: &str, err: &CanonicalError) -> Response {
    let (status, body) = ingress::render_error(err);
    let mut resp = (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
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
    resp
}

pub async fn chat_completions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = Ctx {
        state: &state,
        request_id: format!("req_{}", uuid::Uuid::now_v7().simple()),
        started: Instant::now(),
        dialect: Dialect::ChatCompletions,
        render: error_response,
        body: body.clone(),
    };
    let request_id = ctx.request_id.clone();
    let runtime = match state.serving() {
        Ok(rt) => rt,
        Err(e) => return ctx.reject(&e),
    };
    let key = match authenticate(&runtime, &headers) {
        Ok(k) => k.clone(),
        Err(e) => return ctx.reject(&e),
    };
    let Ok(json) = serde_json::from_slice::<Value>(&body) else {
        return ctx.reject(&invalid("the body is not valid JSON"));
    };
    let client = ClientContext {
        dialect: Dialect::ChatCompletions,
        api_key_id: key.id.clone(),
        tenant: Some(Tenant {
            organization_id: key.organization_id.clone(),
            project_id: key.project_id.clone(),
        }),
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        session_hint: None,
        forwardable_headers: None,
        metadata: None,
        constraints: None,
        unknown_fields: None,
    };
    let (mut request, options) = match ingress::parse_request(&json, request_id.clone(), client) {
        Ok(r) => r,
        Err(e) => return ctx.reject(&e),
    };
    request.client.constraints = match constraints::from_headers(&headers) {
        Ok(c) => c,
        Err(e) => return ctx.reject(&e),
    };
    let dry_run = match crate::dry_run::requested(&headers) {
        Ok(d) => d,
        Err(e) => return ctx.reject(&e),
    };
    if !options.dropped_fields.is_empty() {
        tracing::info!(request_id, fields = ?options.dropped_fields, "fields not understood by the gateway were not forwarded");
    }
    let mut record = new_record(&runtime, &key, &request, Dialect::ChatCompletions);
    if dry_run {
        let request = RouteRequest::Chat(&request);
        return crate::dry_run::answer(&ctx, &runtime, &key, request, record, &body, true).await;
    }
    let route = RouteRequest::Chat(&request);
    let (targets, fallback_on) = match admit(&ctx, &runtime, &key, route, &mut record).await {
        Ok(t) => match limit(&state, &runtime, &key, &mut record, &body).await {
            Ok(()) => t,
            Err(e) => return ctx.fail(record, &e),
        },
        Err(e) => return ctx.fail(record, &e),
    };
    let input_chars = body.len();

    for (i, t) in targets.iter().enumerate() {
        let span = provider_span(t, &request);
        begin_attempt(&mut record, t, RouteRequest::Chat(&request));
        let last = i + 1 == targets.len();
        let e: CanonicalError = if request.stream {
            match t
                .adapter
                .stream(&t.deployment, request.clone())
                .instrument(span.clone())
                .await
            {
                Ok(events) => {
                    let issued = ctx.answered(&mut record, t, &span);
                    let meter = StreamMeter::new(
                        record,
                        state.metering.clone(),
                        span,
                        t.deployment.upstream_model.clone(),
                        ctx.started,
                        input_chars,
                    );
                    let mut out = stream_response(
                        &request_id,
                        events,
                        meter,
                        &request.model,
                        options.include_usage,
                    );
                    out.headers_mut().extend(issued);
                    return out;
                }
                Err(e) => e,
            }
        } else {
            match t
                .adapter
                .complete(&t.deployment, request.clone())
                .instrument(span.clone())
                .await
            {
                Ok(resp) => {
                    let size = approximate_size(&resp.usage);
                    let stop = resp.choices.first().map(|c| c.stop_reason);
                    span_success(&span, &t.deployment.upstream_model, &resp.usage, stop);
                    if let Some(id) = &resp.provider_response_id {
                        span.record("gen_ai.response.id", id.as_str());
                    }
                    if let Some(w) = &resp.warnings {
                        tracing::info!(request_id, warnings = ?w, "translation warnings");
                        record.warnings.extend(w);
                    }
                    record.usage = Some(resp.usage.clone());
                    record.stop_reason = stop;
                    let resp = match guardrails::check_response(&mut record, resp, size).await {
                        Ok(r) => r,
                        Err(e) => return ctx.withheld(record, t, &span, &e),
                    };
                    let issued = ctx.answered(&mut record, t, &span);
                    record.status = Status::Success;
                    record.http_status = Some(200);
                    record.duration_ms = ctx.started.elapsed().as_millis() as u64;
                    let rendered = ingress::render_response(&resp, unix_now());
                    if let Some(c) = record.capture.as_mut() {
                        c.push_response_without_logprobs(&rendered);
                    }
                    state.metering.record(&mut record);
                    let mut out = axum::Json(rendered).into_response();
                    if let Ok(v) = HeaderValue::from_str(&request_id) {
                        out.headers_mut().insert(REQUEST_ID_HEADER, v);
                    }
                    out.headers_mut().extend(issued);
                    return out;
                }
                Err(e) => e,
            }
        };
        span_error(&span, &e);
        record_failure(&mut record, t, &span, &e);
        if !last && should_fall_back(&e, &fallback_on) {
            tracing::warn!(request_id, deployment = %t.deployment.id, error = %e, "falling back to the next deployment");
            continue;
        }
        return ctx.fail(record, &e);
    }
    ctx.fail(
        record,
        &simple(ErrorCategory::Internal, "no deployment was tried", None),
    )
}

/// A stream towards the client: canonical events rendered as Chat Completions chunks.
struct StreamState {
    inner: EventStream,
    renderer: StreamRenderer,
    meter: StreamMeter,
    done: bool,
}

fn sse_bytes(out: Vec<SseOut>) -> Bytes {
    let mut s = String::new();
    for o in out {
        match o {
            SseOut::Data(v) => {
                s.push_str("data: ");
                s.push_str(&v.to_string());
                s.push_str("\n\n");
            }
            SseOut::Comment(c) => {
                s.push_str(": ");
                s.push_str(c);
                s.push_str("\n\n");
            }
            SseOut::Done => s.push_str("data: [DONE]\n\n"),
        }
    }
    Bytes::from(s)
}

/// SSE response headers shared by every streaming endpoint.
pub fn sse_response(request_id: &str, body: Body) -> Response {
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(v) = HeaderValue::from_str(request_id) {
        h.insert(REQUEST_ID_HEADER, v);
    }
    resp
}

fn stream_response(
    request_id: &str,
    inner: EventStream,
    meter: StreamMeter,
    model: &str,
    include_usage: bool,
) -> Response {
    let st = StreamState {
        inner,
        renderer: StreamRenderer::new(model.to_string(), unix_now(), include_usage),
        meter,
        done: false,
    };
    let body = futures::stream::unfold(st, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            let mut ev = match st.inner.next().await {
                Some(Ok(ev)) => ev,
                Some(Err(error)) => StreamEvent::Error { error },
                None if st.meter.is_open() => StreamEvent::Error {
                    error: simple(
                        ErrorCategory::ProviderError,
                        "the provider stream ended unexpectedly",
                        None,
                    ),
                },
                None => return None,
            };
            if let Some(error) = st.meter.check(&ev) {
                // The provider stops here too.
                st.inner = futures::stream::empty().boxed();
                ev = StreamEvent::Error { error };
            }
            if let StreamEvent::Extension { ext, .. } = &ev
                && lgw_dialect_chat::forwarded::response_fields(ext)
                    .next()
                    .is_some()
            {
                st.meter.omit_logprobs();
            }
            let bytes = sse_bytes(st.renderer.on_event(&ev));
            st.meter.capture(&bytes);
            st.meter.observe(&ev);
            if matches!(
                ev,
                StreamEvent::ResponseEnd { .. } | StreamEvent::Error { .. }
            ) {
                st.done = true;
            }
            if !bytes.is_empty() {
                return Some((Ok::<_, std::convert::Infallible>(bytes), st));
            }
        }
    });
    sse_response(request_id, Body::from_stream(body))
}
