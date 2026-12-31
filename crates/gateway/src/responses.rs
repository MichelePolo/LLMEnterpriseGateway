//! `POST /v1/responses`: the OpenAI Responses dialect, used by Codex CLI.
//!
//! Faithful mode towards deployments that speak Responses (OpenAI through Bifrost's
//! passthrough route, ADR-0008): the client's own body goes through, so encrypted
//! reasoning, `custom` tools and the item ids Codex sends back are untouched. The other
//! families are served in translated mode: the canonical request goes to their adapter and
//! the answer is rendered as Responses
//! (docs/spec/canonical-mappings.md#responses-servito-da-unaltra-famiglia).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::Response;
use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, ClientContext, Dialect, ProviderFamily, ProviderOrigin, StreamEvent, Tenant,
};
use lgw_dialect_responses::observe::{self, StreamObserver};
use lgw_dialect_responses::render::{StreamRenderer, error_code, render_response};
use lgw_dialect_responses::watch::{StreamWatcher, read_response};
use serde_json::{Value, json};

use crate::chat::error_response;
use crate::faithful::{self, Dialectal, FullSummary, SideParser, origin_of};
use crate::pipeline::{Ctx, invalid};
use crate::translated::{Renderer, Translated};
use crate::{AppState, authenticate};

/// Client headers OpenAI needs. Codex's own headers (`session_id`, `originator`...) stay here.
const FORWARDED: &[&str] = &["openai-beta"];

/// Fields that refer to state in the shared OpenAI account, or that move generation out of
/// the metered request (`background`), per faithful::check_tenant_scope.
const STATEFUL: &[&str] = &[
    "store",
    "previous_response_id",
    "conversation",
    "background",
    "prompt",
];

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

pub async fn responses(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = Ctx {
        state: &state,
        request_id: format!("req_{}", uuid::Uuid::now_v7().simple()),
        started: Instant::now(),
        dialect: Dialect::Responses,
        render: error_response,
        body: body.clone(),
    };
    let rid = ctx.request_id.as_str();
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
    let forwarded: BTreeMap<String, String> = FORWARDED
        .iter()
        .filter_map(|k| header_str(&headers, k).map(|v| (k.to_string(), v.to_string())))
        .collect();
    let client = ClientContext {
        dialect: Dialect::Responses,
        api_key_id: key.id.clone(),
        tenant: Some(Tenant {
            organization_id: key.organization_id.clone(),
            project_id: key.project_id.clone(),
        }),
        user_agent: header_str(&headers, header::USER_AGENT.as_str()).map(str::to_string),
        session_hint: header_str(&headers, "session_id")
            .or_else(|| json.get("prompt_cache_key").and_then(Value::as_str))
            .map(str::to_string),
        forwardable_headers: (!forwarded.is_empty()).then(|| forwarded.clone()),
        metadata: None,
        constraints: None,
        unknown_fields: None,
    };
    // Encrypted reasoning sent back by the client: only OpenAI can read it, and faithful
    // mode forwards it as it is. The origin matters for the canonical view only.
    let origin = ProviderOrigin {
        family: ProviderFamily::Openai,
        deployment: "unknown".into(),
        model: None,
    };
    let mut parsed = match lgw_dialect_responses::ingress::parse_request(
        &json,
        ctx.request_id.clone(),
        client,
        &origin,
    ) {
        Ok(p) => p,
        Err(e) => return ctx.reject(&e),
    };
    parsed.request.client.constraints = match crate::constraints::from_headers(&headers) {
        Ok(c) => c,
        Err(e) => return ctx.reject(&e),
    };
    let dry_run = match crate::dry_run::requested(&headers) {
        Ok(d) => d,
        Err(e) => return ctx.reject(&e),
    };
    if !parsed.dropped_fields.is_empty() {
        tracing::debug!(request_id = rid, fields = ?parsed.dropped_fields, "fields outside the canonical model, forwarded unchanged");
    }
    let dialectal = Dialectal {
        dialect: Dialect::Responses,
        path: "/v1/responses",
        headers: forwarded,
        side_parser: |_, _| Box::new(ResponsesSide(StreamObserver::new())),
        watcher: |t, _| Box::new(ResponsesWatch(StreamWatcher::new(origin_of(t)))),
        read: |v, t, req| read_response(v, req.id.clone(), req.model.clone(), origin_of(t)),
        summarize: |v, _, _| FullSummary {
            usage: observe::usage(v.get("usage")),
            stop: Some(observe::stop_reason(v)),
            response_id: v.get("id").and_then(Value::as_str).map(str::to_string),
        },
        sse_error,
        stateful: STATEFUL,
        forced: &[("store", "false")],
        translated: Some(Translated {
            render: |resp, request_id, req| render_response(resp, request_id, &req.model),
            renderer: |request_id, req| {
                Box::new(ResponsesOut(StreamRenderer::new(request_id, req)))
            },
        }),
    };
    faithful::serve(
        &ctx,
        &runtime,
        &key,
        &parsed.request,
        &body,
        dialectal,
        dry_run,
    )
    .await
}

/// The Responses stream of translated mode. Keepalives are SSE comments, as OpenAI sends.
struct ResponsesOut(StreamRenderer);

impl Renderer for ResponsesOut {
    fn on_event(&mut self, ev: &StreamEvent) -> Bytes {
        if matches!(ev, StreamEvent::Keepalive) {
            return Bytes::from_static(b": keepalive\n\n");
        }
        let mut s = String::new();
        for e in self.0.on_event(ev) {
            s.push_str(&format!("event: {}\ndata: {}\n\n", e.event, e.data));
        }
        Bytes::from(s)
    }
}

struct ResponsesSide(StreamObserver);

impl SideParser for ResponsesSide {
    fn on_event(&mut self, data: &Value) -> Vec<StreamEvent> {
        self.0.on_event(data)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        self.0.finish()
    }
}

/// The same stream, read whole for the content rules.
struct ResponsesWatch(StreamWatcher);

impl SideParser for ResponsesWatch {
    fn on_event(&mut self, data: &Value) -> Vec<StreamEvent> {
        self.0.on_event(data)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        self.0.finish()
    }

    /// Codex does not read our `error` event: it would ask again, without saying why.
    fn blocked(&self, error: &CanonicalError) -> Option<Bytes> {
        let data = self.0.failed(error);
        Some(Bytes::from(format!(
            "event: response.failed\ndata: {data}\n\n"
        )))
    }
}

/// The Responses in-stream `error` event, sent when the stream breaks after the first byte.
fn sse_error(err: &CanonicalError) -> Bytes {
    let data = json!({"type": "error", "code": error_code(err), "message": err.message, "param": err.field});
    Bytes::from(format!("event: error\ndata: {data}\n\n"))
}
