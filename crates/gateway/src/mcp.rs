//! `POST /mcp/{name}`: the MCP gateway (ADR-0064, docs/spec/mcp.md). Handshakes and lists
//! come from the approved catalog in the snapshot, the calls go to the server. The rules of
//! the protocol are in `lgw-mcp`, the calls in `lgw-mcp-client`.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use lgw_mcp::{Answer, Call, Delivery, Element, Server, Stop, answer};
use lgw_mcp_client::Called;
use lgw_policy::Principal;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::chat::sse_response;
use crate::pipeline::wire_name;
use crate::runtime::Runtime;
use crate::{AppState, REQUEST_ID_HEADER, authenticate, unix_now_i64};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const INVALID_REQUEST: i32 = -32600;
const INTERNAL_ERROR: i32 = -32603;

/// Notifications of progress that wait for a client to read them.
const MAX_WAITING: usize = 64;

/// How often the sessions without calls are looked for.
const SWEEP: Duration = Duration::from_secs(60);

/// Closes the sessions of the older servers when nobody uses them.
pub async fn run_sessions(state: Arc<AppState>) {
    let mut every = tokio::time::interval(SWEEP);
    loop {
        every.tick().await;
        state.mcp.close_idle();
    }
}

/// A refusal that has no request to answer: its JSON-RPC error has no id.
pub fn refusal(request_id: &str, status: StatusCode, code: i32, message: &str) -> Response {
    let error = json!({"code": code, "message": message});
    let body = json!({"jsonrpc": "2.0", "id": null, "error": error});
    message_response(request_id, status, &body)
}

/// The refusal of a body over the limit of the node.
pub fn too_large(request_id: &str) -> Response {
    let message = "The body is over the limit of 32 MiB";
    let status = StatusCode::PAYLOAD_TOO_LARGE;
    refusal(request_id, status, INVALID_REQUEST, message)
}

fn message_response(request_id: &str, status: StatusCode, body: &Value) -> Response {
    with_id((status, axum::Json(body)).into_response(), request_id)
}

fn with_id(mut response: Response, request_id: &str) -> Response {
    if let Ok(id) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert(REQUEST_ID_HEADER, id);
    }
    response
}

pub async fn mcp(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let request_id = format!("req_{}", uuid::Uuid::now_v7().simple());
    // No browser calls this address, not even the console: a page must not reach it.
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let runtime = match state.serving() {
        Ok(runtime) => runtime,
        Err(e) => {
            let status = StatusCode::SERVICE_UNAVAILABLE;
            return refusal(&request_id, status, INTERNAL_ERROR, &e.message);
        }
    };
    let Ok(key) = authenticate(&runtime, &headers) else {
        // Without `WWW-Authenticate`: a CLI must not offer an OAuth login.
        let message = "Missing or invalid gateway key";
        let status = StatusCode::UNAUTHORIZED;
        return refusal(&request_id, status, INVALID_REQUEST, message);
    };
    let server = runtime
        .snapshot
        .mcp_server(&key.organization_id, &name)
        .filter(|s| s.serves(&key.project_id));
    let Some(server) = server else {
        let message = "Unknown MCP server";
        return refusal(&request_id, StatusCode::NOT_FOUND, INVALID_REQUEST, message);
    };

    let who = Principal {
        organization_id: &key.organization_id,
        project_id: &key.project_id,
        api_key_id: &key.id,
    };
    let now = unix_now_i64();
    let mut allow = |element: Element<'_>, name: &str| {
        let denied = runtime.mcp_forbidden_by(who, server, element.kind(), name, now);
        denied.is_empty()
    };
    let header = |name: &str| {
        let value = headers.get(name)?.to_str().ok()?;
        Some(value.to_string())
    };
    let answered = answer(server, &mut allow, &header, VERSION, &body);
    let call = match answered {
        Answer::Empty(status) => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::ACCEPTED);
            return with_id(status.into_response(), &request_id);
        }
        Answer::Json { status, body } => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            return message_response(&request_id, status, &body);
        }
        Answer::Unknown {
            body, operation, ..
        } => {
            let operation = wire_name(operation);
            // The name may be any text: it is not written.
            tracing::info!(%request_id, server = %server.name, operation, "MCP element unknown or not allowed");
            return message_response(&request_id, StatusCode::OK, &body);
        }
        Answer::Call(call) => *call,
    };
    let running = Running {
        request_id,
        key_id: key.id.clone(),
        server: server.clone(),
        call,
        runtime: runtime.clone(),
        state: state.clone(),
        started: Instant::now(),
    };
    running.respond().await
}

/// A call on its way to the server.
struct Running {
    request_id: String,
    key_id: String,
    server: Server,
    call: Call,
    runtime: Arc<Runtime>,
    state: Arc<AppState>,
    started: Instant,
}

type Work = Pin<Box<dyn Future<Output = Value> + Send>>;

impl Running {
    /// A JSON answer or, for a client that wants the progress, a stream. The client that
    /// leaves drops the future or the body, and with it the call.
    async fn respond(self) -> Response {
        let request_id = self.request_id.clone();
        if self.call.progress_token.is_none() {
            let message = self.run(&mut |_| ()).await;
            return message_response(&request_id, StatusCode::OK, &message);
        }
        let (tx, rx) = mpsc::channel(MAX_WAITING);
        let work: Work = Box::pin(async move {
            self.run(&mut |notification| {
                // A client that does not read loses the next ones: they are only news.
                let _ = tx.try_send(notification);
            })
            .await
        });
        let events = futures::stream::unfold(Some((work, rx)), |state| async move {
            let (mut work, mut rx) = state?;
            tokio::select! {
                biased;
                Some(notification) = rx.recv() => Some((event(&notification), Some((work, rx)))),
                message = &mut work => {
                    // The last notifications may come together with the answer.
                    let mut last = Vec::new();
                    while let Ok(notification) = rx.try_recv() {
                        last.extend_from_slice(&event(&notification));
                    }
                    last.extend_from_slice(&event(&message));
                    Some((Bytes::from(last), None))
                }
            }
        });
        let events = futures::StreamExt::map(events, Ok::<_, Infallible>);
        sse_response(&request_id, Body::from_stream(events))
    }

    /// Makes the call: the message for the client.
    async fn run(self, progress: &mut (dyn FnMut(Value) + Send)) -> Value {
        let called = match self.runtime.mcp_upstream(&self.server) {
            Ok(upstream) => {
                self.state
                    .mcp
                    .call(&self.server, &self.key_id, &upstream, &self.call, progress)
                    .await
            }
            Err(failure) => Called {
                protocol: None,
                outcome: Err(Stop::ServerUnavailable),
                failure: Some(failure),
            },
        };
        self.log(&called);
        match called.outcome {
            Ok(delivery) => self.call.delivered(delivery),
            Err(stop) => self.call.stopped(stop, reason(stop)),
        }
    }

    /// One line per call: never the arguments, the results or the address read.
    fn log(&self, called: &Called) {
        let outcome = match &called.outcome {
            Ok(Delivery::Complete { tool_error, .. }) => match tool_error {
                true => "tool_error".into(),
                false => "success".into(),
            },
            Ok(Delivery::InputRequired(_)) => "input_required".into(),
            Ok(Delivery::Error { .. }) => "server_error".into(),
            Err(stop) => wire_name(*stop),
        };
        tracing::info!(
            request_id = %self.request_id,
            server = %self.server.name,
            operation = %wire_name(self.call.operation),
            item = %self.call.item,
            outcome,
            failure = called.failure.as_ref().map(tracing::field::debug),
            duration_ms = self.started.elapsed().as_millis() as u64,
            "MCP call"
        );
    }
}

/// What the client reads of a stop. The details are for who runs the node.
fn reason(stop: Stop) -> &'static str {
    match stop {
        Stop::GuardrailBlocked => "A content rule stopped the call.",
        Stop::RateLimited => "Too many calls.",
        Stop::ServerUnavailable => "The MCP server does not answer.",
        Stop::ServerUnauthorized => {
            "The MCP server does not accept the credential registered in the gateway."
        }
        Stop::ServerInvalidResponse => "The answer of the MCP server does not follow the protocol.",
        Stop::ResponseTooLarge => "The answer of the MCP server is over the limit of 5 MiB.",
        Stop::InputNotAllowed => {
            "The MCP server asks for something this gateway does not let it ask."
        }
        Stop::Timeout => {
            "The MCP server did not finish in time. The action may have been carried out."
        }
    }
}

fn event(message: &Value) -> Bytes {
    Bytes::from(format!("event: message\ndata: {message}\n\n"))
}
