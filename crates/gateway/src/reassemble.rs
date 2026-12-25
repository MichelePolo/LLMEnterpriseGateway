//! Reassembly of a captured stream (payload schema 0.1.2, `docs/observability.md`).
//!
//! A stream response is recorded as the body its dialect would give without streaming:
//! the node puts the captured SSE events back together, with the text of the deltas
//! joined, so that redaction sees a value split across events as one string. The events
//! are those the client received, ours or relayed unchanged from the provider (faithful
//! mode), so each dialect follows its public event vocabulary. Event types it does not
//! know are skipped; data it cannot read makes the whole reassembly fail, and the caller
//! decides what to save instead. Runs on captured bytes: it never panics on bad input.

use std::collections::BTreeMap;

use lgw_adapter_common::SseSplitter;
use lgw_canonical::Dialect;
use serde_json::{Map, Value, json};

/// Highest block, choice or item index accepted: a bogus index must not allocate
/// without bound.
const MAX_INDEX: usize = 10_000;

/// The non-stream body rebuilt from the SSE bytes the client received, or `None` when
/// they are not a stream of `dialect`. A cut stream gives the body of the events that
/// arrived whole; a stream that only carried an error gives the error body.
pub fn reassemble(dialect: Dialect, sse: &[u8]) -> Option<Value> {
    let mut data = Vec::new();
    for e in SseSplitter::default().push(sse).ok()? {
        if e.data.is_empty() || e.data == "[DONE]" {
            continue;
        }
        data.push(serde_json::from_str::<Value>(&e.data).ok()?);
    }
    let body = match dialect {
        Dialect::ChatCompletions => run(Chat::default(), &data)?,
        Dialect::Messages => run(Messages::default(), &data)?,
        Dialect::Responses => run(Responses::default(), &data)?,
        Dialect::Embeddings => return None,
    };
    body.is_object().then_some(body)
}

trait Assembler {
    /// Takes one event; `None` when it cannot be read.
    fn on(&mut self, ev: &Value) -> Option<()>;
    /// The body, or `None` when no event said what the response is.
    fn finish(self) -> Option<Value>;
}

fn run<A: Assembler>(mut a: A, events: &[Value]) -> Option<Value> {
    for ev in events {
        a.on(ev)?;
    }
    a.finish()
}

fn index(v: &Value, key: &str) -> Option<usize> {
    let i = usize::try_from(v.get(key)?.as_u64()?).ok()?;
    (i <= MAX_INDEX).then_some(i)
}

/// Slot `i` of `list`, grown with nulls up to it (`i` comes from [`index`]).
fn slot(list: &mut Vec<Value>, i: usize) -> &mut Value {
    if list.len() <= i {
        list.resize(i + 1, Value::Null);
    }
    &mut list[i]
}

fn filled(list: Vec<Value>) -> Value {
    Value::Array(list.into_iter().filter(|v| !v.is_null()).collect())
}

/// Appends `s` to the string at `key`, starting from an empty one.
fn append(m: &mut Map<String, Value>, key: &str, s: &str) {
    match m.get_mut(key) {
        Some(Value::String(cur)) => cur.push_str(s),
        _ => {
            m.insert(key.to_owned(), Value::String(s.to_owned()));
        }
    }
}

/// The array at `key`, created when missing or null; `None` when something else is there.
fn array<'a>(m: &'a mut Map<String, Value>, key: &str) -> Option<&'a mut Vec<Value>> {
    let v = m.entry(key).or_insert(Value::Null);
    if v.is_null() {
        *v = Value::Array(Vec::new());
    }
    v.as_array_mut()
}

fn delta(ev: &Value) -> Option<&str> {
    ev.get("delta")?.as_str()
}

/// Anthropic Messages: `message_start`, the content blocks by index with their deltas,
/// then `message_delta` with the stop reason and the final usage.
#[derive(Default)]
struct Messages {
    message: Option<Map<String, Value>>,
    blocks: Vec<Value>,
    /// The `partial_json` of each tool input still open, by block index.
    inputs: BTreeMap<usize, String>,
    error: Option<Value>,
}

impl Messages {
    /// A tool input is complete: its JSON replaces the empty `input` of the start event,
    /// or stays a string when it does not parse (a cut stream).
    fn close(&mut self, i: usize) {
        if let Some(raw) = self.inputs.remove(&i)
            && !raw.is_empty()
            && let Some(block) = self.blocks.get_mut(i).and_then(Value::as_object_mut)
        {
            let input = serde_json::from_str(&raw).unwrap_or(Value::String(raw));
            block.insert("input".into(), input);
        }
    }
}

impl Assembler for Messages {
    fn on(&mut self, ev: &Value) -> Option<()> {
        match ev.get("type")?.as_str()? {
            "message_start" => self.message = Some(ev.get("message")?.as_object()?.clone()),
            "content_block_start" => {
                let i = index(ev, "index")?;
                *slot(&mut self.blocks, i) = ev.get("content_block")?.clone();
            }
            "content_block_delta" => {
                let i = index(ev, "index")?;
                let d = ev.get("delta")?.as_object()?;
                let block = self.blocks.get_mut(i)?.as_object_mut()?;
                match d.get("type").and_then(Value::as_str) {
                    Some("input_json_delta") => self
                        .inputs
                        .entry(i)
                        .or_default()
                        .push_str(d.get("partial_json")?.as_str()?),
                    Some("citations_delta") => {
                        array(block, "citations")?.push(d.get("citation")?.clone())
                    }
                    // text_delta, thinking_delta, signature_delta and the ones to come:
                    // each string continues the field of the same name.
                    _ => {
                        for (k, v) in d.iter().filter(|(k, _)| *k != "type") {
                            match v.as_str() {
                                Some(s) => append(block, k, s),
                                None => {
                                    block.insert(k.clone(), v.clone());
                                }
                            }
                        }
                    }
                }
            }
            "content_block_stop" => self.close(index(ev, "index")?),
            "message_delta" => {
                let m = self.message.as_mut()?;
                if let Some(d) = ev.get("delta").and_then(Value::as_object) {
                    m.extend(d.clone());
                }
                // Cumulative counts: they replace those of message_start.
                if let Some(u) = ev.get("usage").and_then(Value::as_object) {
                    let usage = m.entry("usage").or_insert_with(|| json!({}));
                    if let Some(usage) = usage.as_object_mut() {
                        usage.extend(u.clone());
                    }
                }
            }
            "error" => self.error = Some(ev.clone()),
            // message_stop, ping and the event types to come.
            _ => {}
        }
        Some(())
    }

    fn finish(mut self) -> Option<Value> {
        let open: Vec<usize> = self.inputs.keys().copied().collect();
        for i in open {
            self.close(i);
        }
        let Some(mut m) = self.message else {
            return self.error;
        };
        m.insert("content".into(), filled(self.blocks));
        Some(Value::Object(m))
    }
}

/// Chat Completions: chunks with the deltas of each choice, the usage in a last chunk
/// when the client asked for it, then `[DONE]`.
#[derive(Default)]
struct Chat {
    head: Option<Map<String, Value>>,
    choices: Vec<Value>,
    usage: Option<Value>,
    error: Option<Value>,
}

/// One tool call delta: the first carries id, type and name, the next ones pieces of the
/// arguments.
fn merge_call(calls: &mut Vec<Value>, call: &Value) -> Option<()> {
    let target = slot(calls, index(call, "index")?);
    if target.is_null() {
        *target = json!({});
    }
    let target = target.as_object_mut()?;
    for (k, v) in call.as_object()? {
        match (k.as_str(), v) {
            ("index", _) | (_, Value::Null) => {}
            ("function", Value::Object(f)) => {
                let tf = target.entry("function").or_insert_with(|| json!({}));
                let tf = tf.as_object_mut()?;
                for (fk, fv) in f {
                    match (fk.as_str(), fv.as_str()) {
                        ("arguments", Some(s)) => append(tf, "arguments", s),
                        _ => {
                            tf.insert(fk.clone(), fv.clone());
                        }
                    }
                }
            }
            _ => {
                target.insert(k.clone(), v.clone());
            }
        }
    }
    Some(())
}

impl Assembler for Chat {
    fn on(&mut self, ev: &Value) -> Option<()> {
        let chunk = ev.as_object()?;
        if chunk.contains_key("error") {
            self.error = Some(ev.clone());
            return Some(());
        }
        let head = self.head.get_or_insert_with(Map::new);
        for (k, v) in chunk {
            match k.as_str() {
                "choices" | "object" => {}
                "usage" if v.is_null() => {}
                "usage" => self.usage = Some(v.clone()),
                _ => {
                    head.insert(k.clone(), v.clone());
                }
            }
        }
        for c in chunk.get("choices")?.as_array()? {
            let i = index(c, "index")?;
            let choice = slot(&mut self.choices, i);
            if choice.is_null() {
                *choice = json!({"index": i, "message": {"role": "assistant", "content": null}, "finish_reason": null});
            }
            let choice = choice.as_object_mut()?;
            if let Some(f) = c.get("finish_reason").filter(|f| !f.is_null()) {
                choice.insert("finish_reason".into(), f.clone());
            }
            let message = choice.get_mut("message")?.as_object_mut()?;
            for (k, v) in c
                .get("delta")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                match (k.as_str(), v) {
                    ("tool_calls", Value::Array(calls)) => {
                        let list = array(message, "tool_calls")?;
                        for call in calls {
                            merge_call(list, call)?;
                        }
                    }
                    ("role", _) => {
                        message.insert(k.clone(), v.clone());
                    }
                    // content, refusal, reasoning: the text goes on.
                    (_, Value::String(s)) => append(message, k, s),
                    // A null says nothing yet: it never erases text.
                    (_, Value::Null) => {
                        message.entry(k.clone()).or_insert(Value::Null);
                    }
                    _ => {
                        message.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        Some(())
    }

    fn finish(self) -> Option<Value> {
        let Some(mut body) = self.head else {
            return self.error;
        };
        body.insert("object".into(), json!("chat.completion"));
        body.insert("choices".into(), filled(self.choices));
        if let Some(u) = self.usage {
            body.insert("usage".into(), u);
        }
        Some(Value::Object(body))
    }
}

/// Responses: the terminal event (`response.completed`, `.incomplete`, `.failed`)
/// carries the whole response. Without it, in a cut or broken stream, the response is
/// rebuilt from `response.created` and the output items with their deltas.
#[derive(Default)]
struct Responses {
    response: Option<Map<String, Value>>,
    output: Vec<Value>,
    done: Option<Value>,
    error: Option<Value>,
    /// An item event could not be applied: only the terminal event can say the response.
    broken: bool,
}

impl Responses {
    fn item(&mut self, ev: &Value) -> Option<&mut Map<String, Value>> {
        self.output
            .get_mut(index(ev, "output_index")?)?
            .as_object_mut()
    }

    /// The part `key[ev[at]]` of the event's item, e.g. `content[content_index]`.
    fn part(&mut self, ev: &Value, key: &str, at: &str) -> Option<&mut Value> {
        let i = index(ev, at)?;
        Some(slot(array(self.item(ev)?, key)?, i))
    }

    /// The text of the part grows by the event's delta.
    fn grow(&mut self, ev: &Value, key: &str, at: &str, field: &str) -> Option<()> {
        let d = delta(ev)?;
        append(self.part(ev, key, at)?.as_object_mut()?, field, d);
        Some(())
    }

    /// Applies one event; `None` when it cannot be placed.
    fn apply(&mut self, kind: &str, ev: &Value) -> Option<()> {
        match kind {
            "response.created" | "response.queued" | "response.in_progress" => {
                self.response = Some(ev.get("response")?.as_object()?.clone());
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.done = Some(ev.get("response")?.clone());
            }
            "response.output_item.added" | "response.output_item.done" => {
                *slot(&mut self.output, index(ev, "output_index")?) = ev.get("item")?.clone();
            }
            "response.content_part.added" | "response.content_part.done" => {
                *self.part(ev, "content", "content_index")? = ev.get("part")?.clone();
            }
            "response.reasoning_summary_part.added" | "response.reasoning_summary_part.done" => {
                *self.part(ev, "summary", "summary_index")? = ev.get("part")?.clone();
            }
            "response.output_text.delta" | "response.reasoning_text.delta" => {
                self.grow(ev, "content", "content_index", "text")?
            }
            "response.refusal.delta" => self.grow(ev, "content", "content_index", "refusal")?,
            "response.reasoning_summary_text.delta" => {
                self.grow(ev, "summary", "summary_index", "text")?
            }
            "response.function_call_arguments.delta" => {
                let d = delta(ev)?;
                append(self.item(ev)?, "arguments", d);
            }
            "response.custom_tool_call_input.delta" => {
                let d = delta(ev)?;
                append(self.item(ev)?, "input", d);
            }
            "response.output_text.annotation.added" => {
                let a = ev.get("annotation")?.clone();
                let part = self.part(ev, "content", "content_index")?;
                array(part.as_object_mut()?, "annotations")?.push(a);
            }
            "error" => self.error = Some(ev.clone()),
            // The .done events repeat what the deltas built; the others carry no body.
            _ => {}
        }
        Some(())
    }
}

impl Assembler for Responses {
    fn on(&mut self, ev: &Value) -> Option<()> {
        let kind = ev.get("type")?.as_str()?;
        if self.apply(kind, ev).is_none() {
            self.broken = true;
        }
        Some(())
    }

    fn finish(self) -> Option<Value> {
        if self.done.is_some() {
            return self.done;
        }
        if self.broken {
            return None;
        }
        let Some(mut r) = self.response else {
            // The in-stream error event, in the shape of the error body.
            return self.error.map(|e| {
                json!({"error": {"code": e.get("code"), "message": e.get("message"), "param": e.get("param")}})
            });
        };
        r.insert("output".into(), filled(self.output));
        Some(Value::Object(r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(events: &[Value]) -> Vec<u8> {
        events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap_or("")))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn messages_join_text_tool_input_and_thinking() {
        let events = [
            json!({"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-haiku-4-5", "content": [], "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 14, "output_tokens": 1}}}),
            json!({"type": "ping"}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Cerco "}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "la mail."}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Scrivi a mario.ro"}}),
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "ssi@example.it."}}),
            json!({"type": "content_block_stop", "index": 1}),
            json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {}}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"path\": \"a"}}),
            json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": ".rs\"}"}}),
            json!({"type": "content_block_stop", "index": 2}),
            json!({"type": "future_event", "x": 1}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": null}, "usage": {"output_tokens": 30}}),
            json!({"type": "message_stop"}),
        ];
        let body = reassemble(Dialect::Messages, &sse(&events)).unwrap();
        assert_eq!(
            body,
            json!({"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-haiku-4-5",
                "content": [
                    {"type": "thinking", "thinking": "Cerco la mail.", "signature": "sig"},
                    {"type": "text", "text": "Scrivi a mario.rossi@example.it."},
                    {"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {"path": "a.rs"}},
                ],
                "stop_reason": "tool_use", "stop_sequence": null,
                "usage": {"input_tokens": 14, "output_tokens": 30}})
        );
    }

    #[test]
    fn a_cut_messages_stream_keeps_what_arrived() {
        let mut bytes = sse(&[
            json!({"type": "message_start", "message": {"id": "msg_1", "type": "message", "role": "assistant", "content": [], "usage": {}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "Write", "input": {}}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"text\": \"mail a@b.it"}}),
        ]);
        // The capture stopped in the middle of the next event.
        bytes.extend_from_slice(b"event: content_block_delta\ndata: {\"type\":\"content_bl");
        let body = reassemble(Dialect::Messages, &bytes).unwrap();
        // The unfinished input stays a string, so redaction still reads it whole.
        assert_eq!(body["content"][0]["input"], "{\"text\": \"mail a@b.it");
    }

    #[test]
    fn a_stream_with_only_an_error_gives_the_error_body() {
        let err = json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
        assert_eq!(
            reassemble(Dialect::Messages, &sse(std::slice::from_ref(&err))),
            Some(err)
        );
        let chat = b"data: {\"error\":{\"message\":\"boom\",\"type\":\"server_error\",\"param\":null,\"code\":\"provider_error\"}}\n\n";
        assert_eq!(
            reassemble(Dialect::ChatCompletions, chat).unwrap()["error"]["code"],
            "provider_error"
        );
        let resp = json!({"type": "error", "code": "timeout", "message": "slow", "param": null});
        assert_eq!(
            reassemble(Dialect::Responses, &sse(&[resp])),
            Some(json!({"error": {"code": "timeout", "message": "slow", "param": null}}))
        );
    }

    #[test]
    fn chat_chunks_become_one_completion() {
        let chunks = [
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"content": "Leggo "}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"role": "assistant", "content": "il file."}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"content": null, "tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "Read", "arguments": ""}}]}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "{\"path\":"}}]}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "\"a.rs\"}"}}]}, "finish_reason": null}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
            json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 7, "model": "local-chat", "choices": [], "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}}),
        ];
        let mut bytes: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
        bytes.push_str(": keepalive\n\ndata: [DONE]\n\n");
        let body = reassemble(Dialect::ChatCompletions, bytes.as_bytes()).unwrap();
        assert_eq!(
            body,
            json!({"id": "chatcmpl-1", "object": "chat.completion", "created": 7, "model": "local-chat",
                "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {
                    "role": "assistant", "content": "Leggo il file.",
                    "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "Read", "arguments": "{\"path\":\"a.rs\"}"}}],
                }}],
                "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}})
        );
    }

    #[test]
    fn responses_take_the_final_response_or_rebuild_it() {
        let created = json!({"type": "response.created", "response": {"id": "resp_1", "object": "response", "status": "in_progress", "model": "codex", "output": []}});
        let deltas = [
            created.clone(),
            json!({"type": "response.output_item.added", "output_index": 0, "item": {"id": "rs_1", "type": "reasoning", "summary": []}}),
            json!({"type": "response.reasoning_summary_part.added", "output_index": 0, "summary_index": 0, "part": {"type": "summary_text", "text": ""}}),
            json!({"type": "response.reasoning_summary_text.delta", "output_index": 0, "summary_index": 0, "delta": "Penso."}),
            json!({"type": "response.output_item.added", "output_index": 1, "item": {"id": "msg_1", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "response.content_part.added", "output_index": 1, "content_index": 0, "part": {"type": "output_text", "text": "", "annotations": []}}),
            json!({"type": "response.output_text.delta", "output_index": 1, "content_index": 0, "delta": "Scrivi a a"}),
            json!({"type": "response.output_text.delta", "output_index": 1, "content_index": 0, "delta": "@b.it"}),
            json!({"type": "response.output_item.added", "output_index": 2, "item": {"id": "fc_1", "type": "function_call", "call_id": "call_1", "name": "shell", "arguments": ""}}),
            json!({"type": "response.function_call_arguments.delta", "output_index": 2, "delta": "{\"cmd\":"}),
            json!({"type": "response.function_call_arguments.delta", "output_index": 2, "delta": "\"ls\"}"}),
        ];
        // Cut before the end: rebuilt from the deltas, still in progress.
        let body = reassemble(Dialect::Responses, &sse(&deltas)).unwrap();
        assert_eq!(body["status"], "in_progress");
        assert_eq!(body["output"][0]["summary"][0]["text"], "Penso.");
        assert_eq!(body["output"][1]["content"][0]["text"], "Scrivi a a@b.it");
        assert_eq!(body["output"][2]["arguments"], "{\"cmd\":\"ls\"}");

        // Whole: the final event carries the response.
        let done = json!({"id": "resp_1", "object": "response", "status": "completed", "output": [{"id": "msg_1", "type": "message"}], "usage": {"input_tokens": 3}});
        let mut all = deltas.to_vec();
        all.push(json!({"type": "response.completed", "response": done}));
        assert_eq!(
            reassemble(Dialect::Responses, &sse(&all)),
            Some(done.clone())
        );

        // A delta that cannot be placed: the final event still says the response...
        let odd = json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Ci"});
        let ended = [
            created.clone(),
            odd.clone(),
            json!({"type": "response.completed", "response": done.clone()}),
        ];
        assert_eq!(reassemble(Dialect::Responses, &sse(&ended)), Some(done));
        // ...and without it there is nothing reliable to save.
        assert_eq!(reassemble(Dialect::Responses, &sse(&[created, odd])), None);
    }

    #[test]
    fn what_is_not_a_stream_of_the_dialect_does_not_reassemble() {
        assert_eq!(reassemble(Dialect::ChatCompletions, b""), None);
        assert_eq!(
            reassemble(Dialect::ChatCompletions, b": keepalive\n\n"),
            None
        );
        assert_eq!(
            reassemble(Dialect::ChatCompletions, b"data: not json\n\n"),
            None
        );
        assert_eq!(
            reassemble(Dialect::Messages, b"data: {\"no\":\"type\"}\n\n"),
            None
        );
        // A delta for a block never started.
        let orphan = sse(&[
            json!({"type": "message_start", "message": {"id": "m", "content": []}}),
            json!({"type": "content_block_delta", "index": 3, "delta": {"type": "text_delta", "text": "x"}}),
        ]);
        assert_eq!(reassemble(Dialect::Messages, &orphan), None);
        // A bogus index does not allocate.
        let huge = sse(&[
            json!({"type": "message_start", "message": {"id": "m", "content": []}}),
            json!({"type": "content_block_start", "index": u64::MAX, "content_block": {"type": "text"}}),
        ]);
        assert_eq!(reassemble(Dialect::Messages, &huge), None);
        assert_eq!(reassemble(Dialect::Embeddings, b"data: {}\n\n"), None);
    }
}
