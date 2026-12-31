//! Anthropic Messages dialect.
//!
//! - Provider side (this module): the gateway speaks Messages to Anthropic through Bifrost's
//!   passthrough route (ADR-0018): request out, response and stream in.
//! - Client side ([`ingress`]): requests from Claude Code and the Anthropic SDKs become
//!   canonical, so that keys, routing, policy and metering work on one model. In faithful
//!   mode (ADR-0008) the original body still goes to Anthropic.
//!
//! Mappings: `docs/spec/canonical-mappings.md`.

pub mod ingress;

use lgw_canonical::{
    BlockHeader, BlockKind, CacheMarker, CanonicalError, CanonicalRequest, CanonicalResponse,
    Choice, ContentBlock, ErrorCategory, InputKind, MediaSource, Message, OpaqueReasoning,
    OutputFormat, ProviderFamily, ProviderOrigin, ReasoningMode, Role, StopReason, StreamEvent,
    ToolChoice, ToolChoiceMode, ToolDefinitionKind, ToolInput, ToolNames, Usage, UsageSource,
    Warning, WarningCode,
};
use serde_json::{Map, Value, json};

/// `anthropic-version` sent upstream when the client did not send one.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// What the target deployment can take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// `max_tokens` when the client did not set it (Anthropic requires it).
    pub default_max_tokens: u32,
    /// Accepts `thinking`.
    pub reasoning: bool,
}

/// A request ready to send, with what the translation changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRequest {
    pub body: Value,
    pub warnings: Vec<Warning>,
    pub tools: ToolNames,
}

fn warn(code: WarningCode, field: &str, message: impl Into<String>) -> Warning {
    Warning {
        code,
        message: message.into(),
        field: Some(field.to_string()),
    }
}

fn unsupported(message: impl Into<String>, field: &str) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::UnsupportedFeature,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: Some(field.to_string()),
        provider: None,
        code: None,
    }
}

fn cache_control(c: &Option<CacheMarker>) -> Option<Value> {
    c.as_ref().map(|m| match m.ttl_seconds {
        Some(s) if s >= 3600 => json!({"type": "ephemeral", "ttl": "1h"}),
        _ => json!({"type": "ephemeral"}),
    })
}

fn with_cache(mut v: Value, c: &Option<CacheMarker>) -> Value {
    if let Some(cc) = cache_control(c) {
        v["cache_control"] = cc;
    }
    v
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn source(s: &MediaSource) -> Option<Value> {
    match s {
        MediaSource::Base64 {
            media_type, data, ..
        } => Some(json!({"type": "base64", "media_type": media_type, "data": data})),
        MediaSource::Url { url, .. } => Some(json!({"type": "url", "url": url})),
        MediaSource::File { file_id } => Some(json!({"type": "file", "file_id": file_id})),
        MediaSource::Text { text, media_type } => Some(
            json!({"type": "text", "media_type": media_type.as_deref().unwrap_or("text/plain"), "data": text}),
        ),
    }
}

fn tool_input(input: &ToolInput) -> Value {
    match input.kind {
        InputKind::Json => input
            .value
            .clone()
            .or_else(|| serde_json::from_str(&input.raw).ok())
            .unwrap_or_else(|| json!({})),
        InputKind::Text => json!({"input": input.raw}),
    }
}

/// True if opaque content may go back to this deployment (same family and deployment).
fn same_origin(o: &ProviderOrigin, deployment_id: &str) -> bool {
    o.family == ProviderFamily::Anthropic && o.deployment == deployment_id
}

fn block(
    b: &ContentBlock,
    deployment_id: &str,
    field: &str,
    warnings: &mut Vec<Warning>,
) -> Result<Option<Value>, CanonicalError> {
    Ok(match b {
        ContentBlock::Text { text, cache, .. } => {
            Some(with_cache(json!({"type": "text", "text": text}), cache))
        }
        ContentBlock::Image {
            source: s, cache, ..
        } => source(s).map(|s| with_cache(json!({"type": "image", "source": s}), cache)),
        ContentBlock::Document {
            source: s,
            title,
            cache,
            ..
        } => source(s).map(|s| {
            let mut d = json!({"type": "document", "source": s});
            if let Some(t) = title {
                d["title"] = json!(t);
            }
            with_cache(d, cache)
        }),
        ContentBlock::ToolUse {
            call_id,
            name,
            namespace,
            input,
            cache,
            ..
        } => Some(with_cache(
            json!({"type": "tool_use", "id": call_id, "name": ToolNames::flat(name, namespace.as_deref()), "input": tool_input(input)}),
            cache,
        )),
        ContentBlock::ToolResult {
            call_id,
            content,
            is_error,
            cache,
            ..
        } => {
            let mut parts = Vec::new();
            for (i, c) in content.iter().enumerate() {
                if let Some(v) =
                    block(c, deployment_id, &format!("{field}.content[{i}]"), warnings)?
                {
                    parts.push(v);
                }
            }
            let mut r = json!({"type": "tool_result", "tool_use_id": call_id, "content": parts});
            if *is_error == Some(true) {
                r["is_error"] = json!(true);
            }
            Some(with_cache(r, cache))
        }
        ContentBlock::Reasoning { text, opaque, .. } => match opaque {
            Some(o) if same_origin(&o.origin, deployment_id) && o.signature.is_some() => Some(
                json!({"type": "thinking", "thinking": text.as_deref().unwrap_or(""), "signature": o.signature}),
            ),
            Some(o) => {
                warnings.push(warn(
                    WarningCode::OpaqueReasoningDropped,
                    field,
                    format!("Ragionamento cifrato prodotto da {}/{} scartato: la richiesta va a anthropic/{deployment_id}", family_name(o.origin.family), o.origin.deployment),
                ));
                None
            }
            // Thinking without a signature cannot be sent back: omitted.
            None => None,
        },
        ContentBlock::RedactedReasoning { opaque, .. } => match (
            &opaque.encrypted,
            same_origin(&opaque.origin, deployment_id),
        ) {
            (Some(data), true) => Some(json!({"type": "redacted_thinking", "data": data})),
            _ => {
                warnings.push(warn(
                    WarningCode::OpaqueReasoningDropped,
                    field,
                    "redacted reasoning from another deployment dropped",
                ));
                None
            }
        },
        ContentBlock::HostedToolCall {
            origin, payload, ..
        }
        | ContentBlock::HostedToolResult {
            origin, payload, ..
        } => {
            if origin.family == ProviderFamily::Anthropic {
                Some(payload.clone())
            } else {
                warnings.push(warn(
                    WarningCode::HostedToolRemoved,
                    field,
                    "hosted tool content from another provider removed",
                ));
                None
            }
        }
        ContentBlock::Refusal { text, .. } => Some(json!({"type": "text", "text": text})),
    })
}

fn family_name(f: ProviderFamily) -> String {
    serde_json::to_value(f)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Builds the body for `POST /v1/messages`. `deployment_id` decides which opaque
/// reasoning may be sent back.
pub fn build_request(
    req: &CanonicalRequest,
    upstream_model: &str,
    deployment_id: &str,
    target: Target,
) -> Result<ProviderRequest, CanonicalError> {
    let mut warnings = Vec::new();
    let mut body = Map::new();
    body.insert("model".into(), json!(upstream_model));
    let max = req
        .generation
        .as_ref()
        .and_then(|g| g.max_output_tokens)
        .unwrap_or(target.default_max_tokens);
    body.insert("max_tokens".into(), json!(max));
    if req.stream {
        body.insert("stream".into(), json!(true));
    }

    if let Some(system) = &req.system {
        if system.iter().all(|b| b.cache.is_none()) && system.len() == 1 {
            body.insert("system".into(), json!(system[0].text));
        } else {
            body.insert(
                "system".into(),
                Value::Array(
                    system
                        .iter()
                        .map(|b| with_cache(json!({"type": "text", "text": b.text}), &b.cache))
                        .collect(),
                ),
            );
        }
    }

    if let Some(r) = &req.reasoning {
        match (target.reasoning, r.mode) {
            (_, ReasoningMode::Off) => {}
            (true, ReasoningMode::Budget) => {
                body.insert(
                    "thinking".into(),
                    json!({"type": "enabled", "budget_tokens": r.budget_tokens.unwrap_or(1024)}),
                );
            }
            (true, _) => {
                body.insert("thinking".into(), json!({"type": "adaptive"}));
            }
            (false, _) => warnings.push(warn(
                WarningCode::ParameterDropped,
                "reasoning",
                "reasoning is not enabled on this deployment",
            )),
        }
    }

    if let Some(tools) = &req.tools {
        let mut out = Vec::new();
        for (i, t) in tools.iter().enumerate() {
            let field = format!("tools[{i}]");
            let name = ToolNames::flat(&t.name, t.namespace.as_deref());
            let v = match t.kind {
                ToolDefinitionKind::Function => {
                    let mut v = json!({"name": name, "input_schema": t.parameters.clone().unwrap_or(json!({"type": "object", "properties": {}}))});
                    if let Some(d) = &t.description {
                        v["description"] = json!(d);
                    }
                    if t.strict == Some(true) {
                        v["strict"] = json!(true);
                    }
                    v
                }
                ToolDefinitionKind::Freeform => {
                    let mut d = t.description.clone().unwrap_or_default();
                    if let Some(fmt) = &t.format {
                        d.push_str(&format!(
                            "\n\nIl parametro input deve rispettare questa grammatica {}:\n{}",
                            capitalized(&fmt.syntax),
                            fmt.definition.as_deref().unwrap_or("")
                        ));
                    }
                    warnings.push(warn(
                        WarningCode::FeatureApproximated,
                        &field,
                        format!(
                            "free-form tool {} translated to a tool with one string parameter",
                            t.name
                        ),
                    ));
                    json!({"name": name, "description": d, "input_schema": {"type": "object", "properties": {"input": {"type": "string"}}, "required": ["input"]}})
                }
                ToolDefinitionKind::Hosted => match &t.hosted {
                    Some(h) if h.family.is_none_or(|f| f == ProviderFamily::Anthropic) => {
                        let mut v = h.config.clone().unwrap_or_else(|| json!({}));
                        v["name"] = json!(t.name);
                        v
                    }
                    // Another provider's hosted tool (Codex's web_search): removed, as its
                    // calls are (docs/clients.md#openai-codex-cli).
                    _ => {
                        warnings.push(warn(
                            WarningCode::HostedToolRemoved,
                            &field,
                            format!(
                                "hosted tool {} is not available on Anthropic: removed",
                                t.name
                            ),
                        ));
                        continue;
                    }
                },
            };
            out.push(with_cache(v, &t.cache));
        }
        if !out.is_empty() {
            body.insert("tools".into(), Value::Array(out));
        }
    }
    // A tool choice without tools is refused: none are left when all were hosted elsewhere.
    let has_tools = body.contains_key("tools");
    let disable_parallel = req.parallel_tool_calls == Some(false);
    if has_tools && (req.tool_choice.is_some() || disable_parallel) {
        let mut tc = match req
            .tool_choice
            .as_ref()
            .unwrap_or(&ToolChoice::Mode(ToolChoiceMode::Auto))
        {
            ToolChoice::Mode(ToolChoiceMode::Auto) => json!({"type": "auto"}),
            ToolChoice::Mode(ToolChoiceMode::Required) => json!({"type": "any"}),
            ToolChoice::Mode(ToolChoiceMode::None) => json!({"type": "none"}),
            ToolChoice::Tool(t) => {
                json!({"type": "tool", "name": ToolNames::flat(&t.tool, t.namespace.as_deref())})
            }
        };
        if disable_parallel && tc["type"] != "none" {
            tc["disable_parallel_tool_use"] = json!(true);
        }
        body.insert("tool_choice".into(), tc);
    }

    // Tool results ride in user messages, and roles must alternate: a canonical tool
    // message opens a user message that the next user message joins.
    let mut messages: Vec<Value> = Vec::new();
    for (i, m) in req.messages.iter().enumerate() {
        let mut blocks = Vec::new();
        for (j, b) in m.content.iter().enumerate() {
            if let Some(v) = block(
                b,
                deployment_id,
                &format!("messages[{i}].content[{j}]"),
                &mut warnings,
            )? {
                blocks.push(v);
            }
        }
        let role = if m.role == Role::Assistant {
            "assistant"
        } else {
            "user"
        };
        match messages.last_mut() {
            Some(last) if last["role"] == role && role == "user" => {
                last["content"]
                    .as_array_mut()
                    .expect("content is an array")
                    .extend(blocks);
            }
            _ => messages.push(json!({"role": role, "content": blocks})),
        }
    }
    body.insert("messages".into(), Value::Array(messages));

    if let Some(g) = &req.generation {
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                body.insert(k.into(), v);
            }
        };
        put("temperature", g.temperature.map(|v| json!(v)));
        put("top_p", g.top_p.map(|v| json!(v)));
        put("top_k", g.top_k.map(|v| json!(v)));
        put("stop_sequences", g.stop.as_ref().map(|v| json!(v)));
        if g.n.is_some_and(|n| n > 1) {
            return Err(unsupported("Anthropic does not support n > 1", "n"));
        }
        for (name, set) in [
            ("seed", g.seed.is_some()),
            ("presence_penalty", g.presence_penalty.is_some()),
            ("frequency_penalty", g.frequency_penalty.is_some()),
            ("verbosity", g.verbosity.is_some()),
        ] {
            if set {
                warnings.push(warn(
                    WarningCode::ParameterDropped,
                    &format!("generation.{name}"),
                    format!("{name} is not supported by Anthropic"),
                ));
            }
        }
        if g.service_tier.is_some() {
            warnings.push(Warning::service_tier_dropped());
        }
    }
    // Structured output (docs/spec/canonical-mappings.md#output-strutturato): Anthropic has
    // a schema and nothing else, and always enforces it, so name and strict have no place.
    match &req.output_format {
        None | Some(OutputFormat::Text) => {}
        Some(OutputFormat::JsonSchema { schema, .. }) => {
            body.insert(
                "output_config".into(),
                json!({"format": {"type": "json_schema", "schema": schema}}),
            );
        }
        Some(OutputFormat::JsonObject) => {
            return Err(unsupported(
                "Anthropic has no JSON output without a schema",
                "output_format",
            ));
        }
    }
    Ok(ProviderRequest {
        body: Value::Object(body),
        warnings,
        tools: ToolNames::of(req),
    })
}

/// Canonical stop reason for an Anthropic `stop_reason`.
pub fn stop_reason(s: &str) -> StopReason {
    match s {
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        "tool_use" => StopReason::ToolUse,
        "pause_turn" => StopReason::Pause,
        "refusal" => StopReason::Refusal,
        "model_context_window_exceeded" => StopReason::ContextExceeded,
        _ => StopReason::EndTurn,
    }
}

/// Merges an Anthropic `usage` object into `u` (fields absent in `v` are kept).
pub fn merge_usage(u: &mut Usage, v: &Value) {
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    if let Some(x) = n("input_tokens") {
        u.input_tokens = x;
    }
    if let Some(x) = n("output_tokens") {
        u.output_tokens = x;
    }
    if let Some(x) = n("cache_read_input_tokens").filter(|x| *x > 0) {
        u.cache_read_tokens = Some(x);
    }
    if let Some(x) = n("cache_creation_input_tokens").filter(|x| *x > 0) {
        u.cache_write_tokens = Some(x);
    }
    if let Some(s) = v.get("server_tool_use").and_then(Value::as_object) {
        let units = u.units.get_or_insert_with(Default::default);
        for (k, val) in s {
            if let Some(num) = val.as_number().filter(|n| n.as_u64() != Some(0)) {
                units.insert(k.clone(), num.clone());
            }
        }
        if units.is_empty() {
            u.units = None;
        }
    }
}

fn empty_usage() -> Usage {
    Usage {
        input_tokens: 0,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cache_write_ttl_seconds: None,
        output_tokens: 0,
        reasoning_tokens: None,
        units: None,
        source: UsageSource::Provider,
    }
}

pub(crate) fn to_block(
    v: &Value,
    origin: &ProviderOrigin,
    tools: &ToolNames,
) -> Option<ContentBlock> {
    let s = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Some(match v.get("type")?.as_str()? {
        "text" => ContentBlock::Text {
            text: s("text"),
            citations: v.get("citations").and_then(Value::as_array).cloned(),
            cache: None,
            ext: None,
        },
        "thinking" => ContentBlock::Reasoning {
            text: Some(s("thinking")),
            summary: None,
            opaque: Some(OpaqueReasoning {
                origin: origin.clone(),
                signature: Some(s("signature")),
                encrypted: None,
                item_id: None,
            }),
            ext: None,
        },
        "redacted_thinking" => ContentBlock::RedactedReasoning {
            opaque: OpaqueReasoning {
                origin: origin.clone(),
                signature: None,
                encrypted: Some(s("data")),
                item_id: None,
            },
            ext: None,
        },
        "tool_use" => {
            let input = v.get("input").cloned().unwrap_or(json!({}));
            let name = s("name");
            let text = tools
                .is_freeform(&name)
                .then(|| {
                    input
                        .get("input")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .flatten();
            let (name, namespace) = tools.original(name);
            ContentBlock::ToolUse {
                call_id: s("id"),
                input: match text {
                    Some(t) => ToolInput {
                        kind: InputKind::Text,
                        raw: t,
                        value: None,
                    },
                    None => ToolInput {
                        kind: InputKind::Json,
                        raw: input.to_string(),
                        value: Some(input),
                    },
                },
                name,
                namespace,
                item_id: None,
                cache: None,
                ext: None,
            }
        }
        "server_tool_use" => ContentBlock::HostedToolCall {
            call_id: s("id"),
            tool: s("name"),
            origin: origin.clone(),
            payload: v.clone(),
            ext: None,
        },
        t if t.ends_with("_tool_result") => ContentBlock::HostedToolResult {
            call_id: s("tool_use_id"),
            tool: t.trim_end_matches("_tool_result").to_string(),
            origin: origin.clone(),
            payload: v.clone(),
            ext: None,
        },
        _ => return None,
    })
}

/// Parses a complete response. `model` is the logical model the client asked for.
pub fn parse_response(
    body: &Value,
    id: String,
    model: String,
    origin: ProviderOrigin,
    tools: &ToolNames,
) -> CanonicalResponse {
    let content = body
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| to_block(b, &origin, tools))
        .collect();
    let mut usage = empty_usage();
    if let Some(u) = body.get("usage") {
        merge_usage(&mut usage, u);
    }
    CanonicalResponse {
        id,
        provider_response_id: body.get("id").and_then(Value::as_str).map(str::to_string),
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
            stop_reason: stop_reason(
                body.get("stop_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("end_turn"),
            ),
        }],
        usage,
        warnings: None,
        ext: None,
    }
}

/// Canonical category of an Anthropic error type.
pub fn error_category(kind: &str) -> ErrorCategory {
    match kind {
        "authentication_error" | "permission_error" | "not_found_error" | "api_error" => {
            ErrorCategory::ProviderError
        }
        "invalid_request_error" | "request_too_large" => ErrorCategory::InvalidRequest,
        "rate_limit_error" => ErrorCategory::RateLimited,
        "overloaded_error" => ErrorCategory::ProviderOverloaded,
        "timeout_error" => ErrorCategory::Timeout,
        _ => ErrorCategory::ProviderError,
    }
}

#[derive(Debug)]
struct OpenBlock {
    start: Value,
    text: String,
    signature: String,
    json: String,
}

/// What the event that opens a block already has of its text or of its arguments.
fn opening_delta(index: u32, block: &Value, text: &str) -> Option<StreamEvent> {
    let choice = None;
    let text = text.to_string();
    match block["type"].as_str()? {
        "text" if !text.is_empty() => Some(StreamEvent::TextDelta {
            choice,
            index,
            text,
        }),
        "thinking" if !text.is_empty() => Some(StreamEvent::ReasoningDelta {
            choice,
            index,
            text,
        }),
        "tool_use" | "server_tool_use" => {
            let input = block["input"].as_object().filter(|o| !o.is_empty())?;
            Some(StreamEvent::ToolInputDelta {
                choice,
                index,
                raw: Value::Object(input.clone()).to_string(),
            })
        }
        _ => None,
    }
}

/// Turns Anthropic SSE events (the JSON of each `data:` line) into canonical events.
#[derive(Debug)]
pub struct StreamParser {
    id: String,
    model: String,
    origin: ProviderOrigin,
    tools: ToolNames,
    usage: Usage,
    open: std::collections::HashMap<u32, OpenBlock>,
    started: bool,
    ended: bool,
    relay: bool,
}

impl StreamParser {
    /// A parser for whoever looks at each event before passing on its bytes: everything an
    /// event carries comes out with that event, and not at the end of the block (text in the
    /// event that opens a block, arguments and results of the provider's tools).
    pub fn for_relay(id: String, model: String, origin: ProviderOrigin) -> Self {
        Self {
            relay: true,
            ..Self::new(id, model, origin, ToolNames::default())
        }
    }

    pub fn new(id: String, model: String, origin: ProviderOrigin, tools: ToolNames) -> Self {
        Self {
            id,
            model,
            origin,
            tools,
            usage: empty_usage(),
            open: Default::default(),
            started: false,
            ended: false,
            relay: false,
        }
    }

    /// True once `message_stop` (or an error) was seen.
    pub fn is_done(&self) -> bool {
        self.ended
    }

    fn header(&self, cb: &Value) -> Option<BlockHeader> {
        let s = |k: &str| cb.get(k).and_then(Value::as_str).map(str::to_string);
        let base = |kind| BlockHeader {
            kind,
            call_id: None,
            name: None,
            namespace: None,
            input_kind: None,
            item_id: None,
            tool: None,
        };
        Some(match cb.get("type")?.as_str()? {
            "text" => base(BlockKind::Text),
            "thinking" => base(BlockKind::Reasoning),
            "redacted_thinking" => base(BlockKind::RedactedReasoning),
            "tool_use" => {
                let flat = s("name").unwrap_or_default();
                let freeform = self.tools.is_freeform(&flat);
                let (name, namespace) = self.tools.original(flat);
                BlockHeader {
                    call_id: s("id"),
                    name: Some(name),
                    namespace,
                    input_kind: Some(if freeform {
                        InputKind::Text
                    } else {
                        InputKind::Json
                    }),
                    ..base(BlockKind::ToolUse)
                }
            }
            "server_tool_use" => BlockHeader {
                call_id: s("id"),
                tool: s("name"),
                ..base(BlockKind::HostedToolCall)
            },
            t if t.ends_with("_tool_result") => BlockHeader {
                call_id: s("tool_use_id"),
                tool: Some(t.trim_end_matches("_tool_result").to_string()),
                ..base(BlockKind::HostedToolResult)
            },
            _ => return None,
        })
    }

    /// Events for one SSE event.
    pub fn on_event(&mut self, ev: &Value) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        let idx = || ev.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
        match ev.get("type").and_then(Value::as_str).unwrap_or_default() {
            "message_start" => {
                if let Some(u) = ev.pointer("/message/usage") {
                    merge_usage(&mut self.usage, u);
                }
                self.started = true;
                out.push(StreamEvent::ResponseStart {
                    id: self.id.clone(),
                    model: self.model.clone(),
                    deployment: Some(self.origin.clone()),
                });
            }
            "content_block_start" => {
                let cb = ev.get("content_block").cloned().unwrap_or(Value::Null);
                if let Some(h) = self.header(&cb) {
                    let index = idx();
                    let text = cb
                        .get("text")
                        .or_else(|| cb.get("thinking"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let kind = h.kind;
                    out.push(StreamEvent::BlockStart {
                        choice: None,
                        index,
                        block: h,
                    });
                    if self.relay {
                        if kind == BlockKind::HostedToolResult {
                            // It comes whole here: nothing is left for its end.
                            out.extend(to_block(&cb, &self.origin, &self.tools).map(|block| {
                                StreamEvent::BlockEnd {
                                    choice: None,
                                    index,
                                    block,
                                }
                            }));
                            return out;
                        }
                        out.extend(opening_delta(index, &cb, &text));
                    }
                    self.open.insert(
                        index,
                        OpenBlock {
                            start: cb,
                            text,
                            signature: String::new(),
                            json: String::new(),
                        },
                    );
                }
            }
            "content_block_delta" => {
                let index = idx();
                let Some(b) = self.open.get_mut(&index) else {
                    return out;
                };
                let d = ev.get("delta").cloned().unwrap_or(Value::Null);
                let s = |k: &str| {
                    d.get(k)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                match d.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "text_delta" => {
                        b.text.push_str(&s("text"));
                        out.push(StreamEvent::TextDelta {
                            choice: None,
                            index,
                            text: s("text"),
                        });
                    }
                    "thinking_delta" => {
                        b.text.push_str(&s("thinking"));
                        out.push(StreamEvent::ReasoningDelta {
                            choice: None,
                            index,
                            text: s("thinking"),
                        });
                    }
                    "signature_delta" => {
                        b.signature.push_str(&s("signature"));
                        out.push(StreamEvent::OpaqueDelta {
                            choice: None,
                            index,
                            signature: Some(s("signature")),
                            encrypted: None,
                        });
                    }
                    "input_json_delta" => {
                        b.json.push_str(&s("partial_json"));
                        let is_client_tool = b.start["type"] == "tool_use";
                        let freeform = b
                            .start
                            .get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| self.tools.is_freeform(n));
                        let shown = (is_client_tool && !freeform) || self.relay;
                        if shown && !s("partial_json").is_empty() {
                            out.push(StreamEvent::ToolInputDelta {
                                choice: None,
                                index,
                                raw: s("partial_json"),
                            });
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = idx();
                if let Some(b) = self.open.remove(&index) {
                    let mut full = b.start.clone();
                    match full["type"].as_str().unwrap_or_default() {
                        "text" => full["text"] = json!(b.text),
                        "thinking" => {
                            full["thinking"] = json!(b.text);
                            full["signature"] = json!(b.signature);
                        }
                        "tool_use" | "server_tool_use" if !b.json.is_empty() => {
                            full["input"] = serde_json::from_str(&b.json).unwrap_or(json!({}));
                        }
                        _ => {}
                    }
                    if let Some(mut block) = to_block(&full, &self.origin, &self.tools) {
                        if let ContentBlock::ToolUse { input, .. } = &mut block {
                            if input.kind == InputKind::Text {
                                out.push(StreamEvent::ToolInputDelta {
                                    choice: None,
                                    index,
                                    raw: input.raw.clone(),
                                });
                            } else if !b.json.is_empty() {
                                // Keep the bytes the provider streamed, so raw = sum of deltas.
                                input.raw = b.json;
                            }
                        }
                        out.push(StreamEvent::BlockEnd {
                            choice: None,
                            index,
                            block,
                        });
                    }
                }
            }
            "message_delta" => {
                if let Some(u) = ev.get("usage") {
                    merge_usage(&mut self.usage, u);
                }
                if let Some(s) = ev.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    out.push(StreamEvent::ChoiceEnd {
                        choice: None,
                        stop_reason: stop_reason(s),
                    });
                }
            }
            "message_stop" => {
                self.ended = true;
                out.push(StreamEvent::ResponseEnd {
                    usage: self.usage.clone(),
                    warnings: None,
                });
            }
            "ping" => out.push(StreamEvent::Keepalive),
            "error" => {
                self.ended = true;
                let kind = ev
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let category = error_category(kind);
                out.push(StreamEvent::Error {
                    error: CanonicalError {
                        category,
                        retryable: matches!(
                            category,
                            ErrorCategory::RateLimited
                                | ErrorCategory::ProviderOverloaded
                                | ErrorCategory::Timeout
                        ),
                        retry_after: None,
                        message: ev
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("provider error")
                            .to_string(),
                        field: None,
                        code: None,
                        provider: Some(Box::new(lgw_canonical::ProviderErrorDetail {
                            family: Some(ProviderFamily::Anthropic),
                            http_status: None,
                            code: Some(kind.to_string()),
                            body: Some(ev.clone()),
                        })),
                    },
                });
            }
            _ => {}
        }
        out
    }

    /// Events when the upstream connection closes.
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        if self.ended {
            return vec![];
        }
        self.ended = true;
        let mut out = vec![];
        if !self.started {
            out.push(StreamEvent::ResponseStart {
                id: self.id.clone(),
                model: self.model.clone(),
                deployment: Some(self.origin.clone()),
            });
        }
        out.push(StreamEvent::Error {
            error: CanonicalError {
                category: ErrorCategory::ProviderError,
                retryable: false,
                retry_after: None,
                message: "the provider stream ended before message_stop".into(),
                field: None,
                provider: None,
                code: None,
            },
        });
        out
    }
}
