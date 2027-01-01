//! `POST /mcp/{name}`: the MCP gateway (ADR-0064, docs/spec/mcp.md). Handshakes and lists
//! come from the approved catalog in the snapshot, the calls go to the server. The rules of
//! the protocol are in `lgw-mcp`, the calls in `lgw-mcp-client`.

use std::borrow::Cow;
use std::convert::Infallible;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use lgw_canonical::CanonicalError;
use lgw_config::ApiKey;
use lgw_guardrails::{Guardrails, label, stops};
use lgw_mcp::{
    Answer, Call, Delivery, Element, Kind, Operation, Server, Stop, answer, json_size,
    params_to_check,
};
use lgw_policy::Principal;
use lgw_spi::{Finding, FindingAction, FindingSide, Findings};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::chat::sse_response;
use crate::guardrails::check_mcp;
use crate::mcp_record::{McpRecord, Outcome, Recorder};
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
    let rules = runtime
        .snapshot
        .guardrails(&key.organization_id, &key.project_id, Some(&key.id));
    let now = unix_now_i64();
    let mut denial = None;
    let mut allow = |element: Element<'_>, name: &str| {
        let kind = element.kind();
        let policies = runtime.mcp_forbidden_by(who, server, kind, name, now);
        let why = if !policies.is_empty() {
            Denial::Policy(policies)
        } else if kind == Kind::Tool {
            let found = rules.check_mcp_tool(&flat_name(server, name));
            if stops(&found, server.on_premises).is_none() {
                return true;
            }
            Denial::Guardrail(found)
        } else {
            return true;
        };
        denial.get_or_insert(why);
        false
    };
    let header = |name: &str| {
        let value = headers.get(name)?.to_str().ok()?;
        Some(value.to_string())
    };
    let answered = answer(server, &mut allow, &header, VERSION, &body);
    let recorder = |era, operation| {
        let (metering, id) = (state.metering.clone(), request_id.clone());
        Recorder::new(metering, id, &runtime, key, server, (era, operation))
    };
    match answered {
        Answer::Empty(status) => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::ACCEPTED);
            with_id(status.into_response(), &request_id)
        }
        Answer::Json { status, body } => {
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            message_response(&request_id, status, &body)
        }
        Answer::Unknown {
            body,
            era,
            operation,
            hidden,
            request_bytes,
        } => {
            let mut recorder = recorder(era, operation);
            let record = &mut recorder.record;
            record.request_bytes = request_bytes;
            record.outcome = match denial.filter(|_| hidden.is_some()) {
                Some(Denial::Policy(ids)) => Outcome::Policy(ids),
                Some(Denial::Guardrail(matches)) => {
                    record.guardrails.matches = matches;
                    Outcome::Stopped(Stop::GuardrailBlocked)
                }
                None => Outcome::UnknownItem,
            };
            record.item = hidden;
            message_response(&request_id, StatusCode::OK, &body)
        }
        Answer::Call(call) => {
            let mut recorder = recorder(call.era, call.operation);
            recorder.record.item = Some(call.item.clone());
            recorder.record.request_bytes = call.request_bytes();
            let running = Running {
                key: key.clone(),
                server: server.clone(),
                call: *call,
                rules,
                runtime: runtime.clone(),
                state: state.clone(),
                recorder,
            };
            running.respond(&request_id).await
        }
    }
}

/// Why an approved element is not there for a key.
enum Denial {
    Policy(Vec<String>),
    Guardrail(Vec<Finding>),
}

/// The name of a tool as the coding CLIs give it to the model and the rules know it.
fn flat_name(server: &Server, tool: &str) -> String {
    format!("mcp__{}__{tool}", server.name)
}

/// A call on its way to the server.
struct Running {
    key: ApiKey,
    server: Server,
    call: Call,
    rules: Guardrails,
    runtime: Arc<Runtime>,
    state: Arc<AppState>,
    recorder: Recorder,
}

/// Why the gateway stopped a call, and what the client reads of it.
struct Halt(Stop, Cow<'static, str>);

impl From<Stop> for Halt {
    fn from(stop: Stop) -> Self {
        Self(stop, reason(stop).into())
    }
}

type Work = Pin<Box<dyn Future<Output = Value> + Send>>;
/// Where the notifications of progress wait. Who does not read loses the next ones: they are
/// only news.
type Progress = mpsc::Sender<Value>;

impl Running {
    /// A JSON answer or, for a client that wants the progress, a stream. The client that
    /// leaves drops the future or the body, and with it the call.
    async fn respond(self, request_id: &str) -> Response {
        let (tx, rx) = mpsc::channel(MAX_WAITING);
        if self.call.progress_token.is_none() {
            let message = self.run(tx).await;
            return message_response(request_id, StatusCode::OK, &message);
        }
        let work: Work = Box::pin(self.run(tx));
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
        sse_response(request_id, Body::from_stream(events))
    }

    /// Makes the call: the message for the client.
    async fn run(mut self, client: Progress) -> Value {
        let result = self.make(&client).await;
        let outcome = result.as_ref().map_err(|halt| halt.0);
        self.recorder.record.outcome = Outcome::of(outcome);
        match result {
            Ok(delivery) => self.call.delivered(delivery),
            Err(Halt(stop, text)) => self.call.stopped(stop, &text),
        }
    }

    /// The steps of docs/spec/mcp.md, «Chiamate», after the element: rules on the request,
    /// limit, server, rules on what it gives.
    async fn make(&mut self, client: &Progress) -> Result<Delivery, Halt> {
        let (server, call, rules) = (&self.server, &self.call, &self.rules);
        let record = &mut self.recorder.record;
        if call.operation == Operation::CallTool {
            // Those that stop it are not here: the tool would be unknown.
            let matches = rules.check_mcp_tool(&flat_name(server, &call.item));
            let unread = Vec::new();
            record.found(Findings { matches, unread });
        }
        if rules.reads_text(FindingSide::Request) {
            let params = params_to_check(server, call);
            let size = json_size(&params);
            let read = |rules: &Guardrails, params: &Map<String, Value>| Findings {
                matches: rules.check_mcp_request(params),
                unread: Vec::new(),
            };
            let checked = check_mcp(rules, FindingSide::Request, size, params, read).await;
            let (_, findings) = checked.map_err(not_checked)?;
            let blocked = stops(&findings.matches, server.on_premises).map(|f| {
                let rule = label(f);
                match f.action {
                    FindingAction::Local => {
                        format!("The guardrail {rule} keeps this content on premises, and the MCP server is not.")
                    }
                    _ => format!("The guardrail {rule} stopped the call."),
                }
            });
            record.found(findings);
            if let Some(text) = blocked {
                return Err(Halt(Stop::GuardrailBlocked, text.into()));
            }
        }

        let (limiter, snapshot) = (&self.state.limiter, &self.runtime.snapshot);
        let admitted = limiter.admit_mcp_call(snapshot, &self.key, unix_now_i64());
        admitted.await.map_err(|e| {
            let wait = e.retry_after.unwrap_or(1);
            let text = format!("Too many calls: try again in {wait} seconds.");
            Halt(Stop::RateLimited, text.into())
        })?;

        let upstream = self.runtime.mcp_upstream(server).await.map_err(|failure| {
            tracing::warn!(request_id = %record.request_id, ?failure, "MCP server not callable");
            Halt::from(Stop::ServerUnavailable)
        })?;
        let (tx, mut rx) = mpsc::channel(MAX_WAITING);
        let mut progress = |notification| {
            let _ = tx.try_send(notification);
        };
        let caller = &self.state.mcp;
        let mut work = pin!(caller.call(server, &self.key.id, &upstream, call, &mut progress));
        let called = loop {
            tokio::select! {
                biased;
                // Leaving here drops the call, which cancels it.
                Some(notification) = rx.recv() => forward(rules, record, notification, client).await?,
                called = &mut work => break called,
            }
        };
        record.server_protocol = called.protocol;
        if let Some(failure) = &called.failure {
            tracing::warn!(request_id = %record.request_id, ?failure, "MCP call failed");
        }
        while let Ok(notification) = rx.try_recv() {
            forward(rules, record, notification, client).await?;
        }
        let delivery = called.outcome?;
        let size = match &delivery {
            Delivery::Complete { result, .. } | Delivery::InputRequired(result) => {
                let size = json_size(result);
                record.response_bytes = Some(size);
                size
            }
            Delivery::Error { message, .. } => message.len(),
        };
        let read = |rules: &Guardrails, delivery: &Delivery| match delivery {
            Delivery::Complete { result, .. } | Delivery::InputRequired(result) => {
                rules.check_mcp_result(result)
            }
            Delivery::Error { code, message } => {
                let mut error = Map::new();
                error.insert("code".into(), (*code).into());
                error.insert("message".into(), message.as_str().into());
                rules.check_mcp_result(&error)
            }
        };
        let checked = check_mcp(rules, FindingSide::Response, size, delivery, read).await;
        let (delivery, findings) = checked.map_err(not_checked)?;
        hold(record, findings)?;
        Ok(delivery)
    }
}

/// Gives a notification of progress to the client, if the rules let it.
async fn forward(
    rules: &Guardrails,
    record: &mut McpRecord,
    notification: Value,
    client: &Progress,
) -> Result<(), Halt> {
    let size = notification["params"]["message"]
        .as_str()
        .map_or(0, str::len);
    let read = |rules: &Guardrails, notification: &Value| {
        let mut params = notification["params"].as_object().cloned();
        if let Some(params) = &mut params {
            // The client wrote it.
            params.shift_remove("progressToken");
        }
        rules.check_mcp_result(&params.unwrap_or_default())
    };
    let checked = check_mcp(rules, FindingSide::Response, size, notification, read).await;
    let (notification, findings) = checked.map_err(not_checked)?;
    hold(record, findings)?;
    let _ = client.try_send(notification);
    Ok(())
}

/// Records what was found in something of the server, and stops it if a rule blocks it.
fn hold(record: &mut McpRecord, findings: Findings) -> Result<(), Halt> {
    // No rule on responses wants a destination on premises.
    let blocked = stops(&findings.matches, true).map(|f| {
        let rule = label(f);
        format!("The guardrail {rule} stopped the answer of the MCP server. The action may have been carried out.")
    });
    record.found(findings);
    match blocked {
        Some(text) => Err(Halt(Stop::GuardrailBlocked, text.into())),
        None => Ok(()),
    }
}

fn not_checked(error: CanonicalError) -> Halt {
    tracing::error!(error = %error.message, "MCP call stopped");
    Halt::from(Stop::GuardrailBlocked)
}

/// What the client reads of a stop, when there is nothing more to say. The details are for
/// who runs the node.
fn reason(stop: Stop) -> &'static str {
    match stop {
        Stop::GuardrailBlocked => "The content rules could not be checked.",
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
