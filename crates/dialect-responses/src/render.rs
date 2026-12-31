//! Client side, on the way back: a canonical response or stream rendered for a Responses
//! client, when the deployment does not speak Responses (translated mode,
//! docs/spec/canonical-mappings.md#responses-servito-da-unaltra-famiglia).
//!
//! Each shown canonical block is one output item: text and refusals are `message` items,
//! tool calls are `function_call` or `custom_tool_call` items. Reasoning is not shown.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use lgw_canonical::{
    BlockKind, CanonicalError, CanonicalRequest, CanonicalResponse, ContentBlock, GatewayCode,
    InputKind, StopReason, StreamEvent, ToolDefinitionKind, ToolNames, Usage,
};
use serde_json::{Value, json};

fn bare(request_id: &str) -> &str {
    request_id.trim_start_matches("req_")
}

/// The response id shown to the client: `resp_` and the gateway's request id.
pub fn response_id(request_id: &str) -> String {
    format!("resp_{}", bare(request_id))
}

fn item_id(prefix: &str, request_id: &str, position: usize) -> String {
    format!("{prefix}_{}_{position}", bare(request_id))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Canonical usage in the Responses shape: `input_tokens` counts cached tokens too.
pub fn usage_to_responses(u: &Usage) -> Value {
    let cached = u.cache_read_tokens.unwrap_or(0);
    let input = u.input_tokens + cached + u.cache_write_tokens.unwrap_or(0);
    json!({
        "input_tokens": input,
        "input_tokens_details": {"cached_tokens": cached},
        "output_tokens": u.output_tokens,
        "output_tokens_details": {"reasoning_tokens": u.reasoning_tokens.unwrap_or(0)},
        "total_tokens": input + u.output_tokens,
    })
}

/// The gateway's code for an error of a stream: its own, or the name of the category
/// (`provider_error`, `timeout`...).
pub fn error_code(error: &CanonicalError) -> String {
    if let Some(code) = error.code {
        return code.as_str().to_string();
    }
    serde_json::to_value(error.category)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "internal".into())
}

/// The `error` of a `response.failed`. A stream stopped by a content rule must not be asked
/// again, and the `200` has already gone: the code is the only thing that can say so. Codex
/// asks again after any code it does not know, ours included, while `invalid_prompt`, one of
/// OpenAI's own, is final. The message still names the rule.
pub(crate) fn failed_error(error: &CanonicalError) -> Value {
    let code = match error.code {
        Some(GatewayCode::GuardrailBlocked) => "invalid_prompt".to_string(),
        _ => error_code(error),
    };
    json!({"code": code, "message": error.message})
}

/// Names of the free-text tools the client declared: their calls are `custom_tool_call`.
fn freeform_names(req: &CanonicalRequest) -> HashSet<String> {
    req.tools
        .iter()
        .flatten()
        .filter(|t| t.kind == ToolDefinitionKind::Freeform)
        .map(|t| ToolNames::flat(&t.name, t.namespace.as_deref()).into_owned())
        .collect()
}

/// What an output item is.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Text,
    Refusal,
    /// `function_call` (JSON arguments) or `custom_tool_call` (free text).
    Call {
        call_id: String,
        name: String,
        namespace: Option<String>,
        custom: bool,
    },
}

impl Kind {
    fn prefix(&self) -> &'static str {
        match self {
            Kind::Text | Kind::Refusal => "msg",
            Kind::Call { custom: false, .. } => "fc",
            Kind::Call { custom: true, .. } => "ctc",
        }
    }

    /// The output item, `in_progress` while streaming and `completed` with its content.
    fn item(&self, id: &str, content: Option<&str>) -> Value {
        let status = if content.is_some() {
            "completed"
        } else {
            "in_progress"
        };
        match self {
            Kind::Text | Kind::Refusal => json!({
                "type": "message", "id": id, "role": "assistant", "status": status,
                "content": content.map(|c| vec![self.part(c)]).unwrap_or_default(),
            }),
            Kind::Call {
                call_id,
                name,
                namespace,
                custom,
            } => {
                let (kind, input) = if *custom {
                    ("custom_tool_call", "input")
                } else {
                    ("function_call", "arguments")
                };
                let mut item = json!({
                    "type": kind, "id": id, "call_id": call_id, "name": name,
                    input: content.unwrap_or(""), "status": status,
                });
                // Without it the client looks for the tool outside its group.
                if let Some(ns) = namespace {
                    item["namespace"] = json!(ns);
                }
                item
            }
        }
    }

    /// The content part of a message item.
    fn part(&self, text: &str) -> Value {
        match self {
            Kind::Refusal => json!({"type": "refusal", "refusal": text}),
            _ => json!({"type": "output_text", "text": text, "annotations": []}),
        }
    }
}

/// The item kind and content of a complete block, or `None` for what is not shown
/// (reasoning, hosted tools of another provider).
fn shown(b: &ContentBlock) -> Option<(Kind, String)> {
    match b {
        ContentBlock::Text { text, .. } => Some((Kind::Text, text.clone())),
        ContentBlock::Refusal { text, .. } => Some((Kind::Refusal, text.clone())),
        ContentBlock::ToolUse {
            call_id,
            name,
            namespace,
            input,
            ..
        } => Some((
            Kind::Call {
                call_id: call_id.clone(),
                name: name.clone(),
                namespace: namespace.clone(),
                custom: input.kind == InputKind::Text,
            },
            input.raw.clone(),
        )),
        _ => None,
    }
}

/// `status`, `incomplete_details` and `error` of a finished response.
fn ending(stop: StopReason) -> (&'static str, Value, Value) {
    match stop {
        StopReason::MaxTokens => (
            "incomplete",
            json!({"reason": "max_output_tokens"}),
            Value::Null,
        ),
        StopReason::ContentFilter => (
            "incomplete",
            json!({"reason": "content_filter"}),
            Value::Null,
        ),
        StopReason::ContextExceeded => (
            "failed",
            Value::Null,
            json!({"code": "context_length_exceeded",
                "message": "the input exceeds the context window of the model"}),
        ),
        _ => ("completed", Value::Null, Value::Null),
    }
}

/// Renders a complete response for a Responses client. `model` is the logical model.
pub fn render_response(resp: &CanonicalResponse, request_id: &str, model: &str) -> Value {
    let choice = resp.choices.first();
    let output: Vec<Value> = choice
        .map(|c| c.output.content.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(shown)
        .enumerate()
        .map(|(i, (kind, content))| {
            kind.item(&item_id(kind.prefix(), request_id, i), Some(&content))
        })
        .collect();
    let (status, incomplete, error) = ending(choice.map_or(StopReason::EndTurn, |c| c.stop_reason));
    json!({
        "id": response_id(request_id),
        "object": "response",
        "created_at": now(),
        "status": status,
        "model": model,
        "output": output,
        "incomplete_details": incomplete,
        "error": error,
        "usage": usage_to_responses(&resp.usage),
    })
}

/// One SSE event towards the client: its `event:` name and its data.
#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    pub event: &'static str,
    pub data: Value,
}

/// An output item being streamed.
#[derive(Debug)]
struct Open {
    output_index: usize,
    id: String,
    kind: Kind,
    /// Text so far, or the raw tool input from its deltas (used if the block never closes).
    content: String,
}

/// Turns canonical stream events into the Responses SSE stream. Only the first choice is
/// shown: Responses has no `n`.
#[derive(Debug)]
pub struct StreamRenderer {
    request_id: String,
    id: String,
    model: String,
    created_at: u64,
    freeform: HashSet<String>,
    sequence: u64,
    started: bool,
    /// Canonical block index -> the item being streamed.
    open: HashMap<u32, Open>,
    /// Completed items by output index.
    output: Vec<Value>,
    stop: Option<StopReason>,
    usage: Option<Usage>,
    ended: bool,
}

impl StreamRenderer {
    /// `request_id` is the gateway's request id; `request` gives the logical model and the
    /// free-text tools.
    pub fn new(request_id: &str, request: &CanonicalRequest) -> Self {
        Self {
            request_id: request_id.to_string(),
            id: response_id(request_id),
            model: request.model.clone(),
            created_at: now(),
            freeform: freeform_names(request),
            sequence: 0,
            started: false,
            open: HashMap::new(),
            output: Vec::new(),
            stop: None,
            usage: None,
            ended: false,
        }
    }

    fn push(&mut self, out: &mut Vec<SseEvent>, event: &'static str, mut data: Value) {
        data["type"] = json!(event);
        data["sequence_number"] = json!(self.sequence);
        self.sequence += 1;
        out.push(SseEvent { event, data });
    }

    /// The response object so far: items still streaming (null slots) are left out.
    fn response(&self, status: &str) -> Value {
        let output: Vec<&Value> = self.output.iter().filter(|v| !v.is_null()).collect();
        json!({
            "id": self.id, "object": "response", "created_at": self.created_at,
            "status": status, "model": self.model, "output": output,
        })
    }

    fn start(&mut self, out: &mut Vec<SseEvent>) {
        if self.started {
            return;
        }
        self.started = true;
        let response = self.response("in_progress");
        self.push(out, "response.created", json!({"response": response}));
        self.push(out, "response.in_progress", json!({"response": response}));
    }

    fn open_item(&mut self, index: u32, kind: Kind, out: &mut Vec<SseEvent>) {
        self.start(out);
        let output_index = self.output.len();
        let id = item_id(kind.prefix(), &self.request_id, output_index);
        // The slot is filled when the item is done: indexes stay those announced here.
        self.output.push(Value::Null);
        self.push(
            out,
            "response.output_item.added",
            json!({"output_index": output_index, "item": kind.item(&id, None)}),
        );
        if matches!(kind, Kind::Text | Kind::Refusal) {
            self.push(
                out,
                "response.content_part.added",
                json!({"item_id": id, "output_index": output_index, "content_index": 0,
                    "part": kind.part("")}),
            );
        }
        self.open.insert(
            index,
            Open {
                output_index,
                id,
                kind,
                content: String::new(),
            },
        );
    }

    /// Closes an item. `end` is the complete block when the stream gave it.
    fn close_item(&mut self, index: u32, end: Option<&ContentBlock>, out: &mut Vec<SseEvent>) {
        let Some(open) = self.open.remove(&index) else {
            return;
        };
        let content = end.and_then(shown).map_or(open.content.clone(), |(_, c)| c);
        let (id, oi) = (open.id.as_str(), open.output_index);
        match &open.kind {
            Kind::Text => {
                self.push(
                    out,
                    "response.output_text.done",
                    json!({"item_id": id, "output_index": oi, "content_index": 0, "text": content}),
                );
            }
            Kind::Refusal => {
                self.push(
                    out,
                    "response.refusal.done",
                    json!({"item_id": id, "output_index": oi, "content_index": 0, "refusal": content}),
                );
            }
            Kind::Call { custom, .. } => {
                let (delta, done, field) = if *custom {
                    (
                        "response.custom_tool_call_input.delta",
                        "response.custom_tool_call_input.done",
                        "input",
                    )
                } else {
                    (
                        "response.function_call_arguments.delta",
                        "response.function_call_arguments.done",
                        "arguments",
                    )
                };
                self.push(
                    out,
                    delta,
                    json!({"item_id": id, "output_index": oi, "delta": content}),
                );
                self.push(
                    out,
                    done,
                    json!({"item_id": id, "output_index": oi, field: content}),
                );
            }
        }
        if matches!(open.kind, Kind::Text | Kind::Refusal) {
            self.push(
                out,
                "response.content_part.done",
                json!({"item_id": id, "output_index": oi, "content_index": 0,
                    "part": open.kind.part(&content)}),
            );
        }
        let item = open.kind.item(id, Some(&content));
        self.output[oi] = item.clone();
        self.push(
            out,
            "response.output_item.done",
            json!({"output_index": oi, "item": item}),
        );
    }

    fn close_all(&mut self, out: &mut Vec<SseEvent>) {
        let mut still_open: Vec<u32> = self.open.keys().copied().collect();
        still_open.sort_unstable();
        for index in still_open {
            self.close_item(index, None, out);
        }
    }

    /// Events for one canonical event (possibly none). Keepalives produce nothing here:
    /// the writer sends an SSE comment.
    pub fn on_event(&mut self, event: &StreamEvent) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        match event {
            StreamEvent::ResponseStart { .. } => self.start(&mut out),
            StreamEvent::BlockStart {
                choice: None | Some(0),
                index,
                block,
            } => {
                let kind = match block.kind {
                    BlockKind::Text => Kind::Text,
                    BlockKind::Refusal => Kind::Refusal,
                    BlockKind::ToolUse => {
                        let name = block.name.clone().unwrap_or_default();
                        Kind::Call {
                            call_id: block.call_id.clone().unwrap_or_default(),
                            custom: block.input_kind == Some(InputKind::Text)
                                || self
                                    .freeform
                                    .contains(&*ToolNames::flat(&name, block.namespace.as_deref())),
                            name,
                            namespace: block.namespace.clone(),
                        }
                    }
                    _ => return out,
                };
                self.open_item(*index, kind, &mut out);
            }
            StreamEvent::TextDelta {
                choice: None | Some(0),
                index,
                text,
            } => {
                let Some(open) = self.open.get_mut(index) else {
                    return out;
                };
                open.content.push_str(text);
                let (event, data) = match open.kind {
                    Kind::Refusal => (
                        "response.refusal.delta",
                        json!({"item_id": open.id, "output_index": open.output_index,
                            "content_index": 0, "delta": text}),
                    ),
                    _ => (
                        "response.output_text.delta",
                        json!({"item_id": open.id, "output_index": open.output_index,
                            "content_index": 0, "delta": text}),
                    ),
                };
                self.push(&mut out, event, data);
            }
            // Arguments are sent when the block closes (rules in the module doc).
            StreamEvent::ToolInputDelta {
                choice: None | Some(0),
                index,
                raw,
            } => {
                if let Some(open) = self.open.get_mut(index) {
                    open.content.push_str(raw);
                }
            }
            StreamEvent::BlockEnd {
                choice: None | Some(0),
                index,
                block,
            } => self.close_item(*index, Some(block), &mut out),
            StreamEvent::ChoiceEnd {
                choice: None | Some(0),
                stop_reason,
            } => self.stop = Some(*stop_reason),
            StreamEvent::Usage { usage } => self.usage = Some(usage.clone()),
            StreamEvent::ResponseEnd { usage, .. } => {
                self.start(&mut out);
                self.close_all(&mut out);
                let (status, incomplete, error) = ending(self.stop.unwrap_or(StopReason::EndTurn));
                let mut response = self.response(status);
                response["incomplete_details"] = incomplete;
                response["error"] = error;
                response["usage"] = usage_to_responses(self.usage.as_ref().unwrap_or(usage));
                let event = match status {
                    "incomplete" => "response.incomplete",
                    "failed" => "response.failed",
                    _ => "response.completed",
                };
                self.push(&mut out, event, json!({"response": response}));
                self.ended = true;
            }
            StreamEvent::Error { error } => self.fail(error, &mut out),
            _ => {}
        }
        out
    }

    fn fail(&mut self, error: &CanonicalError, out: &mut Vec<SseEvent>) {
        self.start(out);
        let mut response = self.response("failed");
        response["error"] = failed_error(error);
        self.push(out, "response.failed", json!({"response": response}));
        self.ended = true;
    }
}
