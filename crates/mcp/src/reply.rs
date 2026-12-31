//! What the client receives of a call that went to the server, or that the gateway stopped.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::answer::{Call, Era, Operation};
use crate::catalog::{Protocol, Server};
use crate::outbound::elicitation;

/// Errors with which the protocol speaks of the client of the server, which is the gateway:
/// a wrong header, a missing capability. The client of the gateway cannot do anything.
const ABOUT_THE_GATEWAY: std::ops::RangeInclusive<i64> = -32099..=-32020;

/// Why the gateway stopped a call: `data.code` of the answer and `outcome.code` of the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    GuardrailBlocked,
    RateLimited,
    ServerUnavailable,
    ServerUnauthorized,
    ServerInvalidResponse,
    ResponseTooLarge,
    InputNotAllowed,
    Timeout,
}

impl Stop {
    /// The code of the JSON-RPC error, outside the range the protocol keeps for itself.
    pub fn code(self) -> i32 {
        match self {
            Self::GuardrailBlocked => 40001,
            Self::RateLimited => 42901,
            Self::ServerUnavailable => 50201,
            Self::ServerUnauthorized => 50202,
            Self::ServerInvalidResponse => 50203,
            Self::ResponseTooLarge => 50204,
            Self::InputNotAllowed => 50205,
            Self::Timeout => 50401,
        }
    }
}

/// An answer of the server the client can have.
#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    /// The result, and whether the tool says it failed.
    Complete {
        result: Map<String, Value>,
        tool_error: bool,
    },
    /// Questions to the person, or a request to try again with a state.
    InputRequired(Map<String, Value>),
    /// An error in the words of the server.
    Error { code: i64, message: String },
}

impl Call {
    fn message(&self, member: &str, value: Value) -> Value {
        let mut message = Map::new();
        message.insert("jsonrpc".into(), "2.0".into());
        message.insert("id".into(), self.id.clone());
        message.insert(member.into(), value);
        message.into()
    }

    /// The message for the client with an answer of the server.
    pub fn delivered(&self, delivery: Delivery) -> Value {
        match delivery {
            Delivery::Complete { result, .. } | Delivery::InputRequired(result) => {
                self.message("result", result.into())
            }
            Delivery::Error { code, message } => {
                self.message("error", json!({"code": code, "message": message}))
            }
        }
    }

    /// The message for the client of a call the gateway stopped. The model reads the result
    /// of a tool, so there the reason is a result.
    pub fn stopped(&self, stop: Stop, text: &str) -> Value {
        let text = format!("[gateway] {text}");
        if self.operation != Operation::CallTool {
            let error = json!({"code": stop.code(), "message": text, "data": {"code": stop}});
            return self.message("error", error);
        }
        let mut result = json!({"content": [{"type": "text", "text": text}], "isError": true});
        if self.era == Era::Modern {
            result["resultType"] = "complete".into();
        }
        self.message("result", result)
    }

    /// A notification of progress for the client, from the `params` the server sent. `None`
    /// when the client did not ask for them or the server did not follow the protocol.
    pub fn progress(&self, params: &Map<String, Value>) -> Option<Value> {
        let mut kept = Map::new();
        kept.insert("progressToken".into(), self.progress_token.clone()?);
        let number = |name: &str| params.get(name).filter(|v| v.is_number()).cloned();
        kept.insert("progress".into(), number("progress")?);
        if let Some(total) = number("total") {
            kept.insert("total".into(), total);
        }
        if let Some(message) = params.get("message").filter(|v| v.is_string()) {
            kept.insert("message".into(), message.clone());
        }
        Some(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": kept}))
    }
}

/// Reads the answer of a server that speaks `protocol`: a result, or the code and the message
/// of an error.
pub fn deliver(
    server: &Server,
    protocol: Protocol,
    call: &Call,
    reply: Result<Map<String, Value>, (i64, String)>,
) -> Result<Delivery, Stop> {
    let mut result = match reply {
        Ok(result) => result,
        Err((code, _)) if ABOUT_THE_GATEWAY.contains(&code) => {
            return Err(Stop::ServerInvalidResponse);
        }
        Err((code, message)) => return Ok(Delivery::Error { code, message }),
    };
    result.shift_remove("_meta");
    let kind = result.shift_remove("resultType");
    let kind = match &kind {
        // An older server does not know the member: it would be a field of its own.
        _ if protocol.is_legacy() => "complete",
        None => "complete",
        Some(kind) => kind.as_str().unwrap_or_default(),
    };
    let ttl = result.shift_remove("ttlMs");
    let scope = result.shift_remove("cacheScope");
    let modern = call.era == Era::Modern;
    if kind == "input_required" {
        check_questions(server, call, &result)?;
        result.insert("resultType".into(), kind.into());
        return Ok(Delivery::InputRequired(result));
    }
    if kind != "complete" {
        return Err(Stop::ServerInvalidResponse);
    }
    let content = match call.operation {
        Operation::CallTool => "content",
        Operation::ReadResource => "contents",
        Operation::GetPrompt => "messages",
    };
    if call.operation == Operation::CallTool && !result.contains_key(content) {
        // The clients read a missing list as an empty one too.
        result.insert(content.into(), json!([]));
    }
    if !result.get(content).is_some_and(Value::is_array) {
        return Err(Stop::ServerInvalidResponse);
    }
    if modern {
        result.insert("resultType".into(), kind.into());
        let cached = ttl.is_some() || scope.is_some();
        if cached || call.operation == Operation::ReadResource {
            let ttl = ttl.as_ref().and_then(Value::as_u64).unwrap_or(0);
            result.insert("ttlMs".into(), ttl.into());
            // The approved catalog and the policies depend on the key.
            result.insert("cacheScope".into(), "private".into());
        }
    }
    let tool_error = call.operation == Operation::CallTool
        && result.get("isError").and_then(Value::as_bool) == Some(true);
    Ok(Delivery::Complete { result, tool_error })
}

/// Only questions to the person, only where the administrator lets them pass and only to a
/// client that can ask them.
fn check_questions(server: &Server, call: &Call, result: &Map<String, Value>) -> Result<(), Stop> {
    let questions = match result.get("inputRequests") {
        None => None,
        Some(Value::Object(questions)) => Some(questions),
        Some(_) => return Err(Stop::ServerInvalidResponse),
    };
    match result.get("requestState") {
        None if questions.is_none() => return Err(Stop::ServerInvalidResponse),
        None | Some(Value::String(_)) => {}
        Some(_) => return Err(Stop::ServerInvalidResponse),
    }
    let mut questions = questions.into_iter().flat_map(Map::values);
    let to_the_person = questions.all(|q| q["method"] == "elicitation/create");
    if to_the_person && elicitation(server, call).is_some() {
        Ok(())
    } else {
        Err(Stop::InputNotAllowed)
    }
}
