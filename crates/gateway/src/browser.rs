//! What the node does for browsers and for every client at the edge of the Inference API:
//! CORS for the console chat only (ADR-0036), and the explicit request size limit with its
//! `413` in the dialect of the called endpoint (docs/spec/inference-api.md).

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use serde_json::json;

use crate::{AppState, REQUEST_ID_HEADER};

/// Largest request body, on every endpoint and for every credential: 32 MiB, as the
/// Anthropic Messages API.
pub const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

const ALLOW_METHODS: &str = "GET, POST";
const ALLOW_HEADERS: &str =
    "authorization, content-type, anthropic-version, anthropic-beta, x-gateway-constraints";
const EXPOSE_HEADERS: &str = "x-gateway-request-id, request-id, retry-after, \
     x-gateway-receipt, x-gateway-receipt-jws, x-gateway-receipt-salt";
const MAX_AGE_SECONDS: &str = "600";

/// CORS of the two endpoints the console chat calls (`GET /v1/models`, `POST
/// /v1/messages`): only for the console origin carried by the snapshot, never with browser
/// credentials. Other origins, and every origin without `installation.chat`, get no CORS
/// headers: the node behaves as if CORS did not exist.
pub async fn cors(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let allowed = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|o| o.to_str().ok())
        .filter(|o| {
            state
                .current()
                .is_some_and(|rt| rt.snapshot.chat().is_some_and(|c| c.console_origin == *o))
        })
        .and_then(|o| HeaderValue::from_str(o).ok());
    let preflight = req.method() == Method::OPTIONS
        && req
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut resp = match (&allowed, preflight) {
        (Some(_), true) => {
            let mut r = Response::new(Body::empty());
            *r.status_mut() = StatusCode::NO_CONTENT;
            let h = r.headers_mut();
            h.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static(ALLOW_METHODS),
            );
            h.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(ALLOW_HEADERS),
            );
            h.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static(MAX_AGE_SECONDS),
            );
            r
        }
        _ => next.run(req).await,
    };
    let h = resp.headers_mut();
    h.append(header::VARY, HeaderValue::from_static("origin"));
    if let Some(origin) = allowed {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        if !preflight {
            h.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static(EXPOSE_HEADERS),
            );
        }
    }
    resp
}

/// `request-id` on every answer of the Messages dialect, equal to `x-gateway-request-id`:
/// the Anthropic SDKs read it as the request id. Provider headers never reach the client,
/// so it is never Anthropic's own (docs/spec/inference-api.md#header-di-risposta).
pub async fn anthropic_request_id(req: Request, next: Next) -> Response {
    let anthropic = req.uri().path().starts_with("/v1/messages");
    let mut resp = next.run(req).await;
    if anthropic && let Some(id) = resp.headers().get(REQUEST_ID_HEADER).cloned() {
        resp.headers_mut().insert("request-id", id);
    }
    resp
}

/// Turns the `413` of a body over [`MAX_BODY_BYTES`] into the error of the called dialect
/// (`request_too_large`). A `413` that already has a JSON body, such as one forwarded from
/// Anthropic, is left as it is.
pub async fn too_large(req: Request, next: Next) -> Response {
    let anthropic = req.uri().path().starts_with("/v1/messages");
    let mcp = req.uri().path().starts_with("/mcp/");
    let resp = next.run(req).await;
    let json_body = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if resp.status() != StatusCode::PAYLOAD_TOO_LARGE || json_body {
        return resp;
    }
    let request_id = format!("req_{}", uuid::Uuid::now_v7().simple());
    if mcp {
        return crate::mcp::too_large(&request_id);
    }
    let message = "Il corpo della richiesta supera il limite di 32 MiB";
    let body = if anthropic {
        json!({"type": "error", "error": {"type": "request_too_large", "message": message, "code": "request_too_large"}, "request_id": request_id})
    } else {
        json!({"error": {"message": message, "type": "invalid_request_error", "param": null, "code": "request_too_large"}})
    };
    let (mut parts, _) = resp.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        parts.headers.insert(REQUEST_ID_HEADER, v);
    }
    Response::from_parts(parts, Body::from(body.to_string()))
}
