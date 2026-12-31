//! Client side: a Messages request becomes a [`CanonicalRequest`]; a canonical response,
//! stream or error goes back to the client in the Messages shape.
//!
//! The canonical form serves keys, routing, policy and metering. When the request goes to
//! Anthropic in faithful mode the original body is forwarded instead, so fields the
//! canonical model does not carry (`context_management`, `mcp_servers`, `container`...)
//! are listed in `dropped_fields` but not lost. When another family serves it, the
//! response is rendered here (docs/spec/canonical-mappings.md#messages-servito-da-unaltra-famiglia).

use std::collections::HashMap;

use lgw_canonical::{
    BlockKind, CacheMarker, CanonicalError, CanonicalRequest, CanonicalResponse, ClientContext,
    ContentBlock, ErrorCategory, GenerationParams, HostedTool, InputKind, MediaSource, Message,
    OutputFormat, ProviderFamily, ProviderOrigin, ReasoningEffort, ReasoningMode, ReasoningParams,
    Role, StopReason, StreamEvent, TextBlock, TextType, ToolChoice, ToolChoiceMode, ToolDefinition,
    ToolDefinitionKind, ToolInput, ToolKind, ToolNames, Usage,
};
use serde_json::{Value, json};

use crate::to_block;

/// Top-level fields the canonical model carries.
const KNOWN: &[&str] = &[
    "model",
    "max_tokens",
    "system",
    "messages",
    "tools",
    "tool_choice",
    "temperature",
    "top_p",
    "top_k",
    "stop_sequences",
    "stream",
    "thinking",
    "service_tier",
    "metadata",
    "output_config",
];

fn invalid(message: impl Into<String>, field: &str) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::InvalidRequest,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: Some(field.to_string()),
        provider: None,
        code: None,
    }
}

/// `cache_control` of a block as a canonical marker (Anthropic default TTL: 5 minutes).
fn cache(v: &Value) -> Option<CacheMarker> {
    let c = v.get("cache_control")?;
    let ttl = match c.get("ttl").and_then(Value::as_str) {
        Some("1h") => 3600,
        _ => 300,
    };
    Some(CacheMarker {
        ttl_seconds: Some(ttl),
    })
}

fn set_cache(block: &mut ContentBlock, marker: Option<CacheMarker>) {
    match block {
        ContentBlock::Text { cache, .. }
        | ContentBlock::Image { cache, .. }
        | ContentBlock::Document { cache, .. }
        | ContentBlock::ToolUse { cache, .. }
        | ContentBlock::ToolResult { cache, .. } => *cache = marker,
        _ => {}
    }
}

fn media(src: &Value, field: &str) -> Result<MediaSource, CanonicalError> {
    let s = |k: &str| src.get(k).and_then(Value::as_str).map(str::to_string);
    match src.get("type").and_then(Value::as_str) {
        Some("base64") => Ok(MediaSource::Base64 {
            media_type: s("media_type").unwrap_or_default(),
            data: s("data").unwrap_or_default(),
            detail: None,
        }),
        Some("url") => Ok(MediaSource::Url {
            url: s("url").unwrap_or_default(),
            detail: None,
        }),
        Some("file") => Ok(MediaSource::File {
            file_id: s("file_id").unwrap_or_default(),
        }),
        Some("text") => Ok(MediaSource::Text {
            text: s("data").unwrap_or_default(),
            media_type: s("media_type"),
        }),
        _ => Err(invalid("unknown media source", field)),
    }
}

fn text_blocks(v: &Value, field: &str) -> Result<Vec<TextBlock>, CanonicalError> {
    match v {
        Value::String(s) => Ok(vec![TextBlock {
            kind: TextType::Text,
            text: s.clone(),
            citations: None,
            cache: None,
            ext: None,
        }]),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if b.get("type").and_then(Value::as_str) != Some("text") {
                    return Err(invalid(
                        "system blocks must be text",
                        &format!("{field}[{i}]"),
                    ));
                }
                Ok(TextBlock {
                    kind: TextType::Text,
                    text: b
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    citations: None,
                    cache: cache(b),
                    ext: None,
                })
            })
            .collect(),
        _ => Err(invalid(
            "expected a string or an array of text blocks",
            field,
        )),
    }
}

/// One content block of a request message.
fn block(v: &Value, field: &str, origin: &ProviderOrigin) -> Result<ContentBlock, CanonicalError> {
    let kind = v.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut out = match kind {
        "image" => ContentBlock::Image {
            source: media(v.get("source").unwrap_or(&Value::Null), field)?,
            cache: None,
            ext: None,
        },
        "document" => ContentBlock::Document {
            source: media(v.get("source").unwrap_or(&Value::Null), field)?,
            title: v.get("title").and_then(Value::as_str).map(str::to_string),
            cache: None,
            ext: None,
        },
        "tool_result" => ContentBlock::ToolResult {
            call_id: v
                .get("tool_use_id")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tool_result without tool_use_id", field))?
                .to_string(),
            tool_kind: Some(ToolKind::Function),
            content: match v.get("content") {
                None | Some(Value::Null) => vec![],
                Some(Value::String(s)) => vec![text(s)],
                Some(Value::Array(a)) => a
                    .iter()
                    .enumerate()
                    .map(|(i, b)| block(b, &format!("{field}.content[{i}]"), origin))
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err(invalid("invalid tool_result content", field)),
            },
            is_error: v.get("is_error").and_then(Value::as_bool),
            cache: None,
            ext: None,
        },
        _ => to_block(v, origin, &ToolNames::default())
            .ok_or_else(|| invalid(format!("unsupported content block type {kind:?}"), field))?,
    };
    set_cache(&mut out, cache(v));
    Ok(out)
}

fn text(s: &str) -> ContentBlock {
    ContentBlock::Text {
        text: s.to_string(),
        citations: None,
        cache: None,
        ext: None,
    }
}

/// Messages: `tool_result` blocks inside a user message become a canonical `tool` message,
/// keeping their order relative to the other blocks.
/// Messages with role `system` inside `messages` (Claude Code sends them for reminders)
/// have no canonical role: their text joins the canonical `system`, in order. Faithful mode
/// forwards them where they are.
fn messages(
    body: &Value,
    origin: &ProviderOrigin,
) -> Result<(Vec<Message>, Vec<TextBlock>), CanonicalError> {
    let list = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("messages is required", "messages"))?;
    let mut out: Vec<Message> = vec![];
    let mut system = vec![];
    for (i, m) in list.iter().enumerate() {
        let field = format!("messages[{i}]");
        let role = match m.get("role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            Some("system") => {
                system.extend(text_blocks(
                    m.get("content").unwrap_or(&Value::Null),
                    &format!("{field}.content"),
                )?);
                continue;
            }
            _ => return Err(invalid("role must be user, assistant or system", &field)),
        };
        let blocks = match m.get("content") {
            Some(Value::String(s)) => vec![text(s)],
            Some(Value::Array(a)) => a
                .iter()
                .enumerate()
                .map(|(j, b)| block(b, &format!("{field}.content[{j}]"), origin))
                .collect::<Result<_, _>>()?,
            _ => return Err(invalid("content must be a string or an array", &field)),
        };
        // A new input message always opens a new canonical message, even if the role
        // repeats: the client's turn boundaries are kept.
        let start = out.len();
        for b in blocks {
            let r = if matches!(b, ContentBlock::ToolResult { .. }) {
                Role::Tool
            } else {
                role
            };
            push_into(&mut out, start, r, b);
        }
    }
    Ok((out, system))
}

/// Appends `b` to the last message produced for the current input message, or opens a new
/// one when the role changes.
fn push_into(out: &mut Vec<Message>, start: usize, role: Role, b: ContentBlock) {
    let open = out.len() > start;
    match out.last_mut() {
        Some(m) if open && m.role == role => m.content.push(b),
        _ => out.push(Message {
            role,
            content: vec![b],
            phase: None,
        }),
    }
}

fn tools(body: &Value) -> Result<Option<Vec<ToolDefinition>>, CanonicalError> {
    let Some(list) = body.get("tools") else {
        return Ok(None);
    };
    let list = list
        .as_array()
        .ok_or_else(|| invalid("tools must be an array", "tools"))?;
    list.iter()
        .enumerate()
        .map(|(i, t)| {
            let name = t
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tool without name", &format!("tools[{i}]")))?
                .to_string();
            let kind = t.get("type").and_then(Value::as_str);
            let hosted = matches!(kind, Some(k) if k != "custom");
            Ok(ToolDefinition {
                kind: if hosted {
                    ToolDefinitionKind::Hosted
                } else {
                    ToolDefinitionKind::Function
                },
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                parameters: if hosted {
                    None
                } else {
                    t.get("input_schema").cloned()
                },
                strict: t.get("strict").and_then(Value::as_bool),
                format: None,
                hosted: hosted.then(|| HostedTool {
                    tool: kind.unwrap_or_default().to_string(),
                    family: Some(ProviderFamily::Anthropic),
                    config: Some(t.clone()),
                }),
                defer_loading: t.get("defer_loading").and_then(Value::as_bool),
                cache: cache(t),
                namespace: None,
                ext: None,
                name,
            })
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

fn tool_choice(body: &Value) -> Result<(Option<ToolChoice>, Option<bool>), CanonicalError> {
    let Some(tc) = body.get("tool_choice") else {
        return Ok((None, None));
    };
    let parallel = tc
        .get("disable_parallel_tool_use")
        .and_then(Value::as_bool)
        .map(|d| !d);
    let choice = match tc.get("type").and_then(Value::as_str) {
        Some("auto") => ToolChoice::Mode(ToolChoiceMode::Auto),
        Some("any") => ToolChoice::Mode(ToolChoiceMode::Required),
        Some("none") => ToolChoice::Mode(ToolChoiceMode::None),
        Some("tool") => ToolChoice::Tool(lgw_canonical::NamedToolChoice {
            tool: tc
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("tool_choice of type tool needs a name", "tool_choice"))?
                .to_string(),
            namespace: None,
        }),
        _ => return Err(invalid("unknown tool_choice type", "tool_choice")),
    };
    Ok((Some(choice), parallel))
}

fn reasoning(body: &Value) -> Option<ReasoningParams> {
    let effort = body
        .pointer("/output_config/effort")
        .and_then(Value::as_str)
        .and_then(|e| serde_json::from_value::<ReasoningEffort>(Value::String(e.into())).ok());
    let thinking = body.get("thinking");
    let mode = match thinking.and_then(|t| t.get("type")).and_then(Value::as_str) {
        Some("enabled") => ReasoningMode::Budget,
        Some("adaptive") => ReasoningMode::Adaptive,
        Some("disabled") => ReasoningMode::Off,
        _ if effort.is_some() => ReasoningMode::Effort,
        _ => return None,
    };
    Some(ReasoningParams {
        mode,
        effort,
        budget_tokens: thinking
            .and_then(|t| t.get("budget_tokens"))
            .and_then(Value::as_u64)
            .map(|b| b as u32),
        summary: None,
        include_opaque: None,
    })
}

/// `output_config.format`: Anthropic's structured output, only `json_schema` with a schema
/// (docs/spec/canonical-mappings.md#output-strutturato). Messages has no name and always
/// enforces the schema, hence the fixed name and `strict`.
fn output_format(body: &Value) -> Result<Option<OutputFormat>, CanonicalError> {
    let Some(format) = body.pointer("/output_config/format") else {
        return Ok(None);
    };
    const FIELD: &str = "output_config.format";
    match format.get("type").and_then(Value::as_str) {
        Some("json_schema") => {}
        Some(other) => {
            return Err(crate::unsupported(
                format!("structured output of type {other} is not supported"),
                FIELD,
            ));
        }
        None => return Err(invalid("output_config.format needs a type", FIELD)),
    }
    let schema = format
        .get("schema")
        .filter(|s| s.is_object())
        .ok_or_else(|| invalid("a json_schema format needs a schema object", FIELD))?;
    Ok(Some(OutputFormat::JsonSchema {
        name: "output".into(),
        schema: schema.clone(),
        strict: Some(true),
    }))
}

/// A parsed request and the top-level fields the canonical model does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRequest {
    pub request: CanonicalRequest,
    pub dropped_fields: Vec<String>,
}

/// Parses a Messages request. `origin` is attached to signed reasoning the client sends
/// back: the signature does not say which deployment made it, so the gateway uses the
/// deployment chosen for this request (fixture 06).
pub fn parse_request(
    body: &Value,
    id: String,
    mut client: ClientContext,
    origin: &ProviderOrigin,
) -> Result<ParsedRequest, CanonicalError> {
    let obj = body
        .as_object()
        .ok_or_else(|| invalid("the body must be a JSON object", "body"))?;
    client.unknown_fields = lgw_canonical::unknown_fields(
        obj.keys()
            .map(String::as_str)
            .filter(|k| !KNOWN.contains(k)),
    );
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("model is required", "model"))?
        .to_string();
    let f64_of = |k: &str| body.get(k).and_then(Value::as_f64);
    let generation = GenerationParams {
        max_output_tokens: body
            .get("max_tokens")
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        temperature: f64_of("temperature"),
        top_p: f64_of("top_p"),
        top_k: body.get("top_k").and_then(Value::as_u64).map(|v| v as u32),
        stop: body
            .get("stop_sequences")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            }),
        seed: None,
        n: None,
        presence_penalty: None,
        frequency_penalty: None,
        verbosity: None,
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
    let (tool_choice, parallel_tool_calls) = tool_choice(body)?;
    let (messages, extra_system) = messages(body, origin)?;
    let mut system = body
        .get("system")
        .map(|s| text_blocks(s, "system"))
        .transpose()?;
    if !extra_system.is_empty() {
        system.get_or_insert_with(Vec::new).extend(extra_system);
    }
    let request = CanonicalRequest {
        id,
        model,
        system,
        messages,
        tools: tools(body)?,
        tool_choice,
        parallel_tool_calls,
        generation: (generation != empty).then_some(generation),
        reasoning: reasoning(body),
        output_format: output_format(body)?,
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        cache: None,
        client,
        ext: None,
    };
    let dropped_fields = obj
        .keys()
        .filter(|k| !KNOWN.contains(&k.as_str()))
        .cloned()
        .collect();
    Ok(ParsedRequest {
        request,
        dropped_fields,
    })
}

// ------------------------------------------------------------------ responses

/// The Messages `stop_reason` of a canonical one (`content_filter` has none: `refusal`).
pub fn stop_reason_str(stop: StopReason) -> &'static str {
    match stop {
        StopReason::EndTurn => "end_turn",
        StopReason::MaxTokens => "max_tokens",
        StopReason::StopSequence => "stop_sequence",
        StopReason::ToolUse => "tool_use",
        StopReason::Pause => "pause_turn",
        StopReason::Refusal | StopReason::ContentFilter => "refusal",
        StopReason::ContextExceeded => "model_context_window_exceeded",
    }
}

/// A turn that calls tools ends with `tool_use`, whatever the server said (Ollama says
/// `stop`): the client runs tools only then.
fn final_stop(stop: StopReason, calls_tools: bool) -> &'static str {
    if calls_tools && stop == StopReason::EndTurn {
        "tool_use"
    } else {
        stop_reason_str(stop)
    }
}

/// Canonical usage in the Messages shape (cached tokens are not part of `input_tokens`).
pub fn usage_to_messages(u: &Usage) -> Value {
    json!({
        "input_tokens": u.input_tokens,
        "cache_creation_input_tokens": u.cache_write_tokens.unwrap_or(0),
        "cache_read_input_tokens": u.cache_read_tokens.unwrap_or(0),
        "output_tokens": u.output_tokens,
    })
}

/// The `input` object of a `tool_use` block. Messages takes an object: arguments that do
/// not parse to one become `{}`, with a warning, so that the client sends the error back
/// to the model instead of failing the turn.
fn tool_input(input: &ToolInput, call_id: &str) -> Value {
    let parsed = match input.kind {
        InputKind::Json => serde_json::from_str::<Value>(&input.raw).ok(),
        // A free-text tool is declared with one `input` string parameter.
        InputKind::Text => Some(json!({"input": input.raw})),
    };
    match parsed {
        Some(v @ Value::Object(_)) => v,
        _ => {
            tracing::warn!(
                call_id,
                "tool arguments are not a JSON object: sent as {{}}"
            );
            json!({})
        }
    }
}

/// A content block as Messages shows it, or `None` for what this dialect does not show:
/// reasoning without an Anthropic signature (a later faithful turn would be refused for
/// it), and hosted tools of another provider.
fn render_block(b: &ContentBlock) -> Option<Value> {
    match b {
        ContentBlock::Text { text, .. } | ContentBlock::Refusal { text, .. } => {
            Some(json!({"type": "text", "text": text}))
        }
        ContentBlock::ToolUse {
            call_id,
            name,
            input,
            ..
        } => Some(json!({
            "type": "tool_use", "id": call_id, "name": name, "input": tool_input(input, call_id),
        })),
        ContentBlock::Reasoning {
            text,
            opaque: Some(o),
            ..
        } if o.origin.family == ProviderFamily::Anthropic && o.signature.is_some() => Some(json!({
            "type": "thinking", "thinking": text.clone().unwrap_or_default(), "signature": o.signature,
        })),
        _ => None,
    }
}

/// The message id shown to the client: `msg_` and the gateway's request id.
pub fn message_id(request_id: &str) -> String {
    format!("msg_{}", request_id.trim_start_matches("req_"))
}

/// Renders a complete response for a Messages client. `model` is the logical model.
pub fn render_response(resp: &CanonicalResponse, request_id: &str, model: &str) -> Value {
    let choice = resp.choices.first();
    let blocks = choice.map(|c| c.output.content.as_slice()).unwrap_or(&[]);
    let calls_tools = blocks
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
    let stop = choice.map_or(StopReason::EndTurn, |c| c.stop_reason);
    json!({
        "id": message_id(request_id),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": blocks.iter().filter_map(render_block).collect::<Vec<_>>(),
        "stop_reason": final_stop(stop, calls_tools),
        "stop_sequence": null,
        "usage": usage_to_messages(&resp.usage),
    })
}

/// HTTP status and Anthropic `error.type` of a canonical error category.
pub fn error_type(category: ErrorCategory) -> (u16, &'static str) {
    use ErrorCategory as C;
    match category {
        C::Authentication => (401, "authentication_error"),
        C::Permission => (403, "permission_error"),
        C::NotFound => (404, "not_found_error"),
        C::InvalidRequest | C::UnsupportedFeature | C::ContextExceeded | C::ContentFilter => {
            (400, "invalid_request_error")
        }
        C::RateLimited | C::QuotaExceeded => (429, "rate_limit_error"),
        C::ProviderOverloaded => (529, "overloaded_error"),
        C::ProviderError => (502, "api_error"),
        C::Timeout => (504, "api_error"),
        C::Internal => (500, "api_error"),
    }
}

/// The data of the `error` event of a stream. A code of the gateway goes with it, as in the
/// body of an error.
pub fn stream_error(error: &CanonicalError) -> Value {
    let kind = match error.category {
        ErrorCategory::ProviderOverloaded => "overloaded_error",
        ErrorCategory::ContentFilter => "invalid_request_error",
        _ => "api_error",
    };
    let mut data = json!({"type": "error", "error": {"type": kind, "message": error.message}});
    if let Some(code) = error.code {
        data["error"]["code"] = json!(code.as_str());
    }
    data
}

/// One SSE event towards the client: its `event:` name and its data.
#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    pub event: &'static str,
    pub data: Value,
}

impl SseEvent {
    fn new(event: &'static str, data: Value) -> Self {
        Self { event, data }
    }
}

/// A block being streamed to the client.
#[derive(Debug)]
struct Shown {
    /// Its index in the client's `content`.
    index: u32,
    /// Tool arguments, held back until the block ends (they are checked first).
    tool: bool,
}

/// Turns canonical stream events into the Messages SSE stream. Blocks the dialect does not
/// show are skipped, so the client's indexes stay contiguous.
#[derive(Debug)]
pub struct StreamRenderer {
    id: String,
    model: String,
    started: bool,
    /// Canonical block index -> the block as the client sees it.
    open: HashMap<u32, Shown>,
    next_index: u32,
    calls_tools: bool,
    stop: Option<StopReason>,
    usage: Option<Usage>,
    ended: bool,
}

impl StreamRenderer {
    /// `request_id` is the gateway's request id, `model` the logical model.
    pub fn new(request_id: &str, model: String) -> Self {
        Self {
            id: message_id(request_id),
            model,
            started: false,
            open: HashMap::new(),
            next_index: 0,
            calls_tools: false,
            stop: None,
            usage: None,
            ended: false,
        }
    }

    fn start(&mut self, out: &mut Vec<SseEvent>) {
        if self.started {
            return;
        }
        self.started = true;
        // OpenAI-compatible servers count tokens at the end: the totals come with
        // `message_delta`.
        out.push(SseEvent::new(
            "message_start",
            json!({"type": "message_start", "message": {
                "id": self.id, "type": "message", "role": "assistant", "model": self.model,
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 0, "output_tokens": 0},
            }}),
        ));
    }

    fn stop_block(&mut self, index: u32, end: Option<&ContentBlock>, out: &mut Vec<SseEvent>) {
        let Some(shown) = self.open.remove(&index) else {
            return;
        };
        if shown.tool {
            let input = match end {
                Some(ContentBlock::ToolUse { call_id, input, .. }) => tool_input(input, call_id),
                _ => json!({}),
            };
            out.push(SseEvent::new(
                "content_block_delta",
                json!({"type": "content_block_delta", "index": shown.index,
                    "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
            ));
        }
        out.push(SseEvent::new(
            "content_block_stop",
            json!({"type": "content_block_stop", "index": shown.index}),
        ));
    }

    /// Events for one canonical event (possibly none). Only the first choice is shown:
    /// Messages has no `n`.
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
                let content = match block.kind {
                    BlockKind::Text | BlockKind::Refusal => json!({"type": "text", "text": ""}),
                    BlockKind::ToolUse => json!({
                        "type": "tool_use", "id": block.call_id, "name": block.name, "input": {},
                    }),
                    _ => return out,
                };
                self.start(&mut out);
                let shown = Shown {
                    index: self.next_index,
                    tool: block.kind == BlockKind::ToolUse,
                };
                self.next_index += 1;
                self.calls_tools |= shown.tool;
                out.push(SseEvent::new(
                    "content_block_start",
                    json!({"type": "content_block_start", "index": shown.index, "content_block": content}),
                ));
                self.open.insert(*index, shown);
            }
            StreamEvent::TextDelta {
                choice: None | Some(0),
                index,
                text,
            } => {
                if let Some(shown) = self.open.get(index) {
                    out.push(SseEvent::new(
                        "content_block_delta",
                        json!({"type": "content_block_delta", "index": shown.index,
                            "delta": {"type": "text_delta", "text": text}}),
                    ));
                }
            }
            StreamEvent::BlockEnd {
                choice: None | Some(0),
                index,
                block,
            } => self.stop_block(*index, Some(block), &mut out),
            StreamEvent::ChoiceEnd {
                choice: None | Some(0),
                stop_reason,
            } => self.stop = Some(*stop_reason),
            StreamEvent::Usage { usage } => self.usage = Some(usage.clone()),
            StreamEvent::Keepalive => {
                out.push(SseEvent::new("ping", json!({"type": "ping"})));
            }
            StreamEvent::ResponseEnd { usage, .. } => {
                self.start(&mut out);
                let mut still_open: Vec<u32> = self.open.keys().copied().collect();
                still_open.sort_unstable();
                for index in still_open {
                    self.stop_block(index, None, &mut out);
                }
                let stop = final_stop(self.stop.unwrap_or(StopReason::EndTurn), self.calls_tools);
                out.push(SseEvent::new(
                    "message_delta",
                    json!({"type": "message_delta",
                        "delta": {"stop_reason": stop, "stop_sequence": null},
                        "usage": usage_to_messages(self.usage.as_ref().unwrap_or(usage))}),
                ));
                out.push(SseEvent::new(
                    "message_stop",
                    json!({"type": "message_stop"}),
                ));
                self.ended = true;
            }
            StreamEvent::Error { error } => {
                out.push(SseEvent::new("error", stream_error(error)));
                self.ended = true;
            }
            // Tool arguments wait for the end of their block; reasoning is not shown.
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgw_canonical::Dialect;

    #[test]
    fn system_messages_join_the_system_prompt() {
        let body = serde_json::json!({
            "model": "m", "max_tokens": 10, "system": "base",
            "thinking": {"type": "adaptive", "display": "omitted"}, "output_config": {"effort": "high"},
            "messages": [
                {"role": "user", "content": "ciao"},
                {"role": "system", "content": [{"type": "text", "text": "promemoria"}]}
            ]
        });
        let client = ClientContext {
            dialect: Dialect::Messages,
            api_key_id: "k".into(),
            tenant: None,
            user_agent: None,
            session_hint: None,
            forwardable_headers: None,
            metadata: None,
            constraints: None,
            unknown_fields: None,
        };
        let origin = ProviderOrigin {
            family: ProviderFamily::Anthropic,
            deployment: "d".into(),
            model: None,
        };
        let r = parse_request(&body, "r".into(), client, &origin)
            .unwrap()
            .request;
        let texts: Vec<&str> = r
            .system
            .as_ref()
            .unwrap()
            .iter()
            .map(|b| b.text.as_str())
            .collect();
        assert_eq!(texts, ["base", "promemoria"]);
        assert_eq!(r.messages.len(), 1);
        let reasoning = r.reasoning.unwrap();
        assert_eq!(
            (reasoning.mode, reasoning.effort),
            (ReasoningMode::Adaptive, Some(ReasoningEffort::High))
        );
    }

    fn usage(input: u64, cached: u64, output: u64) -> Usage {
        Usage {
            input_tokens: input,
            cache_read_tokens: Some(cached),
            cache_write_tokens: None,
            cache_write_ttl_seconds: None,
            output_tokens: output,
            reasoning_tokens: None,
            units: None,
            source: lgw_canonical::UsageSource::Provider,
        }
    }

    fn call(raw: &str) -> ContentBlock {
        ContentBlock::ToolUse {
            call_id: "call_1".into(),
            name: "Read".into(),
            namespace: None,
            input: ToolInput {
                kind: InputKind::Json,
                raw: raw.into(),
                value: None,
            },
            item_id: None,
            cache: None,
            ext: None,
        }
    }

    fn header(kind: BlockKind) -> lgw_canonical::BlockHeader {
        lgw_canonical::BlockHeader {
            kind,
            call_id: (kind == BlockKind::ToolUse).then(|| "call_1".into()),
            name: (kind == BlockKind::ToolUse).then(|| "Read".into()),
            namespace: None,
            input_kind: None,
            item_id: None,
            tool: None,
        }
    }

    /// What Ollama answers to Claude Code: reasoning, text, a tool call and `stop`.
    #[test]
    fn a_response_of_another_family_reads_as_messages() {
        let resp = CanonicalResponse {
            id: "req_01ab".into(),
            provider_response_id: Some("chatcmpl-1".into()),
            model: "local-chat".into(),
            deployment: None,
            choices: vec![lgw_canonical::Choice {
                ext: None,
                index: 0,
                output: Message {
                    role: Role::Assistant,
                    content: vec![
                        ContentBlock::Reasoning {
                            text: Some("devo leggere il file".into()),
                            summary: None,
                            opaque: None,
                            ext: None,
                        },
                        ContentBlock::Text {
                            text: "Leggo il file.".into(),
                            citations: None,
                            cache: None,
                            ext: None,
                        },
                        call(r#"{"file_path": "src/main.rs"}"#),
                    ],
                    phase: None,
                },
                stop_reason: StopReason::EndTurn,
            }],
            usage: usage(120, 30, 15),
            warnings: None,
            ext: None,
        };
        assert_eq!(
            render_response(&resp, "req_01ab", "local-chat"),
            json!({
                "id": "msg_01ab", "type": "message", "role": "assistant", "model": "local-chat",
                "content": [
                    {"type": "text", "text": "Leggo il file."},
                    {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"file_path": "src/main.rs"}}
                ],
                "stop_reason": "tool_use", "stop_sequence": null,
                "usage": {"input_tokens": 120, "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 30, "output_tokens": 15}
            })
        );
    }

    #[test]
    fn broken_tool_arguments_become_an_empty_object() {
        for raw in [r#"{"file_path": "src/ma"#, "[1, 2]", ""] {
            assert_eq!(
                render_block(&call(raw)).unwrap()["input"],
                json!({}),
                "{raw}"
            );
        }
        assert_eq!(stop_reason_str(StopReason::ContentFilter), "refusal");
    }

    #[test]
    fn a_stream_of_another_family_reads_as_messages() {
        let mut r = StreamRenderer::new("req_01ab", "local-chat".into());
        let events = [
            StreamEvent::ResponseStart {
                id: "req_01ab".into(),
                model: "local-chat".into(),
                deployment: None,
            },
            StreamEvent::BlockStart {
                choice: None,
                index: 0,
                block: header(BlockKind::Reasoning),
            },
            StreamEvent::ReasoningDelta {
                choice: None,
                index: 0,
                text: "hm".into(),
            },
            StreamEvent::BlockEnd {
                choice: None,
                index: 0,
                block: ContentBlock::Reasoning {
                    text: Some("hm".into()),
                    summary: None,
                    opaque: None,
                    ext: None,
                },
            },
            StreamEvent::BlockStart {
                choice: None,
                index: 1,
                block: header(BlockKind::Text),
            },
            StreamEvent::TextDelta {
                choice: None,
                index: 1,
                text: "Leggo.".into(),
            },
            StreamEvent::Keepalive,
            StreamEvent::BlockEnd {
                choice: None,
                index: 1,
                block: ContentBlock::Text {
                    text: "Leggo.".into(),
                    citations: None,
                    cache: None,
                    ext: None,
                },
            },
            StreamEvent::BlockStart {
                choice: None,
                index: 2,
                block: header(BlockKind::ToolUse),
            },
            StreamEvent::ToolInputDelta {
                choice: None,
                index: 2,
                raw: r#"{"file_path": "#.into(),
            },
            StreamEvent::ToolInputDelta {
                choice: None,
                index: 2,
                raw: r#""a.rs"}"#.into(),
            },
            StreamEvent::BlockEnd {
                choice: None,
                index: 2,
                block: call(r#"{"file_path": "a.rs"}"#),
            },
            StreamEvent::ChoiceEnd {
                choice: None,
                stop_reason: StopReason::EndTurn,
            },
            StreamEvent::ResponseEnd {
                usage: usage(50, 0, 7),
                warnings: None,
            },
        ];
        let out: Vec<(&str, Value)> = events
            .iter()
            .flat_map(|e| r.on_event(e))
            .map(|e| (e.event, e.data))
            .collect();
        let names: Vec<&str> = out.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "message_start",
                "content_block_start",
                "content_block_delta",
                "ping",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
        assert_eq!(out[0].1["message"]["id"], json!("msg_01ab"));
        // The reasoning block is skipped: indexes stay contiguous.
        assert_eq!(out[1].1["index"], json!(0));
        assert_eq!(out[5].1["index"], json!(1));
        assert_eq!(out[5].1["content_block"]["type"], json!("tool_use"));
        // The arguments arrive once, checked.
        assert_eq!(
            out[6].1["delta"],
            json!({"type": "input_json_delta", "partial_json": r#"{"file_path":"a.rs"}"#})
        );
        assert_eq!(out[8].1["delta"]["stop_reason"], json!("tool_use"));
        assert_eq!(out[8].1["usage"]["input_tokens"], json!(50));
        assert_eq!(out[8].1["usage"]["output_tokens"], json!(7));
        // Nothing after the end.
        assert!(r.on_event(&StreamEvent::Keepalive).is_empty());
    }

    #[test]
    fn a_broken_stream_ends_with_an_error_event() {
        let mut r = StreamRenderer::new("req_1", "local-chat".into());
        let error = CanonicalError {
            category: ErrorCategory::ProviderOverloaded,
            retryable: true,
            retry_after: None,
            message: "busy".into(),
            field: None,
            provider: None,
            code: None,
        };
        let out = r.on_event(&StreamEvent::Error { error });
        assert_eq!(out[0].event, "error");
        assert_eq!(out[0].data["error"]["type"], json!("overloaded_error"));
    }
}
