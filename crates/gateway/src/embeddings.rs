//! `POST /v1/embeddings`: OpenAI embeddings in, canonical through the router and an
//! adapter, vectors back; one usage event and one provider span per attempt. No streaming
//! and no batch splitting (docs/spec/canonical-model.md#embedding).

use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use bytes::Bytes;
use lgw_canonical::{CanonicalError, ClientContext, Dialect, ErrorCategory, Tenant};
use lgw_dialect_embeddings::{check_dimensions, ingress};
use lgw_spi::RouteRequest;
use serde_json::Value;
use tracing::Instrument;

use crate::chat::error_response;
use crate::metering::Status;
use crate::pipeline::{
    Ctx, admit, begin_attempt, embedding_span, invalid, limit, new_embedding_record,
    record_failure, simple, span_error, span_success,
};
use crate::runtime::should_fall_back;
use crate::{AppState, REQUEST_ID_HEADER, authenticate};

pub async fn embeddings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ctx = Ctx {
        state: &state,
        request_id: format!("req_{}", uuid::Uuid::now_v7().simple()),
        started: Instant::now(),
        dialect: Dialect::Embeddings,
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
        dialect: Dialect::Embeddings,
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
    let (mut request, dropped) = match ingress::parse_request(&json, request_id.clone(), client) {
        Ok(r) => r,
        Err(e) => return ctx.reject(&e),
    };
    request.client.constraints = match crate::constraints::from_headers(&headers) {
        Ok(c) => c,
        Err(e) => return ctx.reject(&e),
    };
    let dry_run = match crate::dry_run::requested(&headers) {
        Ok(d) => d,
        Err(e) => return ctx.reject(&e),
    };
    if !dropped.is_empty() {
        tracing::info!(request_id, fields = ?dropped, "fields not understood by the gateway were not forwarded");
    }
    let mut record = new_embedding_record(&runtime, &key, &request);
    if dry_run {
        let request = RouteRequest::Embeddings(&request);
        return crate::dry_run::answer(&ctx, &runtime, &key, request, record, &body, true).await;
    }
    let route = RouteRequest::Embeddings(&request);
    let (targets, fallback_on) = match admit(&ctx, &runtime, &key, route, &mut record).await {
        Ok(t) => match limit(&state, &runtime, &key, &mut record, &body).await {
            Ok(()) => t,
            Err(e) => return ctx.fail(record, &e),
        },
        Err(e) => return ctx.fail(record, &e),
    };
    let encoding = request.encoding.unwrap_or_default();

    for (i, t) in targets.iter().enumerate() {
        let span = embedding_span(t, &request);
        begin_attempt(&mut record, t, RouteRequest::Embeddings(&request));
        let last = i + 1 == targets.len();
        let result = t
            .adapter
            .embed(&t.deployment, request.clone())
            .instrument(span.clone())
            .await
            .and_then(|resp| check_dimensions(&request, &resp).map(|()| resp));
        let e: CanonicalError = match result {
            Ok(resp) => {
                span_success(&span, &t.deployment.upstream_model, &resp.usage, None);
                let issued = ctx.answered(&mut record, t, &span);
                record.usage = Some(resp.usage.clone());
                record.status = Status::Success;
                record.http_status = Some(200);
                record.duration_ms = ctx.started.elapsed().as_millis() as u64;
                let rendered = ingress::render_response(&resp, encoding);
                if let Some(c) = record.capture.as_mut() {
                    let summary = ingress::render_without_vectors(&resp);
                    c.push_response_without_vectors(
                        &serde_json::to_vec(&summary).unwrap_or_default(),
                        rendered.len(),
                    );
                }
                state.metering.record(&mut record);
                let mut out = Response::new(Body::from(rendered));
                let h = out.headers_mut();
                h.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                if let Ok(v) = HeaderValue::from_str(&request_id) {
                    h.insert(REQUEST_ID_HEADER, v);
                }
                out.headers_mut().extend(issued);
                return out;
            }
            Err(e) => e,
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
