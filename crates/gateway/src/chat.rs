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
use lgw_canonical::{
    CanonicalError, CanonicalRequest, ClientContext, Dialect, ErrorCategory, StopReason,
    StreamEvent, Tenant, Usage,
};
use lgw_dialect_chat::ingress::{self, SseOut, StreamRenderer};
use lgw_spi::EventStream;
use serde_json::Value;
use tracing::{Instrument, Span, field};

use crate::metering::{Attempt, Status, UsageRecord, estimated_usage};
use crate::runtime::{Target, should_fall_back};
use crate::{AppState, REQUEST_ID_HEADER, authenticate, unix_now};

fn category_name(c: ErrorCategory) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The error in the client's dialect, with the request id and `Retry-After`.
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

fn invalid(message: &str) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::InvalidRequest,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: None,
        provider: None,
    }
}

fn simple(category: ErrorCategory, message: String, field: Option<&str>) -> CanonicalError {
    CanonicalError {
        category,
        retryable: false,
        retry_after: None,
        message,
        field: field.map(str::to_string),
        provider: None,
    }
}

/// Span of one call to a provider, named and tagged after the OpenTelemetry GenAI
/// conventions.
fn provider_span(t: &Target, req: &CanonicalRequest) -> Span {
    let g = req.generation.as_ref();
    tracing::info_span!(
        "chat",
        otel.name = %format!("chat {}", t.deployment.upstream_model),
        otel.kind = "client",
        otel.status_code = field::Empty,
        gen_ai.operation.name = "chat",
        gen_ai.provider.name = t.provider_family.as_str(),
        gen_ai.request.model = %t.deployment.upstream_model,
        gen_ai.request.max_tokens = g.and_then(|g| g.max_output_tokens),
        gen_ai.request.temperature = g.and_then(|g| g.temperature),
        gen_ai.response.id = field::Empty,
        gen_ai.response.model = field::Empty,
        gen_ai.response.finish_reasons = field::Empty,
        gen_ai.usage.input_tokens = field::Empty,
        gen_ai.usage.output_tokens = field::Empty,
        error.type = field::Empty,
        lgw.request.id = %req.id,
        lgw.deployment.id = %t.deployment.id,
        lgw.model = %req.model,
    )
}

fn span_success(span: &Span, upstream_model: &str, usage: &Usage, stop: Option<StopReason>) {
    span.record("gen_ai.response.model", upstream_model);
    span.record(
        "gen_ai.usage.input_tokens",
        usage.input_tokens
            + usage.cache_read_tokens.unwrap_or(0)
            + usage.cache_write_tokens.unwrap_or(0),
    );
    span.record("gen_ai.usage.output_tokens", usage.output_tokens);
    if let Some(s) = stop {
        span.record(
            "gen_ai.response.finish_reasons",
            lgw_dialect_chat::finish_reason(s),
        );
    }
}

fn span_error(span: &Span, err: &CanonicalError) {
    span.record("otel.status_code", "ERROR");
    span.record("error.type", category_name(err.category).as_str());
}

pub async fn chat_completions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let started = Instant::now();
    let request_id = format!("req_{}", uuid::Uuid::now_v7().simple());
    let Some(runtime) = state.runtime() else {
        return error_response(
            &request_id,
            &simple(
                ErrorCategory::ProviderOverloaded,
                "the node has no configuration snapshot yet".into(),
                None,
            ),
        );
    };
    let key = match authenticate(&runtime, &headers) {
        Ok(k) => k.clone(),
        Err(e) => return error_response(&request_id, &e),
    };
    let Ok(json) = serde_json::from_slice::<Value>(&body) else {
        return error_response(&request_id, &invalid("the body is not valid JSON"));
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
    };
    let (request, options) = match ingress::parse_request(&json, request_id.clone(), client) {
        Ok(r) => r,
        Err(e) => return error_response(&request_id, &e),
    };
    if !options.dropped_fields.is_empty() {
        tracing::info!(request_id, fields = ?options.dropped_fields, "fields not understood by the gateway were not forwarded");
    }

    let mut record = UsageRecord {
        request_id: request_id.clone(),
        config_version: runtime.snapshot.version(),
        organization_id: key.organization_id.clone(),
        project_id: key.project_id.clone(),
        api_key_id: key.id.clone(),
        model: request.model.clone(),
        deployment: None,
        dialect: Dialect::ChatCompletions,
        stream: request.stream,
        usage: None,
        status: Status::Error,
        stop_reason: None,
        error_category: None,
        http_status: None,
        attempts: vec![],
        time_to_first_token_ms: None,
        duration_ms: 0,
    };
    let fail = |mut record: UsageRecord, err: &CanonicalError| {
        let resp = error_response(&request_id, err);
        record.error_category = Some(category_name(err.category));
        record.http_status = Some(resp.status().as_u16());
        record.duration_ms = started.elapsed().as_millis() as u64;
        state.metering.record(&record);
        resp
    };

    let Some(model) = runtime
        .snapshot
        .model(&request.model)
        .filter(|m| m.visible_to(&key.project_id))
    else {
        return fail(
            record,
            &simple(
                ErrorCategory::NotFound,
                format!("Il modello {} non esiste", request.model),
                Some("model"),
            ),
        );
    };
    if !key.allows(&model.name) {
        return fail(
            record,
            &simple(
                ErrorCategory::Permission,
                format!("La chiave non può usare il modello {}", model.name),
                Some("model"),
            ),
        );
    }
    let targets = match runtime.plan(model, &request) {
        Ok(t) => t,
        Err(e) => return fail(record, &e),
    };
    let fallback_on = model.route.fallback_on.clone();
    let input_chars = body.len();

    for (i, t) in targets.iter().enumerate() {
        let span = provider_span(t, &request);
        let last = i + 1 == targets.len();
        if request.stream {
            match t
                .adapter
                .stream(&t.deployment, request.clone())
                .instrument(span.clone())
                .await
            {
                Ok(events) => {
                    record.attempts.push(Attempt {
                        deployment_id: t.deployment.id.clone(),
                        error_category: None,
                    });
                    record.deployment = Some((
                        t.deployment.id.clone(),
                        t.provider_family.as_str().into(),
                        t.deployment.upstream_model.clone(),
                    ));
                    return stream_response(
                        &state,
                        events,
                        record,
                        span,
                        t.deployment.upstream_model.clone(),
                        options.include_usage,
                        started,
                        input_chars,
                    );
                }
                Err(e) => {
                    span_error(&span, &e);
                    record.attempts.push(Attempt {
                        deployment_id: t.deployment.id.clone(),
                        error_category: Some(category_name(e.category)),
                    });
                    if !last && should_fall_back(&e, &fallback_on) {
                        tracing::warn!(request_id, deployment = %t.deployment.id, error = %e, "falling back to the next deployment");
                        continue;
                    }
                    return fail(record, &e);
                }
            }
        }
        match t
            .adapter
            .complete(&t.deployment, request.clone())
            .instrument(span.clone())
            .await
        {
            Ok(resp) => {
                let stop = resp.choices.first().map(|c| c.stop_reason);
                span_success(&span, &t.deployment.upstream_model, &resp.usage, stop);
                if let Some(id) = &resp.provider_response_id {
                    span.record("gen_ai.response.id", id.as_str());
                }
                if let Some(w) = &resp.warnings {
                    tracing::info!(request_id, warnings = ?w, "translation warnings");
                }
                record.attempts.push(Attempt {
                    deployment_id: t.deployment.id.clone(),
                    error_category: None,
                });
                record.deployment = Some((
                    t.deployment.id.clone(),
                    t.provider_family.as_str().into(),
                    t.deployment.upstream_model.clone(),
                ));
                record.usage = Some(resp.usage.clone());
                record.status = Status::Success;
                record.stop_reason = stop;
                record.http_status = Some(200);
                record.duration_ms = started.elapsed().as_millis() as u64;
                state.metering.record(&record);
                let mut out =
                    axum::Json(ingress::render_response(&resp, unix_now())).into_response();
                if let Ok(v) = HeaderValue::from_str(&request_id) {
                    out.headers_mut().insert(REQUEST_ID_HEADER, v);
                }
                return out;
            }
            Err(e) => {
                span_error(&span, &e);
                record.attempts.push(Attempt {
                    deployment_id: t.deployment.id.clone(),
                    error_category: Some(category_name(e.category)),
                });
                if !last && should_fall_back(&e, &fallback_on) {
                    tracing::warn!(request_id, deployment = %t.deployment.id, error = %e, "falling back to the next deployment");
                    continue;
                }
                return fail(record, &e);
            }
        }
    }
    fail(
        record,
        &simple(
            ErrorCategory::Internal,
            "no deployment was tried".into(),
            None,
        ),
    )
}

/// State of a stream towards the client. If it is dropped before the end (the client went
/// away), the usage event is still recorded, with estimated numbers.
struct StreamState {
    inner: EventStream,
    renderer: StreamRenderer,
    record: Option<UsageRecord>,
    metering: crate::metering::Metering,
    span: Span,
    upstream_model: String,
    started: Instant,
    input_chars: usize,
    output_chars: usize,
    done: bool,
}

impl StreamState {
    fn finish(&mut self, status: Status, usage: Usage, error: Option<&CanonicalError>) {
        let Some(mut record) = self.record.take() else {
            return;
        };
        match error {
            Some(e) => {
                span_error(&self.span, e);
                record.error_category = Some(category_name(e.category));
            }
            None => span_success(&self.span, &self.upstream_model, &usage, record.stop_reason),
        }
        record.status = status;
        record.usage = Some(usage);
        record.http_status = Some(200);
        record.duration_ms = self.started.elapsed().as_millis() as u64;
        self.metering.record(&record);
    }

    fn observe(&mut self, ev: &StreamEvent) {
        let Some(record) = self.record.as_mut() else {
            return;
        };
        match ev {
            StreamEvent::TextDelta { text, .. } | StreamEvent::ReasoningDelta { text, .. } => {
                self.output_chars += text.len();
                record
                    .time_to_first_token_ms
                    .get_or_insert(self.started.elapsed().as_millis() as u64);
            }
            StreamEvent::ToolInputDelta { raw, .. } => {
                self.output_chars += raw.len();
                record
                    .time_to_first_token_ms
                    .get_or_insert(self.started.elapsed().as_millis() as u64);
            }
            StreamEvent::ChoiceEnd { stop_reason, .. } => {
                record.stop_reason.get_or_insert(*stop_reason);
            }
            StreamEvent::ResponseEnd { usage, warnings } => {
                if let Some(w) = warnings {
                    tracing::info!(request_id = %record.request_id, warnings = ?w, "translation warnings");
                }
                let usage = usage.clone();
                self.finish(Status::Success, usage, None);
            }
            StreamEvent::Error { error } => {
                let usage = estimated_usage(self.input_chars, self.output_chars);
                let error = error.clone();
                self.finish(Status::Error, usage, Some(&error));
            }
            _ => {}
        }
    }
}

impl Drop for StreamState {
    fn drop(&mut self) {
        if self.record.is_some() {
            let usage = estimated_usage(self.input_chars, self.output_chars);
            self.finish(Status::ClientAborted, usage, None);
        }
    }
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

#[allow(clippy::too_many_arguments)]
fn stream_response(
    state: &AppState,
    inner: EventStream,
    record: UsageRecord,
    span: Span,
    upstream_model: String,
    include_usage: bool,
    started: Instant,
    input_chars: usize,
) -> Response {
    let request_id = record.request_id.clone();
    let st = StreamState {
        inner,
        renderer: StreamRenderer::new(record.model.clone(), unix_now(), include_usage),
        record: Some(record),
        metering: state.metering.clone(),
        span,
        upstream_model,
        started,
        input_chars,
        output_chars: 0,
        done: false,
    };
    let body = futures::stream::unfold(st, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            let ev = match st.inner.next().await {
                Some(Ok(ev)) => ev,
                Some(Err(error)) => StreamEvent::Error { error },
                None => {
                    if st.record.is_some() {
                        StreamEvent::Error {
                            error: simple(
                                ErrorCategory::ProviderError,
                                "the provider stream ended unexpectedly".into(),
                                None,
                            ),
                        }
                    } else {
                        return None;
                    }
                }
            };
            st.observe(&ev);
            if matches!(
                ev,
                StreamEvent::ResponseEnd { .. } | StreamEvent::Error { .. }
            ) {
                st.done = true;
            }
            let bytes = sse_bytes(st.renderer.on_event(&ev));
            if !bytes.is_empty() {
                return Some((Ok::<_, std::convert::Infallible>(bytes), st));
            }
        }
    });
    let mut resp = Response::new(Body::from_stream(body));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        h.insert(REQUEST_ID_HEADER, v);
    }
    resp
}
