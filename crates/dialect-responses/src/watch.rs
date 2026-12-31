//! Provider side, read-only: everything a Responses answer says, as canonical events or as
//! a canonical response, for whoever looks at it before passing its bytes on (the content
//! rules, ADR-0063). [`crate::observe`] reads only what the metering needs.
//!
//! A Responses stream says each thing several times: in fragments, at the end of the part,
//! of the item and of the response. Here each text comes out once, with the first event that
//! carries it, so nothing reaches the client unseen and nothing is counted twice.

use std::collections::{HashMap, HashSet};

use lgw_canonical::{
    BlockHeader, BlockKind, CanonicalError, CanonicalResponse, Choice, ContentBlock, InputKind,
    Message, ProviderOrigin, Role, StreamEvent,
};
use serde_json::{Value, json};

use crate::egress;
use crate::observe::{StreamObserver, stop_reason, usage};
use crate::render::failed_error;

/// The type of an item that asks for the approval of a call to a remote MCP server.
const MCP_APPROVAL: &str = "mcp_approval_request";

/// The tool of the provider an item calls: `web_search` for `web_search_call`.
fn hosted_tool(kind: &str) -> Option<&str> {
    match kind {
        "function_call" | "custom_tool_call" => None,
        MCP_APPROVAL => Some("mcp"),
        _ => kind.strip_suffix("_call"),
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// The call or the result of a tool of the provider, with all it carries.
fn hosted(item: &Value, origin: &ProviderOrigin) -> Option<ContentBlock> {
    let kind = str_of(item, "type");
    let call_id = match str_of(item, "call_id") {
        "" => str_of(item, "id"),
        id => id,
    }
    .to_string();
    let (origin, payload) = (origin.clone(), item.clone());
    if let Some(tool) = hosted_tool(kind) {
        return Some(ContentBlock::HostedToolCall {
            call_id,
            tool: tool.to_string(),
            origin,
            payload,
            ext: None,
        });
    }
    Some(ContentBlock::HostedToolResult {
        call_id,
        tool: kind.strip_suffix("_call_output")?.to_string(),
        origin,
        payload,
        ext: None,
    })
}

/// A complete response with the tools of the provider too, which
/// [`egress::parse_response`] leaves out.
pub fn read_response(
    body: &Value,
    id: String,
    model: String,
    origin: ProviderOrigin,
) -> CanonicalResponse {
    let items = body.get("output").and_then(Value::as_array);
    let content = items
        .into_iter()
        .flatten()
        .flat_map(|item| match hosted(item, &origin) {
            Some(block) => vec![block],
            None => egress::blocks(item, &origin),
        })
        .collect();
    CanonicalResponse {
        id,
        provider_response_id: None,
        model,
        deployment: Some(origin),
        choices: vec![Choice {
            ext: None,
            index: 0,
            output: Message {
                role: Role::Assistant,
                content,
                phase: None,
            },
            stop_reason: stop_reason(body),
        }],
        usage: usage(body.get("usage")),
        warnings: None,
        ext: None,
    }
}

/// What a text of an item is, with its position in the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// Text or refusal of a message.
    Content(u64),
    Reasoning(u64),
    Summary(u64),
    /// Arguments of a call: JSON, or free text.
    Arguments(InputKind),
}

/// Reads a Responses SSE stream on the side.
#[derive(Debug)]
pub struct StreamWatcher {
    /// Outcome and usage.
    observer: StreamObserver,
    origin: ProviderOrigin,
    /// The canonical block of each part of an item.
    blocks: HashMap<(u64, u64), u32>,
    /// Bytes of each text that already came out.
    given: HashMap<(u64, Part), usize>,
    /// The calls whose tool is known, and those that get free text.
    named: HashSet<u64>,
    free_text: HashSet<u64>,
    /// The last content given out of the items of the provider's tools.
    payloads: HashMap<u64, Value>,
    /// What identifies the response, from its first event.
    response: Value,
    /// The number of the last event read.
    sequence: Option<u64>,
}

impl StreamWatcher {
    pub fn new(origin: ProviderOrigin) -> Self {
        Self {
            observer: StreamObserver::new(),
            origin,
            blocks: HashMap::new(),
            given: HashMap::new(),
            named: HashSet::new(),
            free_text: HashSet::new(),
            payloads: HashMap::new(),
            response: json!({"object": "response"}),
            sequence: None,
        }
    }

    /// The `response.failed` that takes the place of the last event read, when the content
    /// rules do not let it through: same response, same number.
    pub fn failed(&self, error: &CanonicalError) -> Value {
        let mut response = self.response.clone();
        response["status"] = json!("failed");
        response["output"] = json!([]);
        response["error"] = failed_error(error);
        json!({"type": "response.failed", "sequence_number": self.sequence.unwrap_or(0),
            "response": response})
    }

    fn block(&mut self, item: u64, content: u64) -> u32 {
        let next = self.blocks.len() as u32;
        *self.blocks.entry((item, content)).or_insert(next)
    }

    fn delta(&mut self, item: u64, part: Part, text: &str, out: &mut Vec<StreamEvent>) {
        if text.is_empty() {
            return;
        }
        *self.given.entry((item, part)).or_default() += text.len();
        let (choice, text) = (None, text.to_string());
        let event = match part {
            Part::Content(i) => StreamEvent::TextDelta {
                choice,
                index: self.block(item, i),
                text,
            },
            Part::Reasoning(_) => StreamEvent::ReasoningDelta {
                choice,
                index: self.block(item, 0),
                text,
            },
            Part::Summary(i) => StreamEvent::ReasoningSummaryDelta {
                choice,
                index: self.block(item, 0),
                summary_index: i as u32,
                text,
            },
            Part::Arguments(kind) => {
                let index = self.block(item, 0);
                if kind == InputKind::Text && self.free_text.insert(item) {
                    out.push(StreamEvent::BlockStart {
                        choice,
                        index,
                        block: BlockHeader {
                            input_kind: Some(kind),
                            ..header(BlockKind::ToolUse)
                        },
                    });
                }
                StreamEvent::ToolInputDelta {
                    choice,
                    index,
                    raw: text,
                }
            }
        };
        out.push(event);
    }

    /// A text that comes whole: what the fragments did not give yet.
    fn whole(&mut self, item: u64, part: Part, text: &str, out: &mut Vec<StreamEvent>) {
        let given = self.given.get(&(item, part)).copied().unwrap_or(0);
        if let Some(rest) = text.get(given..) {
            self.delta(item, part, rest, out);
        }
    }

    fn part(&mut self, item: u64, index: u64, part: &Value, out: &mut Vec<StreamEvent>) {
        let text = str_of(part, "text");
        match str_of(part, "type") {
            "refusal" => self.whole(item, Part::Content(index), str_of(part, "refusal"), out),
            "reasoning_text" => self.whole(item, Part::Reasoning(index), text, out),
            "summary_text" => self.whole(item, Part::Summary(index), text, out),
            _ => self.whole(item, Part::Content(index), text, out),
        }
    }

    /// The name of the tool, the first time an item has it.
    fn name(&mut self, item: u64, block: BlockHeader, out: &mut Vec<StreamEvent>) {
        if self.named.insert(item) {
            if block.input_kind == Some(InputKind::Text) {
                self.free_text.insert(item);
            }
            out.push(StreamEvent::BlockStart {
                choice: None,
                index: self.block(item, 0),
                block,
            });
        }
    }

    fn item(&mut self, n: u64, item: &Value, out: &mut Vec<StreamEvent>) {
        let kind = str_of(item, "type");
        let parts = |field: &str| item.get(field).and_then(Value::as_array);
        match kind {
            "message" | "reasoning" => {
                for field in ["summary", "content"] {
                    for (i, part) in (0..).zip(parts(field).into_iter().flatten()) {
                        self.part(n, i, part, out);
                    }
                }
            }
            "function_call" | "custom_tool_call" => {
                let (input_kind, field) = match kind {
                    "function_call" => (InputKind::Json, "arguments"),
                    _ => (InputKind::Text, "input"),
                };
                let name = str_of(item, "name");
                if !name.is_empty() {
                    let block = BlockHeader {
                        name: Some(name.to_string()),
                        namespace: item["namespace"].as_str().map(str::to_string),
                        input_kind: Some(input_kind),
                        ..header(BlockKind::ToolUse)
                    };
                    self.name(n, block, out);
                }
                self.whole(n, Part::Arguments(input_kind), str_of(item, field), out);
            }
            _ => self.provider_tool(n, item, out),
        }
    }

    /// An item of a tool of the provider: all of it, whenever there is something new. The
    /// arguments that came in fragments are not repeated.
    fn provider_tool(&mut self, n: u64, item: &Value, out: &mut Vec<StreamEvent>) {
        let mut item = item.clone();
        if let Some(fields) = item.as_object_mut() {
            fields.remove("status");
            for (field, kind) in [("arguments", InputKind::Json), ("code", InputKind::Text)] {
                if self.given.contains_key(&(n, Part::Arguments(kind))) {
                    let full = fields.remove(field);
                    let full = full.as_ref().and_then(Value::as_str).unwrap_or_default();
                    self.whole(n, Part::Arguments(kind), full, out);
                }
            }
        }
        if self.payloads.get(&n) == Some(&item) {
            return;
        }
        let Some(block) = hosted(&item, &self.origin) else {
            return;
        };
        if let ContentBlock::HostedToolCall { tool, .. } = &block {
            let head = BlockHeader {
                tool: Some(tool.clone()),
                ..header(BlockKind::HostedToolCall)
            };
            self.name(n, head, out);
        }
        // A block of its own: the fragments of the arguments are another text.
        out.push(StreamEvent::BlockEnd {
            choice: None,
            index: self.block(n, 1),
            block,
        });
        self.payloads.insert(n, item);
    }

    /// One SSE event's JSON data.
    pub fn on_event(&mut self, ev: &Value) -> Vec<StreamEvent> {
        self.sequence = ev.get("sequence_number").and_then(Value::as_u64);
        if str_of(ev, "type") == "response.created" {
            for field in ["id", "created_at", "model"] {
                if let Some(v) = ev.pointer(&format!("/response/{field}")) {
                    self.response[field] = v.clone();
                }
            }
        }
        let mut out = Vec::new();
        let n = |k: &str| ev.get(k).and_then(Value::as_u64).unwrap_or(0);
        let (item, content, summary) = (n("output_index"), n("content_index"), n("summary_index"));
        let kind = str_of(ev, "type");
        let name = kind.strip_prefix("response.").unwrap_or(kind);
        let (what, moment) = name.rsplit_once('.').unwrap_or((name, ""));
        let part = match what {
            "output_text" | "refusal" => Some(Part::Content(content)),
            "reasoning_text" => Some(Part::Reasoning(content)),
            "reasoning_summary_text" => Some(Part::Summary(summary)),
            "function_call_arguments" | "mcp_call_arguments" => {
                Some(Part::Arguments(InputKind::Json))
            }
            "custom_tool_call_input" | "code_interpreter_call_code" => {
                Some(Part::Arguments(InputKind::Text))
            }
            _ => None,
        };
        match (part, what, moment) {
            (Some(part), _, "delta") => self.delta(item, part, str_of(ev, "delta"), &mut out),
            (Some(part), _, "done") => {
                for field in ["text", "refusal", "arguments", "input", "code"] {
                    self.whole(item, part, str_of(ev, field), &mut out);
                }
            }
            (_, "content_part", _) => self.part(item, content, &ev["part"], &mut out),
            (_, "reasoning_summary_part", _) => self.part(item, summary, &ev["part"], &mut out),
            (_, "output_item", _) => self.item(item, &ev["item"], &mut out),
            _ => {
                // The end of the response repeats all its items.
                let items = ev["response"]["output"].as_array();
                for (i, item) in (0..).zip(items.into_iter().flatten()) {
                    self.item(i, item, &mut out);
                }
            }
        }
        // The deltas are already there: of the observer only the outcome is needed.
        let outcome = self.observer.on_event(ev).into_iter();
        out.extend(outcome.filter(|e| {
            matches!(
                e,
                StreamEvent::ChoiceEnd { .. }
                    | StreamEvent::ResponseEnd { .. }
                    | StreamEvent::Error { .. }
            )
        }));
        out
    }

    /// The stream ended: an error if no final event came.
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        self.observer.finish()
    }
}

fn header(kind: BlockKind) -> BlockHeader {
    BlockHeader {
        kind,
        call_id: None,
        name: None,
        namespace: None,
        input_kind: None,
        item_id: None,
        tool: None,
    }
}

#[cfg(test)]
mod tests {
    use lgw_canonical::ProviderFamily;
    use serde_json::json;

    use super::*;

    fn watcher() -> StreamWatcher {
        StreamWatcher::new(ProviderOrigin {
            family: ProviderFamily::Openai,
            deployment: "dep_x".into(),
            model: None,
        })
    }

    /// The events without what the test does not look at.
    fn seen(w: &mut StreamWatcher, ev: Value) -> Vec<String> {
        let short = |e: StreamEvent| match e {
            StreamEvent::BlockStart { index, block, .. } => {
                let name = block.name.or(block.tool);
                let space = block.namespace.map(|n| format!("{n}/")).unwrap_or_default();
                format!("{index} call {space}{}", name.unwrap_or_default())
            }
            StreamEvent::TextDelta { index, text, .. } => format!("{index} text {text}"),
            StreamEvent::ReasoningDelta { index, text, .. } => format!("{index} think {text}"),
            StreamEvent::ReasoningSummaryDelta {
                index,
                summary_index,
                text,
                ..
            } => format!("{index} sum{summary_index} {text}"),
            StreamEvent::ToolInputDelta { index, raw, .. } => format!("{index} args {raw}"),
            StreamEvent::BlockEnd { index, block, .. } => match block {
                ContentBlock::HostedToolCall { payload, .. }
                | ContentBlock::HostedToolResult { payload, .. } => format!("{index} {payload}"),
                _ => panic!("{block:?}"),
            },
            StreamEvent::ChoiceEnd { .. } => "stop".into(),
            StreamEvent::ResponseEnd { .. } => "end".into(),
            other => format!("{other:?}"),
        };
        w.on_event(&ev).into_iter().map(short).collect()
    }

    #[test]
    fn a_text_comes_out_once_with_the_first_event_that_has_it() {
        let mut w = watcher();
        let w = &mut w;
        let message = |text: &str| json!({"type": "message", "content": [{"type": "output_text", "text": text}]});
        let added = json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message", "content": []}});
        assert!(seen(w, added).is_empty());
        let delta = json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "Ci"});
        assert_eq!(seen(w, delta), ["0 text Ci"]);
        // The provider did not stream the end of the text.
        let done = json!({"type": "response.output_text.done", "output_index": 0, "content_index": 0, "text": "Ciao"});
        assert_eq!(seen(w, done), ["0 text ao"]);
        let done = json!({"type": "response.content_part.done", "output_index": 0, "content_index": 0, "part": {"type": "output_text", "text": "Ciao"}});
        assert!(seen(w, done).is_empty());
        let done = json!({"type": "response.output_item.done", "output_index": 0, "item": message("Ciao")});
        assert!(seen(w, done).is_empty());
        // An item only the end of the response has.
        let end = json!({"type": "response.completed", "response": {"status": "completed", "output": [message("Ciao"), message("Altro")]}});
        assert_eq!(seen(w, end), ["1 text Altro", "stop", "end"]);
        assert!(w.finish().is_empty());
    }

    #[test]
    fn calls_come_out_with_their_name_and_arguments() {
        let mut w = watcher();
        let w = &mut w;
        let call = |args: &str| json!({"type": "function_call", "name": "rm", "namespace": "fs", "arguments": args});
        let added =
            json!({"type": "response.output_item.added", "output_index": 0, "item": call("")});
        assert_eq!(seen(w, added), ["0 call fs/rm"]);
        let delta = json!({"type": "response.function_call_arguments.delta", "output_index": 0, "delta": "{}"});
        assert_eq!(seen(w, delta), ["0 args {}"]);
        let done = json!({"type": "response.function_call_arguments.done", "output_index": 0, "arguments": "{}"});
        assert!(seen(w, done).is_empty());
        let done =
            json!({"type": "response.output_item.done", "output_index": 0, "item": call("{}")});
        assert!(seen(w, done).is_empty());
        // Free text is announced as such before its first fragment.
        let delta = json!({"type": "response.custom_tool_call_input.delta", "output_index": 1, "delta": "a\\n"});
        assert_eq!(seen(w, delta), ["1 call ", "1 args a\\n"]);
        let item = json!({"type": "custom_tool_call", "name": "apply_patch", "input": "a\\nb"});
        let done = json!({"type": "response.output_item.done", "output_index": 1, "item": item});
        assert_eq!(seen(w, done), ["1 call apply_patch", "1 args b"]);
    }

    #[test]
    fn reasoning_and_refusals_keep_their_parts_apart() {
        let mut w = watcher();
        let w = &mut w;
        let delta = json!({"type": "response.reasoning_summary_text.delta", "output_index": 0, "summary_index": 1, "delta": "S"});
        assert_eq!(seen(w, delta), ["0 sum1 S"]);
        let item = json!({"type": "reasoning", "encrypted_content": "gAAA", "summary": [{"type": "summary_text", "text": "P"}, {"type": "summary_text", "text": "S"}], "content": [{"type": "reasoning_text", "text": "T"}]});
        let done = json!({"type": "response.output_item.done", "output_index": 0, "item": item});
        assert_eq!(seen(w, done), ["0 sum0 P", "0 think T"]);
        let done = json!({"type": "response.refusal.done", "output_index": 1, "content_index": 2, "refusal": "No"});
        assert_eq!(seen(w, done), ["1 text No"]);
    }

    #[test]
    fn the_tools_of_the_provider_are_read_whole_and_once() {
        let mut w = watcher();
        let w = &mut w;
        let item = |status: &str, output: Value| json!({"type": "mcp_call", "id": "m1", "status": status, "name": "cerca", "arguments": "{\"q\":1}", "output": output});
        let added = json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "mcp_call", "id": "m1", "status": "in_progress", "name": "cerca"}});
        let first = seen(w, added);
        assert_eq!(first[0], "0 call mcp");
        assert_eq!(first.len(), 2, "{first:?}");
        let delta = json!({"type": "response.mcp_call_arguments.delta", "output_index": 0, "delta": "{\"q\":1}"});
        assert_eq!(seen(w, delta), ["0 args {\"q\":1}"]);
        let done = json!({"type": "response.output_item.done", "output_index": 0, "item": item("completed", json!("Trovato"))});
        let last = seen(w, done);
        assert_eq!(last.len(), 1, "{last:?}");
        assert!(last[0].contains("Trovato") && !last[0].contains("arguments"));
        let end = json!({"type": "response.completed", "response": {"output": [item("completed", json!("Trovato"))]}});
        assert_eq!(seen(w, end), ["stop", "end"]);
    }

    #[test]
    fn a_whole_response_has_the_tools_of_the_provider() {
        let body = json!({"status": "completed", "output": [
            {"type": "web_search_call", "id": "ws", "action": {"query": "x"}},
            {"type": "message", "content": [{"type": "output_text", "text": "Ciao"}]},
            {"type": "shell_call_output", "call_id": "c", "output": "y"},
        ]});
        let r = read_response(&body, "r".into(), "m".into(), watcher().origin);
        let content = &r.choices[0].output.content;
        assert!(
            matches!(&content[0], ContentBlock::HostedToolCall { tool, .. } if tool == "web_search")
        );
        assert!(matches!(&content[1], ContentBlock::Text { text, .. } if text == "Ciao"));
        assert!(
            matches!(&content[2], ContentBlock::HostedToolResult { tool, .. } if tool == "shell")
        );
    }
}
