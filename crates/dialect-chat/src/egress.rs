//! Provider side: canonical request out to an OpenAI-compatible server, its response and
//! stream back to canonical.

use std::collections::HashMap;

use lgw_canonical::{
    BlockHeader, BlockKind, CanonicalError, CanonicalRequest, CanonicalResponse, Choice,
    ContentBlock, ErrorCategory, InputKind, Message, OutputFormat, ProviderOrigin, ReasoningEffort,
    ReasoningMode, Role, StreamEvent, ToolChoice, ToolChoiceMode, ToolDefinitionKind, ToolInput,
    ToolNames, Usage, UsageSource, Warning, WarningCode,
};
use serde_json::{Map, Value, json};

use crate::forwarded::{self, Capability};
use crate::ingress::{readable_reasoning, tool_arguments};
use crate::{blocks_to_content, stop_reason, text_block, usage_from_chat, zero_usage};

/// What the target deployment can take, from its capabilities in the snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Target {
    /// Accepts `reasoning_effort`.
    pub reasoning: bool,
    /// Accepts `n > 1`.
    pub supports_n: bool,
    /// Writes the output limit as `max_completion_tokens` (OpenAI, which refuses
    /// `max_tokens` on reasoning models) instead of `max_tokens` (servers that only know
    /// the older name, such as some OpenAI-compatible ones).
    pub max_completion_tokens: bool,
    /// Refuses `reasoning_effort` together with function tools (OpenAI's reasoning models,
    /// which ask for Responses instead): with tools, reasoning is dropped with a warning
    /// (docs/spec/bifrost.md, rule 11).
    pub no_reasoning_with_tools: bool,
    /// Knows no `minimal` effort (xAI starts at `low`): `minimal` becomes `low`.
    pub no_minimal_effort: bool,
    /// Refuses `presence_penalty` and `frequency_penalty` (current Grok models).
    pub no_penalties: bool,
    /// Refuses `stop` on reasoning models (Grok): dropped when the deployment reasons.
    pub no_stop_with_reasoning: bool,
    /// Loses `seed` and `parallel_tool_calls` without a word (Gemini behind Bifrost).
    pub no_seed_or_parallel: bool,
    /// Takes `verbosity` and `prompt_cache_key` (OpenAI). Elsewhere `verbosity` is dropped
    /// with a warning, and the cache key without one, like cache markers: it changes
    /// what is cached, not the answer.
    pub verbosity_and_cache_key: bool,
    /// Takes the readable reasoning of past assistant turns (ADR-0062): the servers of the
    /// OpenAI-compatible adapter, whose models may expect it back. Written only when the
    /// deployment also reasons, under both names in use: DeepSeek, Kimi and llama.cpp read
    /// `reasoning_content`, Ollama only `reasoning`, vLLM either one.
    pub reasoning_history: bool,
    /// Receives the forwarded fields that need the capability `logprobs` (ADR-0058): the
    /// deployment has it and the route carries them, which Bifrost's unified route does not.
    pub logprobs: bool,
}

impl Target {
    fn has(&self, capability: Capability) -> bool {
        match capability {
            Capability::Logprobs => self.logprobs,
        }
    }
}

/// The forwarded fields of `req` the body for `target` carries
/// (docs/spec/inference-api.md#campi-inoltrati), the answer of the SPI `extra_fields`.
pub fn extra_fields(req: &CanonicalRequest, target: Target) -> Vec<&'static str> {
    forwarded::forwarded(req, |c| target.has(c))
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// A request ready to send, with what the translation changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRequest {
    pub body: Value,
    pub warnings: Vec<Warning>,
    /// Free-form tools translated to functions: their calls must be unwrapped back.
    pub tools: ToolNames,
    /// Response fields to copy back, for the forwarded fields the body carries.
    pub returned: Vec<&'static str>,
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

/// True when rule 11 would drop the reasoning of `req` on `target`: reasoning with an
/// effort, at least one tool that is not hosted (hosted ones are removed), and a
/// deployment that refuses the pair. The Bifrost adapter sends such requests to OpenAI's
/// Responses instead (docs/spec/bifrost.md, rule 11).
pub fn drops_reasoning_for_tools(req: &CanonicalRequest, target: Target) -> bool {
    target.reasoning
        && target.no_reasoning_with_tools
        && req
            .reasoning
            .as_ref()
            .is_some_and(|r| r.mode != ReasoningMode::Off && r.effort.is_some())
        && req
            .tools
            .iter()
            .flatten()
            .any(|t| t.kind != ToolDefinitionKind::Hosted)
}

fn effort_str(e: ReasoningEffort, target: Target) -> &'static str {
    match e {
        ReasoningEffort::Minimal if target.no_minimal_effort => "low",
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High | ReasoningEffort::Max => "high",
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Builds the body for `POST /v1/chat/completions`.
pub fn build_request(
    req: &CanonicalRequest,
    upstream_model: &str,
    target: Target,
) -> Result<ProviderRequest, CanonicalError> {
    let mut warnings = Vec::new();
    let mut body = Map::new();
    body.insert("model".into(), json!(upstream_model));
    if req.stream {
        body.insert("stream".into(), json!(true));
        body.insert("stream_options".into(), json!({"include_usage": true}));
    }
    if let Some(p) = req.parallel_tool_calls {
        body.insert("parallel_tool_calls".into(), json!(p));
    }

    if let Some(tools) = &req.tools {
        let mut out = Vec::new();
        for (i, t) in tools.iter().enumerate() {
            let field = format!("tools[{i}]");
            let mut f = Map::new();
            let name = ToolNames::flat(&t.name, t.namespace.as_deref());
            f.insert("name".into(), json!(name));
            match t.kind {
                ToolDefinitionKind::Function => {
                    if let Some(d) = &t.description {
                        f.insert("description".into(), json!(d));
                    }
                    f.insert(
                        "parameters".into(),
                        t.parameters
                            .clone()
                            .unwrap_or(json!({"type": "object", "properties": {}})),
                    );
                    if let Some(s) = t.strict {
                        f.insert("strict".into(), json!(s));
                    }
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
                    f.insert("description".into(), json!(d));
                    f.insert("parameters".into(), json!({"type": "object", "properties": {"input": {"type": "string"}}, "required": ["input"]}));
                    warnings.push(warn(
                        WarningCode::FeatureApproximated,
                        &field,
                        format!(
                            "free-form tool {} translated to a function with one string parameter",
                            t.name
                        ),
                    ));
                }
                // A provider's hosted tool (Codex's web_search, Anthropic's server tools):
                // removed, as its calls are (docs/clients.md#openai-codex-cli).
                ToolDefinitionKind::Hosted => {
                    warnings.push(warn(
                        WarningCode::HostedToolRemoved,
                        &field,
                        format!(
                            "hosted tool {} is not available on this deployment: removed",
                            t.name
                        ),
                    ));
                    continue;
                }
            }
            out.push(json!({"type": "function", "function": f}));
        }
        if !out.is_empty() {
            body.insert("tools".into(), Value::Array(out));
        }
    }
    // Tool options without tools are refused: none are left when all were hosted ones.
    if !body.contains_key("tools") {
        body.remove("parallel_tool_calls");
    }
    // Gemini has no such switch: `true` is what it does anyway, `false` is a lost limit.
    if target.no_seed_or_parallel && body.remove("parallel_tool_calls") == Some(json!(false)) {
        warnings.push(warn(
            WarningCode::ParameterDropped,
            "parallel_tool_calls",
            "this deployment cannot limit the model to one tool call per turn",
        ));
    }
    if let Some(tc) = req
        .tool_choice
        .as_ref()
        .filter(|_| body.contains_key("tools"))
    {
        body.insert(
            "tool_choice".into(),
            match tc {
                ToolChoice::Mode(ToolChoiceMode::Auto) => json!("auto"),
                ToolChoice::Mode(ToolChoiceMode::None) => json!("none"),
                ToolChoice::Mode(ToolChoiceMode::Required) => json!("required"),
                ToolChoice::Tool(t) => {
                    let name = ToolNames::flat(&t.tool, t.namespace.as_deref());
                    json!({"type": "function", "function": {"name": name}})
                }
            },
        );
    }

    let mut messages = Vec::new();
    if let Some(system) = &req.system {
        let text: Vec<&str> = system.iter().map(|b| b.text.as_str()).collect();
        messages.push(json!({"role": "system", "content": text.join("\n\n")}));
    }
    for (i, m) in req.messages.iter().enumerate() {
        match m.role {
            Role::User => {
                messages.push(json!({"role": "user", "content": blocks_to_content(&m.content)}))
            }
            Role::Assistant => {
                let mut msg = Map::new();
                msg.insert("role".into(), json!("assistant"));
                let text: Vec<ContentBlock> = m
                    .content
                    .iter()
                    .filter(|b| matches!(b, ContentBlock::Text { .. }))
                    .cloned()
                    .collect();
                msg.insert("content".into(), blocks_to_content(&text));
                let calls: Vec<Value> = m
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolUse {
                            call_id,
                            name,
                            namespace,
                            input,
                            ..
                        } => Some(json!({
                            "id": call_id, "type": "function",
                            "function": {"name": ToolNames::flat(name, namespace.as_deref()), "arguments": tool_arguments(input)},
                        })),
                        _ => None,
                    })
                    .collect();
                if !calls.is_empty() {
                    msg.insert("tool_calls".into(), Value::Array(calls));
                }
                if target.reasoning_history
                    && target.reasoning
                    && let Some(r) = readable_reasoning(&m.content, false)
                {
                    msg.insert("reasoning".into(), Value::String(r.clone()));
                    msg.insert("reasoning_content".into(), Value::String(r));
                }
                for (j, b) in m.content.iter().enumerate() {
                    if let ContentBlock::Reasoning {
                        opaque: Some(o), ..
                    }
                    | ContentBlock::RedactedReasoning { opaque: o, .. } = b
                    {
                        warnings.push(warn(
                            WarningCode::OpaqueReasoningDropped,
                            &format!("messages[{i}].content[{j}]"),
                            format!("Ragionamento cifrato prodotto da {:?}/{} scartato: il deployment non lo accetta", o.origin.family, o.origin.deployment),
                        ));
                    }
                }
                messages.push(Value::Object(msg));
            }
            Role::Tool => {
                for b in &m.content {
                    if let ContentBlock::ToolResult {
                        call_id, content, ..
                    } = b
                    {
                        let text: String = content
                            .iter()
                            .filter_map(|c| match c {
                                ContentBlock::Text { text, .. } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        messages.push(
                            json!({"role": "tool", "tool_call_id": call_id, "content": text}),
                        );
                    }
                }
            }
        }
    }
    body.insert("messages".into(), Value::Array(messages));

    if let Some(g) = &req.generation {
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                body.insert(k.into(), v);
            }
        };
        let limit = if target.max_completion_tokens {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        put(limit, g.max_output_tokens.map(|v| json!(v)));
        put("temperature", g.temperature.map(|v| json!(v)));
        put("top_p", g.top_p.map(|v| json!(v)));
        put("stop", g.stop.as_ref().map(|v| json!(v)));
        put("seed", g.seed.map(|v| json!(v)));
        put("presence_penalty", g.presence_penalty.map(|v| json!(v)));
        put("frequency_penalty", g.frequency_penalty.map(|v| json!(v)));
        // What the provider refuses (xAI answers 400) or Bifrost loses without a word
        // (Gemini): dropped here, where the client can be told.
        let mut dropped = Vec::new();
        if target.no_penalties {
            dropped.extend(["presence_penalty", "frequency_penalty"]);
        }
        if target.no_stop_with_reasoning && target.reasoning {
            dropped.push("stop");
        }
        if target.no_seed_or_parallel {
            dropped.push("seed");
        }
        for k in dropped {
            if body.remove(k).is_some() {
                warnings.push(warn(
                    WarningCode::ParameterDropped,
                    &format!("generation.{k}"),
                    format!("{k} is not accepted by this deployment"),
                ));
            }
        }
        match g.n {
            Some(n) if n > 1 && !target.supports_n => {
                return Err(unsupported("the deployment does not support n > 1", "n"));
            }
            Some(n) if n > 1 => {
                body.insert("n".into(), json!(n));
            }
            _ => {}
        }
        if g.top_k.is_some() {
            warnings.push(warn(
                WarningCode::ParameterDropped,
                "generation.top_k",
                "top_k is not part of Chat Completions",
            ));
        }
        match &g.verbosity {
            Some(v) if target.verbosity_and_cache_key => {
                body.insert(
                    "verbosity".into(),
                    serde_json::to_value(v).unwrap_or(Value::Null),
                );
            }
            Some(_) => warnings.push(warn(
                WarningCode::ParameterDropped,
                "generation.verbosity",
                "verbosity is not accepted by this deployment",
            )),
            None => {}
        }
        if g.service_tier.is_some() {
            warnings.push(Warning::service_tier_dropped());
        }
    }
    if let Some(key) = req.cache.as_ref().and_then(|c| c.key.as_ref())
        && target.verbosity_and_cache_key
    {
        body.insert("prompt_cache_key".into(), json!(key));
    }
    let drop_for_tools = drops_reasoning_for_tools(req, target);
    if let Some(r) = &req.reasoning {
        match (target.reasoning, r.mode, r.effort) {
            (_, ReasoningMode::Off, _) => {}
            // The pair would be refused (bifrost.md, rule 11).
            (true, _, Some(_)) if drop_for_tools => {
                warnings.push(warn(
                    WarningCode::ParameterDropped,
                    "reasoning",
                    "this deployment does not accept reasoning together with function tools",
                ));
            }
            (true, _, Some(e)) => {
                body.insert("reasoning_effort".into(), json!(effort_str(e, target)));
            }
            _ => warnings.push(warn(
                WarningCode::ParameterDropped,
                "reasoning",
                "reasoning parameters are not accepted by this deployment",
            )),
        }
    }
    if let Some(of) = &req.output_format {
        body.insert(
            "response_format".into(),
            match of {
                OutputFormat::Text => json!({"type": "text"}),
                OutputFormat::JsonObject => json!({"type": "json_object"}),
                OutputFormat::JsonSchema {
                    name,
                    schema,
                    strict,
                } => {
                    let mut js = json!({"name": name, "schema": schema});
                    if let Some(s) = strict {
                        js["strict"] = json!(s);
                    }
                    json!({"type": "json_schema", "json_schema": js})
                }
            },
        );
    }
    let sent = forwarded::forwarded(req, |c| target.has(c));
    let names: Vec<&str> = sent.iter().map(|(name, _)| *name).collect();
    let returned = forwarded::returned(&names);
    for (name, value) in sent {
        body.insert(name.into(), value.clone());
    }
    Ok(ProviderRequest {
        body: Value::Object(body),
        warnings,
        tools: ToolNames::of(req),
        returned,
    })
}

fn tool_use(call_id: &str, name: &str, raw: &str, tools: &ToolNames) -> ContentBlock {
    let value: Option<Value> = serde_json::from_str(raw).ok();
    let unwrapped = tools
        .is_freeform(name)
        .then(|| {
            value
                .as_ref()
                .and_then(|v| v.get("input"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .flatten();
    let input = match unwrapped {
        Some(text) => ToolInput {
            kind: InputKind::Text,
            raw: text,
            value: None,
        },
        None => ToolInput {
            kind: InputKind::Json,
            raw: raw.to_string(),
            value,
        },
    };
    let (name, namespace) = tools.original(name.to_string());
    ContentBlock::ToolUse {
        call_id: call_id.to_string(),
        name,
        namespace,
        input,
        item_id: None,
        cache: None,
        ext: None,
    }
}

fn reasoning_text(v: &Value) -> Option<String> {
    // Ollama uses `reasoning`, vLLM and others `reasoning_content`. Bifrost writes the
    // text of Gemini only in `reasoning_details` (OpenRouter's shape), where for the
    // others it is a third copy: read it only when the two plain fields are missing.
    // Its `reasoning.encrypted` items are not read: Bifrost carries Gemini's signature in
    // the tool call id, which comes back by itself (docs/spec/bifrost.md).
    if let Some(s) = v
        .get("reasoning")
        .or_else(|| v.get("reasoning_content"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return Some(s.to_string());
    }
    let text: String = v
        .get("reasoning_details")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|d| d.get("type").and_then(Value::as_str) == Some("reasoning.text"))
        .filter_map(|d| d.get("text").and_then(Value::as_str))
        .collect();
    (!text.is_empty()).then_some(text)
}

/// Parses a complete response. `model` is the logical model the client asked for;
/// `returned` the response fields of the forwarded fields sent, copied into `Choice.ext`.
pub fn parse_response(
    body: &Value,
    id: String,
    model: String,
    origin: ProviderOrigin,
    tools: &ToolNames,
    returned: &[&str],
) -> Result<CanonicalResponse, CanonicalError> {
    let list = body
        .get("choices")
        .and_then(Value::as_array)
        .ok_or_else(|| CanonicalError {
            category: ErrorCategory::ProviderError,
            retryable: false,
            retry_after: None,
            message: "provider response has no choices".into(),
            field: None,
            provider: None,
            code: None,
        })?;
    let choices = list
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let m = c.get("message").cloned().unwrap_or(Value::Null);
            let mut content = Vec::new();
            if let Some(r) = reasoning_text(&m) {
                content.push(ContentBlock::Reasoning {
                    text: Some(r),
                    summary: None,
                    opaque: None,
                    ext: None,
                });
            }
            if let Some(t) = m
                .get("content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                content.push(text_block(t));
            }
            if let Some(r) = m.get("refusal").and_then(Value::as_str) {
                content.push(ContentBlock::Refusal {
                    text: r.to_string(),
                    ext: None,
                });
            }
            for tc in m
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                content.push(tool_use(
                    tc.get("id").and_then(Value::as_str).unwrap_or_default(),
                    tc.pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    tc.pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    tools,
                ));
            }
            Choice {
                ext: forwarded::choice_ext(c, returned),
                index: c
                    .get("index")
                    .and_then(Value::as_u64)
                    .map_or(i as u32, |n| n as u32),
                output: Message {
                    role: Role::Assistant,
                    content,
                    phase: None,
                },
                stop_reason: stop_reason(
                    c.get("finish_reason")
                        .and_then(Value::as_str)
                        .unwrap_or("stop"),
                ),
            }
        })
        .collect();
    Ok(CanonicalResponse {
        id,
        provider_response_id: body.get("id").and_then(Value::as_str).map(str::to_string),
        model,
        deployment: Some(origin),
        choices,
        usage: body
            .get("usage")
            .filter(|u| !u.is_null())
            .map_or_else(|| zero_usage(UsageSource::Estimated), usage_from_chat),
        warnings: None,
        ext: None,
    })
}

/// Where the `extension` event of a provider chunk goes among the events of its choice
/// (docs/spec/canonical-model.md#extensions): just before the first delta after the last
/// `block_start`, or before the `choice_end`, or last.
fn extension_position(events: &[StreamEvent]) -> usize {
    let from = events
        .iter()
        .rposition(|e| matches!(e, StreamEvent::BlockStart { .. }))
        .map_or(0, |i| i + 1);
    events[from..]
        .iter()
        .position(|e| {
            matches!(
                e,
                StreamEvent::TextDelta { .. }
                    | StreamEvent::ReasoningDelta { .. }
                    | StreamEvent::ToolInputDelta { .. }
                    | StreamEvent::ChoiceEnd { .. }
            )
        })
        .map_or(events.len(), |i| from + i)
}

#[derive(Debug)]
enum Open {
    Text(String),
    Reasoning(String),
    Tool {
        chat_index: u64,
        call_id: String,
        name: String,
        raw: String,
        freeform: bool,
    },
}

#[derive(Debug, Default)]
struct ChoiceState {
    next_index: u32,
    open: Option<(u32, Open)>,
    ended: bool,
}

/// Turns Chat Completions chunks into canonical stream events.
#[derive(Debug)]
pub struct StreamParser {
    id: String,
    model: String,
    origin: ProviderOrigin,
    multi: bool,
    tools: ToolNames,
    /// Response fields of the forwarded fields sent, carried by `extension` events.
    returned: Vec<&'static str>,
    started: bool,
    choices: HashMap<u32, ChoiceState>,
    usage: Option<Usage>,
}

impl StreamParser {
    /// `multi` is true when the request asked for `n > 1`: events then carry `choice`.
    pub fn new(
        id: String,
        model: String,
        origin: ProviderOrigin,
        multi: bool,
        tools: ToolNames,
    ) -> Self {
        Self {
            id,
            model,
            origin,
            multi,
            tools,
            returned: Vec::new(),
            started: false,
            choices: HashMap::new(),
            usage: None,
        }
    }

    /// Copies the response fields `returned` of the forwarded fields sent into `extension`
    /// events.
    pub fn returning(mut self, returned: Vec<&'static str>) -> Self {
        self.returned = returned;
        self
    }

    fn choice_field(&self, c: u32) -> Option<u32> {
        self.multi.then_some(c)
    }

    fn close(&mut self, c: u32, out: &mut Vec<StreamEvent>) {
        let choice = self.choice_field(c);
        let Some(state) = self.choices.get_mut(&c) else {
            return;
        };
        let Some((index, open)) = state.open.take() else {
            return;
        };
        let block = match open {
            Open::Text(text) => text_block(&text),
            Open::Reasoning(text) => ContentBlock::Reasoning {
                text: Some(text),
                summary: None,
                opaque: None,
                ext: None,
            },
            Open::Tool {
                call_id,
                name,
                raw,
                freeform,
                ..
            } => {
                let block = tool_use(&call_id, &name, &raw, &self.tools);
                if freeform && let ContentBlock::ToolUse { input, .. } = &block {
                    // Free-form calls were buffered: their text is only known now.
                    out.push(StreamEvent::ToolInputDelta {
                        choice,
                        index,
                        raw: input.raw.clone(),
                    });
                }
                block
            }
        };
        out.push(StreamEvent::BlockEnd {
            choice,
            index,
            block,
        });
    }

    fn open(&mut self, c: u32, header: BlockHeader, open: Open, out: &mut Vec<StreamEvent>) -> u32 {
        self.close(c, out);
        let choice = self.choice_field(c);
        let state = self.choices.entry(c).or_default();
        let index = state.next_index;
        state.next_index += 1;
        state.open = Some((index, open));
        out.push(StreamEvent::BlockStart {
            choice,
            index,
            block: header,
        });
        index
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

    /// Events for one chunk.
    pub fn on_chunk(&mut self, chunk: &Value) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.started {
            self.started = true;
            out.push(StreamEvent::ResponseStart {
                id: self.id.clone(),
                model: self.model.clone(),
                deployment: Some(self.origin.clone()),
            });
        }
        if let Some(u) = chunk.get("usage").filter(|u| !u.is_null()) {
            self.usage = Some(usage_from_chat(u));
        }
        for ch in chunk
            .get("choices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let c = ch.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
            let choice = self.choice_field(c);
            let start = out.len();
            let delta = ch.get("delta").cloned().unwrap_or(Value::Null);
            if let Some(r) = reasoning_text(&delta) {
                let index = match self.choices.get_mut(&c).and_then(|s| s.open.as_mut()) {
                    Some((i, Open::Reasoning(acc))) => {
                        acc.push_str(&r);
                        *i
                    }
                    _ => self.open(
                        c,
                        Self::header(BlockKind::Reasoning),
                        Open::Reasoning(r.clone()),
                        &mut out,
                    ),
                };
                out.push(StreamEvent::ReasoningDelta {
                    choice,
                    index,
                    text: r,
                });
            }
            if let Some(t) = delta
                .get("content")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let index = match self.choices.get_mut(&c).and_then(|s| s.open.as_mut()) {
                    Some((i, Open::Text(acc))) => {
                        acc.push_str(t);
                        *i
                    }
                    _ => self.open(
                        c,
                        Self::header(BlockKind::Text),
                        Open::Text(t.to_string()),
                        &mut out,
                    ),
                };
                out.push(StreamEvent::TextDelta {
                    choice,
                    index,
                    text: t.to_string(),
                });
            }
            for tc in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let chat_index = tc.get("index").and_then(Value::as_u64).unwrap_or(0);
                let args = tc
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let continuing = matches!(
                    self.choices.get(&c).and_then(|s| s.open.as_ref()),
                    Some((_, Open::Tool { chat_index: k, .. })) if *k == chat_index
                ) && tc.get("id").and_then(Value::as_str).is_none_or(|id| {
                    matches!(self.choices.get(&c).and_then(|s| s.open.as_ref()), Some((_, Open::Tool { call_id, .. })) if call_id == id)
                });
                let (index, freeform) = if continuing {
                    let Some((i, Open::Tool { raw, freeform, .. })) =
                        self.choices.get_mut(&c).and_then(|s| s.open.as_mut())
                    else {
                        unreachable!()
                    };
                    raw.push_str(args);
                    (*i, *freeform)
                } else {
                    let call_id = tc
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = tc
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let freeform = self.tools.is_freeform(&name);
                    let (shown, namespace) = self.tools.original(name.clone());
                    let header = BlockHeader {
                        call_id: Some(call_id.clone()),
                        name: Some(shown),
                        namespace,
                        input_kind: Some(if freeform {
                            InputKind::Text
                        } else {
                            InputKind::Json
                        }),
                        ..Self::header(BlockKind::ToolUse)
                    };
                    let i = self.open(
                        c,
                        header,
                        Open::Tool {
                            chat_index,
                            call_id,
                            name,
                            raw: args.to_string(),
                            freeform,
                        },
                        &mut out,
                    );
                    (i, freeform)
                };
                if !freeform && !args.is_empty() {
                    out.push(StreamEvent::ToolInputDelta {
                        choice,
                        index,
                        raw: args.to_string(),
                    });
                }
            }
            if let Some(f) = ch.get("finish_reason").and_then(Value::as_str) {
                self.close(c, &mut out);
                self.choices.entry(c).or_default().ended = true;
                out.push(StreamEvent::ChoiceEnd {
                    choice,
                    stop_reason: stop_reason(f),
                });
            }
            if let Some(ext) = forwarded::choice_ext(ch, &self.returned) {
                let at = extension_position(&out[start..]) + start;
                out.insert(at, StreamEvent::Extension { choice, ext });
            }
        }
        out
    }

    /// Events at the end of the upstream stream (`[DONE]` or EOF).
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.started {
            out.push(StreamEvent::ResponseStart {
                id: self.id.clone(),
                model: self.model.clone(),
                deployment: Some(self.origin.clone()),
            });
        }
        let mut open: Vec<u32> = self
            .choices
            .iter()
            .filter(|(_, s)| !s.ended)
            .map(|(c, _)| *c)
            .collect();
        open.sort_unstable();
        if !open.is_empty() || self.choices.is_empty() {
            out.push(StreamEvent::Error {
                error: CanonicalError {
                    category: ErrorCategory::ProviderError,
                    retryable: false,
                    retry_after: None,
                    message: "the provider stream ended before finish_reason".into(),
                    field: None,
                    provider: None,
                    code: None,
                },
            });
            return out;
        }
        out.push(StreamEvent::ResponseEnd {
            usage: self
                .usage
                .clone()
                .unwrap_or_else(|| zero_usage(UsageSource::Estimated)),
            warnings: None,
        });
        out
    }
}
