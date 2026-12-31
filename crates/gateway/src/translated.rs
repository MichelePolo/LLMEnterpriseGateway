//! Translated mode: a dialect that has faithful mode (Messages) served by a deployment that
//! cannot take it unchanged. The request goes through the canonical model and the
//! deployment's adapter, as Chat Completions does, and the response is rendered back in
//! the client's dialect (docs/spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia).

use axum::body::Body;
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ErrorCategory, StreamEvent,
};
use lgw_spi::EventStream;
use serde_json::Value;
use tracing::Instrument;

use crate::REQUEST_ID_HEADER;
use crate::chat::sse_response;
use crate::guardrails::{self, approximate_size};
use crate::metering::{Status, UsageRecord};
use crate::pipeline::{Ctx, StreamMeter, simple, span_success};
use crate::runtime::Target;

/// Writes canonical stream events in the client's dialect.
pub trait Renderer: Send {
    /// SSE bytes for one event (possibly none).
    fn on_event(&mut self, ev: &StreamEvent) -> Bytes;
}

/// How a dialect is written back to its client from the canonical model.
pub struct Translated {
    /// A complete response: the response, the gateway's request id, the request.
    pub render: fn(&CanonicalResponse, &str, &CanonicalRequest) -> Value,
    /// A stream renderer for the gateway's request id and the request.
    pub renderer: fn(&str, &CanonicalRequest) -> Box<dyn Renderer>,
}

/// A failed attempt: the error and the usage record, given back for the next deployment of
/// the route. Boxed because the record is large and failure is the cold path.
pub type Failed = Box<(CanonicalError, UsageRecord)>;

/// One attempt on a deployment through its adapter. On failure the record comes back, for
/// the next deployment of the route.
pub async fn attempt(
    ctx: &Ctx<'_>,
    t: &Target,
    request: &CanonicalRequest,
    tr: &Translated,
    span: tracing::Span,
    mut record: UsageRecord,
    input_chars: usize,
) -> Result<Response, Failed> {
    if request.stream {
        return match t
            .adapter
            .stream(&t.deployment, request.clone())
            .instrument(span.clone())
            .await
        {
            Ok(events) => {
                let issued = ctx.answered(&mut record, t, &span);
                record.translated = true;
                let meter = StreamMeter::new(
                    record,
                    ctx.state.metering.clone(),
                    span,
                    t.deployment.upstream_model.clone(),
                    ctx.started,
                    input_chars,
                );
                let renderer = (tr.renderer)(&ctx.request_id, request);
                let mut out = stream(&ctx.request_id, events, renderer, meter);
                out.headers_mut().extend(issued);
                Ok(out)
            }
            Err(e) => Err(Box::new((e, record))),
        };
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
                tracing::info!(request_id = %ctx.request_id, warnings = ?w, "translation warnings");
                record.warnings.extend(w);
            }
            record.translated = true;
            record.usage = Some(resp.usage.clone());
            record.stop_reason = stop;
            let size = approximate_size(&resp.usage);
            let resp = match guardrails::check_response(&mut record, resp, size).await {
                Ok(r) => r,
                Err(e) => return Ok(ctx.withheld(record, t, &span, &e)),
            };
            let issued = ctx.answered(&mut record, t, &span);
            record.status = Status::Success;
            record.http_status = Some(200);
            record.duration_ms = ctx.started.elapsed().as_millis() as u64;
            let rendered = (tr.render)(&resp, &ctx.request_id, request);
            if let Some(c) = record.capture.as_mut() {
                c.push_response(&serde_json::to_vec(&rendered).unwrap_or_default());
            }
            ctx.state.metering.record(&mut record);
            let mut out = axum::Json(rendered).into_response();
            if let Ok(v) = HeaderValue::from_str(&ctx.request_id) {
                out.headers_mut().insert(REQUEST_ID_HEADER, v);
            }
            out.headers_mut().extend(issued);
            Ok(out)
        }
        Err(e) => Err(Box::new((e, record))),
    }
}

struct Translating {
    inner: EventStream,
    renderer: Box<dyn Renderer>,
    meter: StreamMeter,
    done: bool,
}

/// Canonical events rendered for the client as they arrive.
fn stream(
    request_id: &str,
    inner: EventStream,
    renderer: Box<dyn Renderer>,
    meter: StreamMeter,
) -> Response {
    let st = Translating {
        inner,
        renderer,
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
            let bytes = st.renderer.on_event(&ev);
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
