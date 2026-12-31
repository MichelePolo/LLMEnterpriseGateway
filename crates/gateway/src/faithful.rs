//! Faithful mode (ADR-0008), shared by every client dialect that has it: the request is
//! parsed to canonical form for keys, routing and metering, but the provider receives the
//! client's own body (only `model` becomes the deployment's) and the client receives the
//! provider's body unchanged, streamed as it arrives. A copy of the stream is parsed on
//! the side to fill the usage event and the span. When content rules look at the response,
//! that copy comes first: the client gets the same bytes, one whole event at a time, once
//! the rules have seen them (ADR-0063).
//!
//! A deployment that cannot take the dialect unchanged is served in translated mode
//! ([`crate::translated`]) when the dialect has it; fallback moves between the two modes.

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{HeaderValue, header};
use axum::response::Response;
use bytes::{Bytes, BytesMut};
use futures::StreamExt;
use lgw_adapter_common::{SseEvent, SseSplitter, WholeEvent, WholeEvents};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, Dialect, ErrorCategory, ProviderFamily,
    ProviderOrigin, StopReason, StreamEvent, Usage,
};
use lgw_config::ApiKey;
use lgw_spi::{ByteStream, RawBody, RawRequest, RouteRequest};
use serde_json::Value;
use serde_json::value::RawValue;
use tracing::Instrument;

use crate::chat::sse_response;
use crate::guardrails;
use crate::metering::{Status, UsageRecord};
use crate::pipeline::{
    Ctx, StreamMeter, admit, begin_attempt, invalid, limit, new_record, provider_span,
    record_failure, simple, span_error, span_success,
};
use crate::runtime::{Runtime, Target, should_fall_back};
use crate::translated::{self, Failed, Translated};
use crate::{REQUEST_ID_HEADER, TRANSLATED_HEADER};

/// Reads a provider stream on the side, as canonical events for the meter.
pub trait SideParser: Send {
    /// One SSE event's JSON data.
    fn on_event(&mut self, data: &Value) -> Vec<StreamEvent>;
    /// The provider stream ended; events still owed (an error if it ended early).
    fn finish(&mut self) -> Vec<StreamEvent>;
    /// What the client gets instead of the last event when a content rule blocks it, if the
    /// dialect has something better than its usual error event.
    fn blocked(&self, _error: &CanonicalError) -> Option<Bytes> {
        None
    }
}

/// What a complete (non-streamed) provider body says about usage.
pub struct FullSummary {
    pub usage: Usage,
    pub stop: Option<StopReason>,
    pub response_id: Option<String>,
}

/// The dialect-specific parts of faithful mode.
pub struct Dialectal {
    pub dialect: Dialect,
    pub path: &'static str,
    /// Client headers the provider needs.
    pub headers: BTreeMap<String, String>,
    pub side_parser: fn(&Target, &CanonicalRequest) -> Box<dyn SideParser>,
    /// The same for a stream the content rules look at: everything an event says comes out
    /// with that event.
    pub watcher: fn(&Target, &CanonicalRequest) -> Box<dyn SideParser>,
    /// A complete provider body in canonical form, for the content rules.
    pub read: fn(&Value, &Target, &CanonicalRequest) -> CanonicalResponse,
    pub summarize: fn(&Value, &Target, &CanonicalRequest) -> FullSummary,
    /// The dialect's in-stream error event, for a stream that breaks after the first byte.
    pub sse_error: fn(&CanonicalError) -> Bytes,
    /// Top-level fields refused when set (not null or `false`): they point at state kept in
    /// the provider account, which every tenant of the deployment shares.
    pub stateful: &'static [&'static str],
    /// Top-level fields always set to these raw JSON values, whatever the client sent, so
    /// that the provider keeps nothing on its side (Responses stores by default).
    pub forced: &'static [(&'static str, &'static str)],
    /// How deployments that cannot take the dialect unchanged are served; `None`: they are
    /// left out of the route.
    pub translated: Option<Translated>,
}

/// Keys that name resources kept in the provider account (files, vector stores,
/// containers), refused anywhere in a faithful body.
const PROVIDER_RESOURCE_KEYS: &[&str] = &[
    "file_id",
    "file_ids",
    "vector_store_ids",
    "container",
    "container_id",
];

/// Positions whose values are the client's own schemas or tool inputs: data of the
/// client, not references the provider resolves. Positions only, never content: `#` is any
/// array index. A key with one of these names anywhere else is checked like the rest.
const CLIENT_DATA: &[&[&str]] = &[
    &["tools", "#", "input_schema"],
    &["tools", "#", "parameters"],
    &["tools", "#", "tools", "#", "parameters"],
    &["text", "format", "schema"],
    &["output_config", "format", "schema"],
];

/// Tool inputs the model wrote in an earlier turn (Messages `tool_use` blocks).
const TOOL_INPUT: &[&str] = &["messages", "#", "content", "#", "input"];

fn at(path: &[&str], pattern: &[&str]) -> bool {
    path.len() == pattern.len() && path.iter().zip(pattern).all(|(p, q)| p == q)
}

fn unsupported_state(field: &str, what: &str) -> CanonicalError {
    simple(
        ErrorCategory::UnsupportedFeature,
        format!("{what}: lo stato lato provider non è separato per tenant e non è supportato"),
        Some(field),
    )
}

/// The first provider resource key found in `v` (at `path`), skipping the client's own data.
fn provider_resource<'a>(v: &'a Value, path: &mut Vec<&'a str>) -> Option<&'static str> {
    match v {
        Value::Object(o) => {
            let tool_use = matches!(
                o.get("type").and_then(Value::as_str),
                Some("tool_use" | "server_tool_use")
            );
            for (k, child) in o {
                if let Some(hit) = PROVIDER_RESOURCE_KEYS.iter().find(|r| **r == k.as_str()) {
                    return Some(hit);
                }
                path.push(k.as_str());
                let skip =
                    CLIENT_DATA.iter().any(|p| at(path, p)) || (tool_use && at(path, TOOL_INPUT));
                let hit = if skip {
                    None
                } else {
                    provider_resource(child, path)
                };
                path.pop();
                if hit.is_some() {
                    return hit;
                }
            }
            None
        }
        Value::Array(a) => a.iter().find_map(|child| {
            path.push("#");
            let hit = provider_resource(child, path);
            path.pop();
            hit
        }),
        _ => None,
    }
}

/// Parses the body refusing duplicate keys at any depth: the provider's parser might keep
/// a different copy than ours, and every check here must see what the provider sees.
pub fn parse_strict(body: &[u8]) -> Result<Value, CanonicalError> {
    use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
    struct Strict;
    impl<'de> DeserializeSeed<'de> for Strict {
        type Value = Value;
        fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Strict {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON")
        }
        fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
            Ok(Value::Bool(v))
        }
        fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
            Ok(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number))
        }
        fn visit_str<E>(self, v: &str) -> Result<Value, E> {
            Ok(Value::String(v.to_string()))
        }
        fn visit_string<E>(self, v: String) -> Result<Value, E> {
            Ok(Value::String(v))
        }
        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
            let mut out = vec![];
            while let Some(v) = a.next_element_seed(Strict)? {
                out.push(v);
            }
            Ok(Value::Array(out))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Value, A::Error> {
            let mut out = serde_json::Map::new();
            while let Some(k) = a.next_key::<String>()? {
                let v = a.next_value_seed(Strict)?;
                if out.insert(k.clone(), v).is_some() {
                    return Err(de::Error::custom(format!("duplicate key {k}")));
                }
            }
            Ok(Value::Object(out))
        }
    }
    let mut de = serde_json::Deserializer::from_slice(body);
    let v = Strict
        .deserialize(&mut de)
        .map_err(|e| invalid(&format!("invalid JSON body: {e}")))?;
    de.end()
        .map_err(|_| invalid("trailing data after the JSON body"))?;
    Ok(v)
}

/// Faithful mode sends the client's body with the gateway's provider credentials, shared
/// by every tenant of the deployment: anything that refers to state kept in that provider
/// account (stored responses, conversations, files, vector stores, containers) would let
/// one tenant reach another's data, or generate outside the metered request. Refused until
/// provider state is scoped per tenant. The check runs on the bytes that are forwarded.
pub fn check_tenant_scope(body: &[u8], stateful: &[&str]) -> Result<(), CanonicalError> {
    let body = parse_strict(body)?;
    for field in stateful {
        if body
            .get(*field)
            .is_some_and(|v| !v.is_null() && *v != Value::Bool(false))
        {
            return Err(unsupported_state(field, field));
        }
    }
    if let Some(key) = provider_resource(&body, &mut vec![]) {
        return Err(unsupported_state(
            key,
            &format!("i riferimenti a risorse del provider ({key})"),
        ));
    }
    Ok(())
}

pub fn origin_of(t: &Target) -> ProviderOrigin {
    ProviderOrigin {
        family: t.deployment.family,
        deployment: t.deployment.id.clone(),
        model: Some(t.deployment.upstream_model.clone()),
    }
}

/// The body with `model` set to the deployment's model. Only the top level is re-encoded:
/// every nested value keeps its exact bytes, so tool inputs and cached prefixes are
/// unchanged.
pub fn with_model(
    body: &Bytes,
    model: &str,
    forced: &[(&str, &str)],
) -> Result<Bytes, CanonicalError> {
    let mut top: BTreeMap<String, Box<RawValue>> =
        serde_json::from_slice(body).map_err(|_| invalid("the body is not a JSON object"))?;
    for (k, v) in forced {
        let v =
            RawValue::from_string((*v).to_string()).map_err(|_| invalid("invalid forced value"))?;
        top.insert((*k).to_string(), v);
    }
    let value = RawValue::from_string(serde_json::to_string(model).unwrap_or_default())
        .map_err(|_| invalid("invalid model"))?;
    top.insert("model".into(), value);
    serde_json::to_vec(&top)
        .map(Bytes::from)
        .map_err(|_| invalid("the body cannot be re-encoded"))
}

/// Targets that can take this dialect: unchanged, or through translation when the dialect
/// has it.
pub fn usable_targets(
    targets: Vec<Target>,
    dialect: Dialect,
    model: &str,
    translated: bool,
) -> Result<Vec<Target>, CanonicalError> {
    let out: Vec<Target> = targets
        .into_iter()
        .filter(|t| translated || t.adapter.can_forward(&t.deployment, dialect))
        .collect();
    if out.is_empty() {
        let name = serde_json::to_value(dialect)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        return Err(simple(
            ErrorCategory::UnsupportedFeature,
            format!(
                "Il modello {model} non ha deployment che accettano il dialetto {name} senza traduzione"
            ),
            Some("model"),
        ));
    }
    Ok(out)
}

pub fn full_response(request_id: &str, content_type: &str, bytes: Bytes) -> Response {
    let mut out = Response::new(Body::from(bytes));
    let h = out.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(content_type).unwrap_or(HeaderValue::from_static("application/json")),
    );
    if let Ok(v) = HeaderValue::from_str(request_id) {
        h.insert(REQUEST_ID_HEADER, v);
    }
    out
}

/// Routes one inference request: faithful mode on the deployments that take the dialect
/// unchanged, translated mode on the others; fallback before the first byte and one usage
/// event.
pub async fn serve(
    ctx: &Ctx<'_>,
    runtime: &Runtime,
    key: &ApiKey,
    request: &CanonicalRequest,
    body: &Bytes,
    d: Dialectal,
    dry_run: bool,
) -> Response {
    let mut record = new_record(runtime, key, request, d.dialect);
    if let Err(e) = check_tenant_scope(body, d.stateful) {
        if dry_run {
            return crate::dry_run::refuse(ctx, &record, &e);
        }
        return ctx.fail(record, &e);
    }
    if dry_run {
        let request = RouteRequest::Chat(request);
        return crate::dry_run::answer(ctx, runtime, key, request, record, body, true).await;
    }
    let route = RouteRequest::Chat(request);
    let admitted = admit(ctx, runtime, key, route, &mut record).await;
    let usable = admitted.and_then(|(t, f)| {
        let usable = usable_targets(t, d.dialect, &request.model, d.translated.is_some())?;
        Ok((usable, f))
    });
    let (targets, fallback_on) = match usable {
        Ok(t) => match limit(ctx.state, runtime, key, &mut record, body).await {
            Ok(()) => t,
            Err(e) => return ctx.fail(record, &e),
        },
        Err(e) => return ctx.fail(record, &e),
    };
    for (i, t) in targets.iter().enumerate() {
        let span = provider_span(t, request);
        begin_attempt(&mut record, t, RouteRequest::Chat(request));
        let last = i + 1 == targets.len();
        let translate = d
            .translated
            .as_ref()
            .filter(|_| !t.adapter.can_forward(&t.deployment, d.dialect));
        let outcome = match translate {
            Some(tr) => {
                translated::attempt(ctx, t, request, tr, span.clone(), record, body.len()).await
            }
            None => {
                span.record("lgw.faithful", true);
                forward(ctx, request, body, &d, t, span.clone(), record).await
            }
        };
        let e = match outcome {
            Ok(mut out) => {
                if translate.is_some() {
                    out.headers_mut()
                        .insert(TRANSLATED_HEADER, HeaderValue::from_static("true"));
                }
                return out;
            }
            Err(failed) => {
                let (e, back) = *failed;
                record = back;
                e
            }
        };
        span_error(&span, &e);
        record_failure(&mut record, t, &span, &e);
        if !last && should_fall_back(&e, &fallback_on) {
            tracing::warn!(request_id = %ctx.request_id, deployment = %t.deployment.id, error = %e, "falling back to the next deployment");
            continue;
        }
        return ctx.fail(record, &e);
    }
    ctx.fail(
        record,
        &simple(ErrorCategory::Internal, "no deployment was tried", None),
    )
}

/// One faithful attempt. On failure the record comes back, for the next deployment.
async fn forward(
    ctx: &Ctx<'_>,
    request: &CanonicalRequest,
    body: &Bytes,
    d: &Dialectal,
    t: &Target,
    span: tracing::Span,
    mut record: UsageRecord,
) -> Result<Response, Failed> {
    let raw = match with_model(body, &t.deployment.upstream_model, d.forced) {
        Ok(b) => RawRequest {
            dialect: d.dialect,
            path: d.path.into(),
            body: b,
            headers: d.headers.clone(),
        },
        Err(e) => return Err(Box::new((e, record))),
    };
    let resp = match t
        .adapter
        .forward(&t.deployment, raw)
        .instrument(span.clone())
        .await
    {
        Ok(resp) => resp,
        Err(e) => return Err(Box::new((e, record))),
    };
    let (mut out, issued) = match resp.body {
        RawBody::Stream(bytes) => {
            let issued = ctx.answered(&mut record, t, &span);
            let meter = StreamMeter::new(
                record,
                ctx.state.metering.clone(),
                span,
                t.deployment.upstream_model.clone(),
                ctx.started,
                body.len(),
            );
            let side = if meter.is_watched() {
                (d.watcher)(t, request)
            } else {
                (d.side_parser)(t, request)
            };
            let family = t.deployment.family;
            let out = relay(&ctx.request_id, bytes, side, meter, d.sse_error, family);
            (out, issued)
        }
        RawBody::Full(bytes) => {
            let json = serde_json::from_slice::<Value>(&bytes).ok();
            if let Some(v) = &json {
                let s = (d.summarize)(v, t, request);
                span_success(&span, &t.deployment.upstream_model, &s.usage, s.stop);
                if let Some(id) = &s.response_id {
                    span.record("gen_ai.response.id", id.as_str());
                }
                record.usage = Some(s.usage);
                record.stop_reason = s.stop;
            }
            if record.response_rules.is_some() {
                let checked = match json.map(|v| (d.read)(&v, t, request)) {
                    Some(r) => guardrails::check_response(&mut record, r, bytes.len()).await,
                    None => Err(unreadable()),
                };
                if let Err(e) = checked {
                    return Ok(ctx.withheld(record, t, &span, &e));
                }
            }
            let issued = ctx.answered(&mut record, t, &span);
            record.status = Status::Success;
            record.http_status = Some(200);
            record.duration_ms = ctx.started.elapsed().as_millis() as u64;
            if let Some(c) = record.capture.as_mut() {
                c.push_response(&bytes);
            }
            ctx.state.metering.record(&mut record);
            let out = full_response(&ctx.request_id, &resp.content_type, bytes);
            (out, issued)
        }
    };
    out.headers_mut().extend(issued);
    Ok(out)
}

/// The content rules look at what the provider sends, and this cannot be read.
fn unreadable() -> CanonicalError {
    simple(
        ErrorCategory::ProviderError,
        "the provider sent something the guardrails cannot read",
        None,
    )
}

/// How the bytes of a faithful stream are cut on their way to the client.
enum Events {
    /// As they arrive.
    AsTheyCome(SseSplitter),
    /// One event at a time, for the content rules.
    Whole(WholeEvents),
}

/// A faithful stream: bytes go to the client as they arrive, and a copy is parsed for the
/// usage event.
struct Relay {
    inner: ByteStream,
    events: Events,
    side: Box<dyn SideParser>,
    meter: StreamMeter,
    sse_error: fn(&CanonicalError) -> Bytes,
    family: ProviderFamily,
    done: bool,
}

impl Relay {
    /// Reads a chunk and returns what goes to the client: the chunk itself or, when content
    /// rules look at the stream, the events it completes. An event over the limit of the
    /// splitter stops the stream: the chunk is not passed on.
    fn pass(&mut self, chunk: Bytes) -> Bytes {
        let family = self.family;
        let too_large = |_| lgw_adapter_common::event_too_large(family);
        match &mut self.events {
            Events::AsTheyCome(splitter) => match splitter.push(&chunk).map_err(too_large) {
                Ok(events) => {
                    self.observe(&chunk, events);
                    chunk
                }
                Err(e) => self.fail(e),
            },
            Events::Whole(whole) => match whole.push(&chunk).map_err(too_large) {
                Ok(events) => self.pass_events(events),
                Err(e) => self.fail(e),
            },
        }
    }

    /// The events the content rules let through; at the first they do not, the error.
    fn pass_events(&mut self, events: Vec<WholeEvent>) -> Bytes {
        let mut out = BytesMut::new();
        for (raw, event) in events {
            let mut said = vec![];
            if let Some(ev) = event.filter(|e| e.data.trim() != "[DONE]") {
                let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                    out.extend_from_slice(&self.fail(unreadable()));
                    break;
                };
                said = self.side.on_event(&v);
            }
            if let Some(e) = said.iter().find_map(|c| self.meter.check(c)) {
                let told = self.side.blocked(&e);
                out.extend_from_slice(&self.fail_with(e, told));
                break;
            }
            self.meter.capture(&raw);
            for c in &said {
                self.meter.observe(c);
            }
            out.extend_from_slice(&raw);
        }
        out.freeze()
    }

    /// Reads for the usage what goes to the client.
    fn observe(&mut self, chunk: &[u8], events: Vec<SseEvent>) {
        self.meter.capture(chunk);
        for ev in events {
            let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                continue;
            };
            for c in self.side.on_event(&v) {
                self.meter.observe(&c);
            }
        }
    }

    /// Ends the stream with `error`, told to the client in its dialect. The provider stops
    /// here too.
    fn fail(&mut self, error: CanonicalError) -> Bytes {
        self.fail_with(error, None)
    }

    fn fail_with(&mut self, error: CanonicalError, told: Option<Bytes>) -> Bytes {
        self.done = true;
        self.inner = futures::stream::empty().boxed();
        let bytes = told.unwrap_or_else(|| (self.sse_error)(&error));
        self.meter.capture(&bytes);
        self.meter.observe(&StreamEvent::Error { error });
        bytes
    }

    /// End of the provider stream. Returns the error to tell the client about when the
    /// stream stopped before its last event.
    fn observe_end(&mut self) -> Option<CanonicalError> {
        let mut error = None;
        for c in self.side.finish() {
            if let StreamEvent::Error { error: e } = &c {
                error = Some(e.clone());
            }
            self.meter.observe(&c);
        }
        error
    }
}

fn relay(
    request_id: &str,
    inner: ByteStream,
    side: Box<dyn SideParser>,
    meter: StreamMeter,
    sse_error: fn(&CanonicalError) -> Bytes,
    family: ProviderFamily,
) -> Response {
    let st = Relay {
        inner,
        events: if meter.is_watched() {
            Events::Whole(WholeEvents::default())
        } else {
            Events::AsTheyCome(SseSplitter::default())
        },
        side,
        meter,
        sse_error,
        family,
        done: false,
    };
    let body = futures::stream::unfold(st, |mut st| async move {
        loop {
            if st.done {
                return None;
            }
            let bytes = match st.inner.next().await {
                Some(Ok(chunk)) => st.pass(chunk),
                Some(Err(error)) => st.fail(error),
                None => {
                    st.done = true;
                    let error = st.observe_end()?;
                    (st.sse_error)(&error)
                }
            };
            // Half an event waits for the rest.
            if !bytes.is_empty() {
                return Some((Ok::<_, std::convert::Infallible>(bytes), st));
            }
        }
    });
    sse_response(request_id, Body::from_stream(body))
}
