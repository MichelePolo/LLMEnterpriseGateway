//! Client side: Chat Completions request in, canonical out; canonical response, stream
//! and error back to the client.

use std::collections::{BTreeMap, HashMap};

use lgw_canonical::{
    CacheParams, CanonicalError, CanonicalRequest, CanonicalResponse, ClientContext, ContentBlock,
    ErrorCategory, GenerationParams, InputKind, Level, Message, NamedToolChoice, OutputFormat,
    ReasoningEffort, ReasoningMode, ReasoningParams, Role, StreamEvent, TextBlock, TextType,
    ToolChoice, ToolChoiceMode, ToolDefinition, ToolDefinitionKind, ToolInput, ToolKind,
};
use serde_json::{Map, Value, json};

use crate::{finish_reason, forwarded, invalid, parts_to_blocks, usage_to_chat};

/// Fields read by [`parse_request`]; anything else is reported as dropped.
const KNOWN: &[&str] = &[
    "model",
    "messages",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "max_completion_tokens",
    "max_tokens",
    "temperature",
    "top_p",
    "stop",
    "seed",
    "n",
    "presence_penalty",
    "frequency_penalty",
    "verbosity",
    "service_tier",
    "reasoning_effort",
    "response_format",
    "prompt_cache_key",
    "stream",
    "stream_options",
    "metadata",
    "user",
];

/// True for the fields [`parse_request`] reads: the known ones and the forwarded ones.
fn understood(name: &str) -> bool {
    KNOWN.contains(&name) || forwarded::is_listed(name)
}

/// What the request asked about the response that has no canonical field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientOptions {
    /// `stream_options.include_usage`: send a final chunk with `usage`.
    pub include_usage: bool,
    /// Top-level fields the gateway does not understand and therefore did not forward.
    pub dropped_fields: Vec<String>,
}

fn opt_f64(body: &Value, key: &str) -> Result<Option<f64>, CanonicalError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{key} must be a number"), key)),
    }
}

fn opt_u32(body: &Value, key: &str) -> Result<Option<u32>, CanonicalError> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| invalid(format!("{key} must be a positive integer"), key)),
    }
}

fn system_text(content: &Value, field: &str) -> Result<Vec<TextBlock>, CanonicalError> {
    parts_to_blocks(content, field)?
        .into_iter()
        .map(|b| match b {
            ContentBlock::Text { text, .. } => Ok(TextBlock {
                kind: TextType::Text,
                text,
                citations: None,
                cache: None,
                ext: None,
            }),
            _ => Err(invalid("system messages may only contain text", field)),
        })
        .collect()
}

fn tool_call(tc: &Value, field: &str) -> Result<ContentBlock, CanonicalError> {
    let call_id = tc
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("tool call id is required", field))?;
    let name = tc
        .pointer("/function/name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("tool call function.name is required", field))?;
    let raw = tc
        .pointer("/function/arguments")
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(ContentBlock::ToolUse {
        call_id: call_id.to_string(),
        name: name.to_string(),
        namespace: None,
        input: ToolInput {
            kind: InputKind::Json,
            raw: raw.to_string(),
            value: serde_json::from_str(raw).ok(),
        },
        item_id: None,
        cache: None,
        ext: None,
    })
}

/// The readable reasoning a client sends back on an assistant message, in
/// `reasoning_content` (ADR-0062): a non-empty string becomes a `reasoning` block without
/// an opaque part; an empty string or `null` leaves none.
fn assistant_reasoning(m: &Value, field: &str) -> Result<Option<ContentBlock>, CanonicalError> {
    match m.get("reasoning_content") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(ContentBlock::Reasoning {
            text: Some(s.clone()),
            summary: None,
            opaque: None,
            ext: None,
        })),
        Some(_) => Err(invalid(
            "reasoning_content must be a string",
            &format!("{field}.reasoning_content"),
        )),
    }
}

/// The readable reasoning of `blocks`, as Chat Completions carries it in
/// `reasoning_content` (ADR-0062): the text of the `reasoning` blocks or, when a block has
/// no text, its summary parts. With `signed`, blocks with an opaque part (Anthropic's
/// signed thinking) count too: their text goes to the client, never to a provider.
/// `None` when there is no text.
pub(crate) fn readable_reasoning(blocks: &[ContentBlock], signed: bool) -> Option<String> {
    let text: String = blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Reasoning {
                opaque: Some(_), ..
            } if !signed => None,
            ContentBlock::Reasoning { text: Some(t), .. } => Some(t.clone()),
            ContentBlock::Reasoning {
                summary: Some(s), ..
            } => Some(s.concat()),
            _ => None,
        })
        .collect();
    (!text.is_empty()).then_some(text)
}

fn messages(body: &Value) -> Result<(Option<Vec<TextBlock>>, Vec<Message>), CanonicalError> {
    let list = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("messages must be a non-empty array", "messages"))?;
    let mut system = Vec::new();
    let mut out: Vec<Message> = Vec::new();
    for (i, m) in list.iter().enumerate() {
        let field = format!("messages[{i}]");
        let content = m.get("content").unwrap_or(&Value::Null);
        match m.get("role").and_then(Value::as_str) {
            Some("system" | "developer") => system.extend(system_text(content, &field)?),
            Some("user") => out.push(Message {
                role: Role::User,
                content: parts_to_blocks(content, &format!("{field}.content"))?,
                phase: None,
            }),
            Some("assistant") => {
                let mut blocks = assistant_reasoning(m, &field)?
                    .into_iter()
                    .collect::<Vec<_>>();
                blocks.extend(parts_to_blocks(content, &format!("{field}.content"))?);
                if let Some(r) = m.get("refusal").and_then(Value::as_str) {
                    blocks.push(ContentBlock::Refusal {
                        text: r.to_string(),
                        ext: None,
                    });
                }
                if let Some(calls) = m.get("tool_calls").and_then(Value::as_array) {
                    for (j, tc) in calls.iter().enumerate() {
                        blocks.push(tool_call(tc, &format!("{field}.tool_calls[{j}]"))?);
                    }
                }
                out.push(Message {
                    role: Role::Assistant,
                    content: blocks,
                    phase: None,
                });
            }
            Some("tool") => {
                let call_id = m
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("tool_call_id is required", &field))?;
                let result = ContentBlock::ToolResult {
                    call_id: call_id.to_string(),
                    tool_kind: Some(ToolKind::Function),
                    content: parts_to_blocks(content, &format!("{field}.content"))?,
                    is_error: None,
                    cache: None,
                    ext: None,
                };
                match out.last_mut() {
                    Some(last) if last.role == Role::Tool => last.content.push(result),
                    _ => out.push(Message {
                        role: Role::Tool,
                        content: vec![result],
                        phase: None,
                    }),
                }
            }
            other => return Err(invalid(format!("unknown role {other:?}"), &field)),
        }
    }
    if out.is_empty() {
        return Err(invalid(
            "messages must contain at least one non-system message",
            "messages",
        ));
    }
    Ok(((!system.is_empty()).then_some(system), out))
}

fn tools(body: &Value) -> Result<Option<Vec<ToolDefinition>>, CanonicalError> {
    let Some(list) = body.get("tools").and_then(Value::as_array) else {
        return Ok(None);
    };
    list.iter()
        .enumerate()
        .map(|(i, t)| {
            let field = format!("tools[{i}]");
            if t.get("type").and_then(Value::as_str) != Some("function") {
                return Err(lgw_canonical_unsupported(
                    "only function tools are supported in Chat Completions",
                    &field,
                ));
            }
            let f = t
                .get("function")
                .ok_or_else(|| invalid("function is required", &field))?;
            Ok(ToolDefinition {
                kind: ToolDefinitionKind::Function,
                name: f
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("function.name is required", &field))?
                    .to_string(),
                namespace: None,
                description: f
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                parameters: f.get("parameters").cloned(),
                strict: f.get("strict").and_then(Value::as_bool),
                format: None,
                hosted: None,
                defer_loading: None,
                cache: None,
                ext: None,
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn lgw_canonical_unsupported(message: &str, field: &str) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::UnsupportedFeature,
        retryable: false,
        retry_after: None,
        message: message.to_string(),
        field: Some(field.to_string()),
        provider: None,
        code: None,
    }
}

fn tool_choice(v: Option<&Value>) -> Result<Option<ToolChoice>, CanonicalError> {
    Ok(match v {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(ToolChoice::Mode(match s.as_str() {
            "auto" => ToolChoiceMode::Auto,
            "none" => ToolChoiceMode::None,
            "required" => ToolChoiceMode::Required,
            _ => {
                return Err(invalid(
                    "tool_choice must be auto, none or required",
                    "tool_choice",
                ));
            }
        })),
        Some(obj) => Some(ToolChoice::Tool(NamedToolChoice {
            tool: obj
                .pointer("/function/name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tool_choice.function.name is required", "tool_choice"))?
                .to_string(),
            namespace: None,
        })),
    })
}

fn generation(body: &Value) -> Result<Option<GenerationParams>, CanonicalError> {
    let stop = match body.get("stop") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(vec![s.clone()]),
        Some(Value::Array(a)) => Some(
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        Some(_) => return Err(invalid("stop must be a string or an array", "stop")),
    };
    let verbosity = match body.get("verbosity").and_then(Value::as_str) {
        None => None,
        Some("low") => Some(Level::Low),
        Some("medium") => Some(Level::Medium),
        Some("high") => Some(Level::High),
        Some(_) => {
            return Err(invalid(
                "verbosity must be low, medium or high",
                "verbosity",
            ));
        }
    };
    let g = GenerationParams {
        max_output_tokens: match opt_u32(body, "max_completion_tokens")? {
            Some(n) => Some(n),
            None => opt_u32(body, "max_tokens")?,
        },
        temperature: opt_f64(body, "temperature")?,
        top_p: opt_f64(body, "top_p")?,
        top_k: None,
        stop,
        seed: body.get("seed").and_then(Value::as_i64),
        n: opt_u32(body, "n")?,
        presence_penalty: opt_f64(body, "presence_penalty")?,
        frequency_penalty: opt_f64(body, "frequency_penalty")?,
        verbosity,
        service_tier: body
            .get("service_tier")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    let empty = GenerationParams {
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        stop: None,
        seed: None,
        n: None,
        presence_penalty: None,
        frequency_penalty: None,
        verbosity: None,
        service_tier: None,
    };
    Ok((g != empty).then_some(g))
}

fn reasoning(body: &Value) -> Result<Option<ReasoningParams>, CanonicalError> {
    let Some(effort) = body.get("reasoning_effort").and_then(Value::as_str) else {
        return Ok(None);
    };
    let (mode, effort) = match effort {
        "none" => (ReasoningMode::Off, None),
        "minimal" => (ReasoningMode::Effort, Some(ReasoningEffort::Minimal)),
        "low" => (ReasoningMode::Effort, Some(ReasoningEffort::Low)),
        "medium" => (ReasoningMode::Effort, Some(ReasoningEffort::Medium)),
        "high" => (ReasoningMode::Effort, Some(ReasoningEffort::High)),
        "xhigh" | "max" => (ReasoningMode::Effort, Some(ReasoningEffort::Max)),
        _ => return Err(invalid("unknown reasoning_effort", "reasoning_effort")),
    };
    Ok(Some(ReasoningParams {
        mode,
        effort,
        budget_tokens: None,
        summary: None,
        include_opaque: None,
    }))
}

fn output_format(body: &Value) -> Result<Option<OutputFormat>, CanonicalError> {
    let Some(rf) = body.get("response_format").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    Ok(Some(match rf.get("type").and_then(Value::as_str) {
        Some("text") => OutputFormat::Text,
        Some("json_object") => OutputFormat::JsonObject,
        Some("json_schema") => {
            let js = rf
                .get("json_schema")
                .ok_or_else(|| invalid("json_schema is required", "response_format"))?;
            OutputFormat::JsonSchema {
                name: js
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("output")
                    .to_string(),
                schema: js.get("schema").cloned().unwrap_or(json!({})),
                strict: js.get("strict").and_then(Value::as_bool),
            }
        }
        _ => return Err(invalid("unknown response_format.type", "response_format")),
    }))
}

/// Translates a client request. `client` is filled by the gateway (key, tenant, headers);
/// its `dialect` should be `chat_completions` and its metadata is taken from the body.
pub fn parse_request(
    body: &Value,
    id: String,
    mut client: ClientContext,
) -> Result<(CanonicalRequest, ClientOptions), CanonicalError> {
    let obj = body
        .as_object()
        .ok_or_else(|| invalid("body must be a JSON object", "body"))?;
    client.unknown_fields =
        lgw_canonical::unknown_fields(obj.keys().map(String::as_str).filter(|k| !understood(k)));
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| invalid("model is required", "model"))?;
    let (system, messages) = messages(body)?;
    if let Some(meta) = body.get("metadata").and_then(Value::as_object) {
        let map: BTreeMap<String, String> = meta
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect();
        if !map.is_empty() {
            client.metadata = Some(map);
        }
    }
    let request = CanonicalRequest {
        id,
        model: model.to_string(),
        system,
        messages,
        tools: tools(body)?,
        tool_choice: tool_choice(body.get("tool_choice"))?,
        parallel_tool_calls: body.get("parallel_tool_calls").and_then(Value::as_bool),
        generation: generation(body)?,
        reasoning: reasoning(body)?,
        output_format: output_format(body)?,
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        cache: body
            .get("prompt_cache_key")
            .and_then(Value::as_str)
            .map(|k| CacheParams {
                key: Some(k.to_string()),
                ttl_seconds: None,
            }),
        client,
        ext: forwarded::parse(obj)?,
    };
    let options = ClientOptions {
        include_usage: body
            .pointer("/stream_options/include_usage")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        dropped_fields: obj.keys().filter(|k| !understood(k)).cloned().collect(),
    };
    Ok((request, options))
}

fn tool_calls_of(blocks: &[ContentBlock]) -> Vec<Value> {
    blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::ToolUse {
                call_id,
                name,
                input,
                ..
            } => Some(json!({
                "id": call_id,
                "type": "function",
                "function": {"name": name, "arguments": tool_arguments(input)},
            })),
            _ => None,
        })
        .collect()
}

/// Chat has no free-text tools: a `text` input is wrapped as `{"input": ...}`, the same
/// shape the translated function declares.
pub(crate) fn tool_arguments(input: &ToolInput) -> String {
    match input.kind {
        InputKind::Json => input.raw.clone(),
        InputKind::Text => json!({"input": input.raw}).to_string(),
    }
}

/// Renders a complete response. `created` is the Unix time of the response.
pub fn render_response(resp: &CanonicalResponse, created: u64) -> Value {
    let choices: Vec<Value> = resp
        .choices
        .iter()
        .map(|c| {
            let text: String = c
                .output
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let mut message = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { Value::String(text) }});
            if let Some(r) = readable_reasoning(&c.output.content, true) {
                message["reasoning_content"] = Value::String(r);
            }
            let calls = tool_calls_of(&c.output.content);
            if !calls.is_empty() {
                message["tool_calls"] = Value::Array(calls);
            }
            if let Some(r) = c.output.content.iter().find_map(|b| match b {
                ContentBlock::Refusal { text, .. } => Some(text),
                _ => None,
            }) {
                message["refusal"] = Value::String(r.clone());
            }
            let mut choice = json!({"index": c.index, "finish_reason": finish_reason(c.stop_reason), "message": message});
            for (k, v) in c.ext.iter().flat_map(forwarded::response_fields) {
                choice[k] = v.clone();
            }
            choice
        })
        .collect();
    json!({
        "id": resp.id,
        "object": "chat.completion",
        "created": created,
        "model": resp.model,
        "choices": choices,
        "usage": usage_to_chat(&resp.usage),
    })
}

/// One line of the SSE stream sent to the client.
#[derive(Debug, Clone, PartialEq)]
pub enum SseOut {
    /// `data: <json>`
    Data(Value),
    /// `: <comment>`, used for keepalives.
    Comment(&'static str),
    /// `data: [DONE]`
    Done,
}

/// Turns canonical stream events into Chat Completions chunks.
#[derive(Debug)]
pub struct StreamRenderer {
    id: String,
    model: String,
    created: u64,
    include_usage: bool,
    started: HashMap<u32, ()>,
    /// (choice, block index) -> position in `tool_calls`.
    tool_positions: HashMap<(u32, u32), u32>,
    tools_per_choice: HashMap<u32, u32>,
    /// Response fields of the forwarded fields (`extension` events) waiting for the next
    /// chunk of their choice.
    pending: BTreeMap<u32, Map<String, Value>>,
}

impl StreamRenderer {
    /// `model` is the logical model shown to the client.
    pub fn new(model: String, created: u64, include_usage: bool) -> Self {
        Self {
            id: String::new(),
            model,
            created,
            include_usage,
            started: HashMap::new(),
            tool_positions: HashMap::new(),
            tools_per_choice: HashMap::new(),
            pending: BTreeMap::new(),
        }
    }

    fn chunk(&self, choices: Value) -> SseOut {
        SseOut::Data(json!({
            "id": self.id,
            "object": "chat.completion.chunk",
            "created": self.created,
            "model": self.model,
            "choices": choices,
        }))
    }

    fn delta(&mut self, choice: u32, delta: Value) -> SseOut {
        self.choice_chunk(choice, delta, Value::Null)
    }

    /// A chunk of one choice, with the response fields waiting for it.
    fn choice_chunk(&mut self, choice: u32, delta: Value, finish_reason: Value) -> SseOut {
        let mut item = json!({"index": choice, "delta": delta});
        for (k, v) in self.pending.remove(&choice).into_iter().flatten() {
            item[k] = v;
        }
        item["finish_reason"] = finish_reason;
        self.chunk(json!([item]))
    }

    /// Chunks with only the response fields still waiting, when no chunk of their choice
    /// is coming.
    fn flush_pending(&mut self) -> Vec<SseOut> {
        let choices: Vec<u32> = self.pending.keys().copied().collect();
        choices
            .into_iter()
            .map(|c| self.choice_chunk(c, json!({}), Value::Null))
            .collect()
    }

    /// Chunks for one event (possibly none).
    pub fn on_event(&mut self, event: &StreamEvent) -> Vec<SseOut> {
        match event {
            StreamEvent::ResponseStart { id, .. } => {
                self.id = id.clone();
                vec![]
            }
            StreamEvent::BlockStart {
                choice,
                index,
                block,
            } => {
                let c = choice.unwrap_or(0);
                let first = self.started.insert(c, ()).is_none();
                if block.kind == lgw_canonical::BlockKind::ToolUse {
                    let pos = self.tools_per_choice.entry(c).or_insert(0);
                    let k = *pos;
                    *pos += 1;
                    self.tool_positions.insert((c, *index), k);
                    let mut delta = json!({"tool_calls": [{
                        "index": k,
                        "id": block.call_id,
                        "type": "function",
                        "function": {"name": block.name, "arguments": ""},
                    }]});
                    if first {
                        delta["role"] = json!("assistant");
                        delta["content"] = Value::Null;
                    }
                    vec![self.delta(c, delta)]
                } else if first {
                    vec![self.delta(c, json!({"role": "assistant", "content": ""}))]
                } else {
                    vec![]
                }
            }
            StreamEvent::TextDelta { choice, text, .. } => {
                vec![self.delta(choice.unwrap_or(0), json!({"content": text}))]
            }
            // Readable reasoning (ADR-0062), in the field the compatible servers use.
            StreamEvent::ReasoningDelta { choice, text, .. }
            | StreamEvent::ReasoningSummaryDelta { choice, text, .. } => {
                vec![self.delta(choice.unwrap_or(0), json!({"reasoning_content": text}))]
            }
            StreamEvent::ToolInputDelta { choice, index, raw } => {
                let c = choice.unwrap_or(0);
                match self.tool_positions.get(&(c, *index)) {
                    Some(k) => vec![self.delta(
                        c,
                        json!({"tool_calls": [{"index": k, "function": {"arguments": raw}}]}),
                    )],
                    None => vec![],
                }
            }
            StreamEvent::Extension { choice, ext } => {
                let c = choice.unwrap_or(0);
                // A second event before a chunk of its choice: the first goes alone.
                let mut out = vec![];
                if self.pending.contains_key(&c) {
                    out.push(self.choice_chunk(c, json!({}), Value::Null));
                }
                let fields: Map<String, Value> = forwarded::response_fields(ext)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !fields.is_empty() {
                    self.pending.insert(c, fields);
                }
                out
            }
            StreamEvent::ChoiceEnd {
                choice,
                stop_reason,
            } => vec![self.choice_chunk(
                choice.unwrap_or(0),
                json!({}),
                json!(finish_reason(*stop_reason)),
            )],
            StreamEvent::ResponseEnd { usage, .. } => {
                let mut out = self.flush_pending();
                if self.include_usage {
                    let SseOut::Data(mut c) = self.chunk(json!([])) else {
                        unreachable!()
                    };
                    c["usage"] = usage_to_chat(usage);
                    out.push(SseOut::Data(c));
                }
                out.push(SseOut::Done);
                out
            }
            StreamEvent::Keepalive => vec![SseOut::Comment("keepalive")],
            StreamEvent::Error { error } => vec![SseOut::Data(render_error(error).1)],
            // Signatures and encrypted reasoning have no place in Chat Completions.
            _ => vec![],
        }
    }
}

/// HTTP status and body of an error in the OpenAI shape.
pub fn render_error(err: &CanonicalError) -> (u16, Value) {
    use ErrorCategory as C;
    let (status, kind) = match err.category {
        C::Authentication => (401, "invalid_request_error"),
        C::Permission => (403, "permission_error"),
        C::NotFound => (404, "invalid_request_error"),
        C::InvalidRequest | C::UnsupportedFeature | C::ContextExceeded | C::ContentFilter => {
            (400, "invalid_request_error")
        }
        C::RateLimited | C::QuotaExceeded => (429, "rate_limit_error"),
        C::ProviderOverloaded => (503, "server_error"),
        C::ProviderError => (502, "server_error"),
        C::Timeout => (504, "server_error"),
        C::Internal => (500, "server_error"),
    };
    (
        status,
        json!({"error": {"message": err.message, "type": kind, "param": err.field, "code": error_code(err)}}),
    )
}

/// The gateway's `error.code` for a canonical error, the same in every dialect
/// (`GatewayErrorCode` in inference.yaml, docs/spec/canonical-mappings.md#errori): the
/// error's own `code` when it has one, otherwise the category's. Some are OpenAI's own
/// codes, so OpenAI clients recognize them.
pub fn error_code(err: &CanonicalError) -> &'static str {
    use ErrorCategory as C;
    if let Some(code) = err.code {
        return code.as_str();
    }
    match err.category {
        C::Authentication => "invalid_api_key",
        C::Permission => "permission_denied",
        C::NotFound => "model_not_found",
        C::InvalidRequest => "invalid_request",
        C::UnsupportedFeature => "unsupported_feature",
        C::ContextExceeded => "context_length_exceeded",
        C::ContentFilter => "content_filter",
        C::RateLimited => "rate_limit_exceeded",
        C::QuotaExceeded => "insufficient_quota",
        C::ProviderOverloaded => "provider_overloaded",
        C::ProviderError => "provider_error",
        C::Timeout => "timeout",
        C::Internal => "internal_error",
    }
}
