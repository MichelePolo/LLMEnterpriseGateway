//! Provider side: a canonical request out to OpenAI's Responses, its response and stream
//! back to canonical.
//!
//! Used when a translated request needs Responses: OpenAI refuses reasoning together with
//! function tools on Chat Completions (docs/spec/bifrost.md, rule 11). The gateway stays
//! stateless: `store: false`, the whole history in `input` at every turn, no item ids
//! (they would point at stored items) and no encrypted reasoning (the client of a
//! translated response never sees it, so it could not send it back).
//! Mappings: docs/spec/canonical-mappings.md#responses-verso-openai.

use std::collections::HashSet;

use lgw_canonical::{
    BlockHeader, BlockKind, CanonicalError, CanonicalRequest, CanonicalResponse, Choice,
    ContentBlock, ErrorCategory, InputKind, MediaSource, Message, OpaqueReasoning, OutputFormat,
    ProviderOrigin, ReasoningEffort, ReasoningMode, Role, StreamEvent, ToolChoice, ToolChoiceMode,
    ToolDefinitionKind, ToolInput, ToolKind, UsageSource, Warning, WarningCode,
};
use serde_json::{Map, Value, json};

use crate::observe::{stop_reason, usage};

/// What the target deployment can take, from its capabilities in the snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Target {
    /// Accepts `reasoning`.
    pub reasoning: bool,
}

/// A request ready to send, with what the translation changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRequest {
    pub body: Value,
    pub warnings: Vec<Warning>,
}

fn warn(code: WarningCode, field: &str, message: impl Into<String>) -> Warning {
    Warning {
        code,
        message: message.into(),
        field: Some(field.to_string()),
    }
}

fn effort_str(e: ReasoningEffort) -> &'static str {
    match e {
        ReasoningEffort::Minimal => "minimal",
        ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High | ReasoningEffort::Max => "high",
    }
}

/// A canonical enum as its JSON string (`Level`, `ReasoningSummary`).
fn wire<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

fn data_url(media_type: &str, data: &str) -> String {
    if data.starts_with("data:") {
        data.to_string()
    } else {
        format!("data:{media_type};base64,{data}")
    }
}

/// An input content part, or `None` for blocks Responses has no input form for.
fn input_part(b: &ContentBlock) -> Option<Value> {
    match b {
        ContentBlock::Text { text, .. } => Some(json!({"type": "input_text", "text": text})),
        ContentBlock::Image { source, .. } => {
            let mut p = json!({"type": "input_image"});
            let detail = match source {
                MediaSource::Url { url, detail } => {
                    p["image_url"] = json!(url);
                    detail
                }
                MediaSource::Base64 {
                    media_type,
                    data,
                    detail,
                } => {
                    p["image_url"] = json!(data_url(media_type, data));
                    detail
                }
                MediaSource::File { file_id } => {
                    p["file_id"] = json!(file_id);
                    &None
                }
                MediaSource::Text { .. } => return None,
            };
            p["detail"] = json!(detail.as_deref().unwrap_or("auto"));
            Some(p)
        }
        ContentBlock::Document { source, title, .. } => {
            let mut p = json!({"type": "input_file"});
            match source {
                MediaSource::Url { url, .. } => p["file_url"] = json!(url),
                MediaSource::Base64 {
                    media_type, data, ..
                } => p["file_data"] = json!(data_url(media_type, data)),
                MediaSource::File { file_id } => p["file_id"] = json!(file_id),
                // A plain-text document is text for the model.
                MediaSource::Text { text, .. } => {
                    return Some(json!({"type": "input_text", "text": text}));
                }
            }
            if let Some(t) = title {
                p["filename"] = json!(t);
            }
            Some(p)
        }
        _ => None,
    }
}

/// Output of a tool call: plain text when it is only text, content parts otherwise.
fn tool_output(content: &[ContentBlock]) -> Value {
    if content
        .iter()
        .all(|c| matches!(c, ContentBlock::Text { .. }))
    {
        let text: Vec<&str> = content
            .iter()
            .filter_map(|c| match c {
                ContentBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        json!(text.join("\n"))
    } else {
        Value::Array(content.iter().filter_map(input_part).collect())
    }
}

/// `input` items of the history, with warnings for what is left out.
fn input(req: &CanonicalRequest, warnings: &mut Vec<Warning>) -> Vec<Value> {
    let mut items = Vec::new();
    for (i, m) in req.messages.iter().enumerate() {
        match m.role {
            Role::User => {
                let parts: Vec<Value> = m.content.iter().filter_map(input_part).collect();
                if !parts.is_empty() {
                    items.push(json!({"type": "message", "role": "user", "content": parts}));
                }
            }
            Role::Assistant => {
                // Text and refusals in a row form one message item, as Codex sends them.
                let mut parts: Vec<Value> = Vec::new();
                let flush = |parts: &mut Vec<Value>, items: &mut Vec<Value>| {
                    if !parts.is_empty() {
                        items.push(json!({"type": "message", "role": "assistant", "content": std::mem::take(parts)}));
                    }
                };
                for (j, b) in m.content.iter().enumerate() {
                    match b {
                        ContentBlock::Text { text, .. } => parts
                            .push(json!({"type": "output_text", "text": text, "annotations": []})),
                        ContentBlock::Refusal { text, .. } => {
                            parts.push(json!({"type": "refusal", "refusal": text}))
                        }
                        ContentBlock::ToolUse {
                            call_id,
                            name,
                            namespace,
                            input,
                            ..
                        } => {
                            flush(&mut parts, &mut items);
                            let mut call = match input.kind {
                                InputKind::Json => json!({
                                    "type": "function_call", "call_id": call_id, "name": name,
                                    "arguments": input.raw,
                                }),
                                InputKind::Text => json!({
                                    "type": "custom_tool_call", "call_id": call_id, "name": name,
                                    "input": input.raw,
                                }),
                            };
                            if let Some(ns) = namespace {
                                call["namespace"] = json!(ns);
                            }
                            items.push(call);
                        }
                        ContentBlock::Reasoning {
                            opaque: Some(o), ..
                        }
                        | ContentBlock::RedactedReasoning { opaque: o, .. } => {
                            warnings.push(warn(
                                WarningCode::OpaqueReasoningDropped,
                                &format!("messages[{i}].content[{j}]"),
                                format!(
                                    "Ragionamento cifrato prodotto da {:?}/{} scartato: il deployment non lo accetta",
                                    o.origin.family, o.origin.deployment
                                ),
                            ));
                        }
                        // Readable reasoning and hosted tool calls stay out of the history,
                        // as towards Chat Completions.
                        _ => {}
                    }
                }
                flush(&mut parts, &mut items);
            }
            Role::Tool => {
                for b in &m.content {
                    if let ContentBlock::ToolResult {
                        call_id,
                        tool_kind,
                        content,
                        ..
                    } = b
                    {
                        let kind = if *tool_kind == Some(ToolKind::Freeform) {
                            "custom_tool_call_output"
                        } else {
                            "function_call_output"
                        };
                        items.push(json!({"type": kind, "call_id": call_id, "output": tool_output(content)}));
                    }
                }
            }
        }
    }
    items
}

/// Builds the body for `POST /v1/responses`.
pub fn build_request(
    req: &CanonicalRequest,
    upstream_model: &str,
    target: Target,
) -> Result<ProviderRequest, CanonicalError> {
    let mut warnings = Vec::new();
    let mut body = Map::new();
    body.insert("model".into(), json!(upstream_model));
    body.insert("store".into(), json!(false));
    if req.stream {
        body.insert("stream".into(), json!(true));
    }
    if let Some(system) = &req.system {
        let text: Vec<&str> = system.iter().map(|b| b.text.as_str()).collect();
        body.insert("instructions".into(), json!(text.join("\n\n")));
    }
    body.insert("input".into(), Value::Array(input(req, &mut warnings)));

    let mut freeform = HashSet::new();
    if let Some(tools) = &req.tools {
        let mut out: Vec<Value> = Vec::new();
        // OpenAI refuses deferred tools without its own tool search: the one of another
        // family is removed with the hosted tools, so they are loaded up front instead.
        let tool_search = tools.iter().any(|t| {
            t.hosted.as_ref().is_some_and(|h| {
                h.family == Some(lgw_canonical::ProviderFamily::Openai) && h.tool == "tool_search"
            })
        });
        let mut loaded_up_front = 0;
        for (i, t) in tools.iter().enumerate() {
            let mut tool = match t.kind {
                ToolDefinitionKind::Function => json!({
                    "type": "function",
                    "name": t.name,
                    "parameters": t.parameters.clone().unwrap_or(json!({"type": "object", "properties": {}})),
                    // Responses takes a missing `strict` as true and then refuses schemas
                    // that are not strict, as most clients write them.
                    "strict": t.strict.unwrap_or(false),
                }),
                ToolDefinitionKind::Freeform => {
                    freeform.insert(t.name.clone());
                    let mut c = json!({"type": "custom", "name": t.name});
                    if let Some(f) = &t.format {
                        c["format"] = json!({"type": "grammar", "syntax": f.syntax, "definition": f.definition});
                    }
                    c
                }
                ToolDefinitionKind::Hosted => match &t.hosted {
                    // OpenAI's own hosted tools go as the client declared them.
                    Some(h) if h.family == Some(lgw_canonical::ProviderFamily::Openai) => {
                        h.config.clone().unwrap_or(json!({"type": h.tool}))
                    }
                    _ => {
                        warnings.push(warn(
                            WarningCode::HostedToolRemoved,
                            &format!("tools[{i}]"),
                            format!(
                                "hosted tool {} is not available on this deployment: removed",
                                t.name
                            ),
                        ));
                        continue;
                    }
                },
            };
            if t.kind != ToolDefinitionKind::Hosted {
                if let Some(d) = &t.description {
                    tool["description"] = json!(d);
                }
                if t.defer_loading == Some(true) {
                    if tool_search {
                        tool["defer_loading"] = json!(true);
                    } else {
                        loaded_up_front += 1;
                    }
                }
            }
            match &t.namespace {
                Some(ns) => {
                    let group = out.iter_mut().find(|g| {
                        g["type"] == "namespace" && g["name"].as_str() == Some(ns.as_str())
                    });
                    match group.and_then(|g| g["tools"].as_array_mut()) {
                        Some(inner) => inner.push(tool),
                        None => out.push(json!({"type": "namespace", "name": ns, "tools": [tool]})),
                    }
                }
                None => out.push(tool),
            }
        }
        if loaded_up_front > 0 {
            warnings.push(warn(
                WarningCode::FeatureApproximated,
                "tools",
                format!(
                    "deferred tools loaded up front ({loaded_up_front}): tool search is not available on this deployment"
                ),
            ));
        }
        if !out.is_empty() {
            body.insert("tools".into(), Value::Array(out));
        }
    }
    // Tool options without tools are refused: none are left when all were hosted ones.
    if body.contains_key("tools") {
        if let Some(p) = req.parallel_tool_calls {
            body.insert("parallel_tool_calls".into(), json!(p));
        }
        if let Some(tc) = &req.tool_choice {
            body.insert(
                "tool_choice".into(),
                match tc {
                    ToolChoice::Mode(ToolChoiceMode::Auto) => json!("auto"),
                    ToolChoice::Mode(ToolChoiceMode::None) => json!("none"),
                    ToolChoice::Mode(ToolChoiceMode::Required) => json!("required"),
                    ToolChoice::Tool(t) => {
                        let custom = freeform.contains(&t.tool);
                        let kind = if custom { "custom" } else { "function" };
                        let mut choice = json!({"type": kind, "name": t.tool});
                        if let Some(ns) = &t.namespace {
                            choice["namespace"] = json!(ns);
                        }
                        choice
                    }
                },
            );
        }
    }

    let reasoning = match &req.reasoning {
        Some(r) => match (target.reasoning, r.mode, r.effort) {
            (_, ReasoningMode::Off, _) => false,
            (true, _, Some(e)) => {
                let mut v = json!({"effort": effort_str(e)});
                if let Some(s) = &r.summary {
                    v["summary"] = wire(s);
                }
                body.insert("reasoning".into(), v);
                true
            }
            _ => {
                warnings.push(warn(
                    WarningCode::ParameterDropped,
                    "reasoning",
                    "reasoning parameters are not accepted by this deployment",
                ));
                false
            }
        },
        None => false,
    };

    if let Some(g) = &req.generation {
        if let Some(n) = g.max_output_tokens {
            body.insert("max_output_tokens".into(), json!(n));
        }
        // OpenAI's reasoning models refuse sampling parameters.
        for (name, v) in [("temperature", g.temperature), ("top_p", g.top_p)] {
            match v {
                Some(_) if reasoning => warnings.push(warn(
                    WarningCode::ParameterDropped,
                    &format!("generation.{name}"),
                    format!("{name} is not accepted together with reasoning"),
                )),
                Some(v) => {
                    body.insert(name.into(), json!(v));
                }
                None => {}
            }
        }
        let absent = [
            ("top_k", g.top_k.is_some()),
            ("stop", g.stop.is_some()),
            ("seed", g.seed.is_some()),
            ("presence_penalty", g.presence_penalty.is_some()),
            ("frequency_penalty", g.frequency_penalty.is_some()),
        ];
        for (name, _) in absent.iter().filter(|(_, set)| *set) {
            warnings.push(warn(
                WarningCode::ParameterDropped,
                &format!("generation.{name}"),
                format!("{name} is not part of Responses"),
            ));
        }
        if g.service_tier.is_some() {
            warnings.push(Warning::service_tier_dropped());
        }
        if g.n.is_some_and(|n| n > 1) {
            return Err(CanonicalError {
                category: ErrorCategory::UnsupportedFeature,
                retryable: false,
                retry_after: None,
                message: "Responses does not support n > 1".into(),
                field: Some("n".into()),
                provider: None,
                code: None,
            });
        }
        if let Some(v) = &g.verbosity {
            body.insert("text".into(), json!({"verbosity": wire(v)}));
        }
    }
    if let Some(of) = &req.output_format {
        let format = match of {
            OutputFormat::Text => json!({"type": "text"}),
            OutputFormat::JsonObject => json!({"type": "json_object"}),
            OutputFormat::JsonSchema {
                name,
                schema,
                strict,
            } => {
                let mut f = json!({"type": "json_schema", "name": name, "schema": schema});
                if let Some(s) = strict {
                    f["strict"] = json!(s);
                }
                f
            }
        };
        if let Some(text) = body
            .entry("text")
            .or_insert_with(|| json!({}))
            .as_object_mut()
        {
            text.insert("format".into(), format);
        }
    }
    if let Some(key) = req.cache.as_ref().and_then(|c| c.key.as_ref()) {
        body.insert("prompt_cache_key".into(), json!(key));
    }
    Ok(ProviderRequest {
        body: Value::Object(body),
        warnings,
    })
}

/// A provider error from a Responses `error` object (`code`, `message`).
fn error_of(e: Option<&Value>) -> CanonicalError {
    let code = e.and_then(|e| e.get("code")).and_then(Value::as_str);
    let category = match code {
        Some("context_length_exceeded") => ErrorCategory::ContextExceeded,
        Some("rate_limit_exceeded") => ErrorCategory::RateLimited,
        Some("server_is_overloaded") => ErrorCategory::ProviderOverloaded,
        Some("invalid_prompt") => ErrorCategory::InvalidRequest,
        _ => ErrorCategory::ProviderError,
    };
    CanonicalError {
        category,
        retryable: false,
        retry_after: None,
        message: e
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("the response failed")
            .to_string(),
        field: None,
        provider: None,
        code: None,
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Canonical blocks of one output item; hosted tool calls and unknown items are left out.
pub(crate) fn blocks(item: &Value, origin: &ProviderOrigin) -> Vec<ContentBlock> {
    let s = |k: &str| item.get(k).and_then(Value::as_str).map(str::to_string);
    let tool = |kind: InputKind, raw: String| ContentBlock::ToolUse {
        call_id: s("call_id").unwrap_or_default(),
        name: s("name").unwrap_or_default(),
        namespace: s("namespace"),
        input: ToolInput {
            value: (kind == InputKind::Json)
                .then(|| serde_json::from_str(&raw).ok())
                .flatten(),
            kind,
            raw,
        },
        item_id: s("id"),
        cache: None,
        ext: None,
    };
    match item.get("type").and_then(Value::as_str) {
        Some("message") => item
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| match p.get("type").and_then(Value::as_str) {
                Some("output_text") => Some(ContentBlock::Text {
                    text: p
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    citations: p
                        .get("annotations")
                        .and_then(Value::as_array)
                        .filter(|a| !a.is_empty())
                        .cloned(),
                    cache: None,
                    ext: None,
                }),
                Some("refusal") => Some(ContentBlock::Refusal {
                    text: p
                        .get("refusal")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    ext: None,
                }),
                _ => None,
            })
            .collect(),
        Some("function_call") => vec![tool(InputKind::Json, s("arguments").unwrap_or_default())],
        Some("custom_tool_call") => vec![tool(InputKind::Text, s("input").unwrap_or_default())],
        Some("reasoning") => {
            let summary = texts(item.get("summary"));
            let text = texts(item.get("content")).join("");
            let encrypted = s("encrypted_content");
            if summary.is_empty() && text.is_empty() && encrypted.is_none() {
                return vec![];
            }
            vec![ContentBlock::Reasoning {
                text: (!text.is_empty()).then_some(text),
                summary: (!summary.is_empty()).then_some(summary),
                opaque: encrypted.map(|e| OpaqueReasoning {
                    origin: origin.clone(),
                    signature: None,
                    encrypted: Some(e),
                    item_id: s("id"),
                }),
                ext: None,
            }]
        }
        _ => vec![],
    }
}

/// Parses a complete response. `model` is the logical model the client asked for.
pub fn parse_response(
    body: &Value,
    id: String,
    model: String,
    origin: ProviderOrigin,
) -> Result<CanonicalResponse, CanonicalError> {
    if body.get("status").and_then(Value::as_str) == Some("failed") {
        return Err(error_of(body.get("error")));
    }
    let content = body
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|item| blocks(item, &origin))
        .collect();
    let mut u = usage(body.get("usage"));
    if body.get("usage").is_none_or(Value::is_null) {
        u.source = UsageSource::Estimated;
    }
    Ok(CanonicalResponse {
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
            stop_reason: stop_reason(body),
        }],
        usage: u,
        warnings: None,
        ext: None,
    })
}

/// The block being streamed, keyed by its item and content part.
#[derive(Debug)]
enum Open {
    Text(String),
    Refusal(String),
    Reasoning {
        text: String,
        summary: Vec<String>,
    },
    Tool {
        call_id: String,
        name: String,
        namespace: Option<String>,
        item_id: Option<String>,
        kind: InputKind,
        raw: String,
    },
}

#[derive(Debug)]
struct OpenBlock {
    index: u32,
    output_index: u64,
    content_index: u64,
    open: Open,
}

/// Turns Responses SSE events into canonical stream events.
#[derive(Debug)]
pub struct StreamParser {
    id: String,
    model: String,
    origin: ProviderOrigin,
    started: bool,
    done: bool,
    next_index: u32,
    open: Option<OpenBlock>,
    /// Output items that produced at least one block, so their `done` adds nothing.
    seen: HashSet<u64>,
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

impl StreamParser {
    pub fn new(id: String, model: String, origin: ProviderOrigin) -> Self {
        Self {
            id,
            model,
            origin,
            started: false,
            done: false,
            next_index: 0,
            open: None,
            seen: HashSet::new(),
        }
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    fn start(&mut self, out: &mut Vec<StreamEvent>) {
        if !self.started {
            self.started = true;
            out.push(StreamEvent::ResponseStart {
                id: self.id.clone(),
                model: self.model.clone(),
                deployment: Some(self.origin.clone()),
            });
        }
    }

    fn close(&mut self, out: &mut Vec<StreamEvent>) {
        let Some(b) = self.open.take() else {
            return;
        };
        let block = match b.open {
            Open::Text(text) => ContentBlock::Text {
                text,
                citations: None,
                cache: None,
                ext: None,
            },
            Open::Refusal(text) => ContentBlock::Refusal { text, ext: None },
            Open::Reasoning { text, summary } => ContentBlock::Reasoning {
                text: (!text.is_empty()).then_some(text),
                summary: (!summary.is_empty()).then_some(summary),
                opaque: None,
                ext: None,
            },
            Open::Tool {
                call_id,
                name,
                namespace,
                item_id,
                kind,
                raw,
            } => ContentBlock::ToolUse {
                call_id,
                name,
                namespace,
                input: ToolInput {
                    value: (kind == InputKind::Json)
                        .then(|| serde_json::from_str(&raw).ok())
                        .flatten(),
                    kind,
                    raw,
                },
                item_id,
                cache: None,
                ext: None,
            },
        };
        out.push(StreamEvent::BlockEnd {
            choice: None,
            index: b.index,
            block,
        });
    }

    fn open(
        &mut self,
        block: BlockHeader,
        output_index: u64,
        content_index: u64,
        open: Open,
        out: &mut Vec<StreamEvent>,
    ) -> u32 {
        self.close(out);
        let index = self.next_index;
        self.next_index += 1;
        self.seen.insert(output_index);
        self.open = Some(OpenBlock {
            index,
            output_index,
            content_index,
            open,
        });
        out.push(StreamEvent::BlockStart {
            choice: None,
            index,
            block,
        });
        index
    }

    /// The open block if it belongs to this item and part.
    fn current(&mut self, output_index: u64, content_index: u64) -> Option<&mut OpenBlock> {
        self.open
            .as_mut()
            .filter(|b| b.output_index == output_index && b.content_index == content_index)
    }

    /// A whole item that arrived without deltas: its blocks with one delta each.
    fn whole(&mut self, item: &Value, output_index: u64, out: &mut Vec<StreamEvent>) {
        for block in blocks(item, &self.origin) {
            let (head, delta): (BlockHeader, Option<StreamEvent>) = match &block {
                ContentBlock::Text { text, .. } | ContentBlock::Refusal { text, .. } => (
                    header(if matches!(block, ContentBlock::Text { .. }) {
                        BlockKind::Text
                    } else {
                        BlockKind::Refusal
                    }),
                    Some(StreamEvent::TextDelta {
                        choice: None,
                        index: self.next_index,
                        text: text.clone(),
                    }),
                ),
                ContentBlock::ToolUse {
                    call_id,
                    name,
                    namespace,
                    input,
                    item_id,
                    ..
                } => (
                    BlockHeader {
                        call_id: Some(call_id.clone()),
                        name: Some(name.clone()),
                        namespace: namespace.clone(),
                        input_kind: Some(input.kind),
                        item_id: item_id.clone(),
                        ..header(BlockKind::ToolUse)
                    },
                    Some(StreamEvent::ToolInputDelta {
                        choice: None,
                        index: self.next_index,
                        raw: input.raw.clone(),
                    }),
                ),
                ContentBlock::Reasoning { text, .. } => (
                    header(BlockKind::Reasoning),
                    text.clone().map(|text| StreamEvent::ReasoningDelta {
                        choice: None,
                        index: self.next_index,
                        text,
                    }),
                ),
                _ => continue,
            };
            self.close(out);
            let index = self.next_index;
            self.next_index += 1;
            self.seen.insert(output_index);
            out.push(StreamEvent::BlockStart {
                choice: None,
                index,
                block: head,
            });
            out.extend(delta);
            out.push(StreamEvent::BlockEnd {
                choice: None,
                index,
                block,
            });
        }
    }

    /// Events for one SSE event's JSON data.
    pub fn on_event(&mut self, ev: &Value) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.done {
            return out;
        }
        self.start(&mut out);
        let n = |k: &str| ev.get(k).and_then(Value::as_u64).unwrap_or(0);
        let (output_index, content_index) = (n("output_index"), n("content_index"));
        let delta = ev
            .get("delta")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match ev.get("type").and_then(Value::as_str).unwrap_or_default() {
            "response.output_item.added" => {
                let item = ev.get("item").unwrap_or(&Value::Null);
                let kind = match item.get("type").and_then(Value::as_str) {
                    Some("function_call") => InputKind::Json,
                    Some("custom_tool_call") => InputKind::Text,
                    _ => return out,
                };
                let s = |k: &str| item.get(k).and_then(Value::as_str).map(str::to_string);
                let head = BlockHeader {
                    call_id: s("call_id"),
                    name: s("name"),
                    namespace: s("namespace"),
                    input_kind: Some(kind),
                    item_id: s("id"),
                    ..header(BlockKind::ToolUse)
                };
                let open = Open::Tool {
                    call_id: s("call_id").unwrap_or_default(),
                    name: s("name").unwrap_or_default(),
                    namespace: s("namespace"),
                    item_id: s("id"),
                    kind,
                    raw: String::new(),
                };
                self.open(head, output_index, 0, open, &mut out);
            }
            t @ ("response.output_text.delta" | "response.refusal.delta") => {
                let refusal = t == "response.refusal.delta";
                let index = match self.current(output_index, content_index) {
                    Some(OpenBlock {
                        index,
                        open: Open::Text(acc) | Open::Refusal(acc),
                        ..
                    }) => {
                        acc.push_str(&delta);
                        *index
                    }
                    _ => {
                        let (kind, open) = if refusal {
                            (BlockKind::Refusal, Open::Refusal(delta.clone()))
                        } else {
                            (BlockKind::Text, Open::Text(delta.clone()))
                        };
                        self.open(header(kind), output_index, content_index, open, &mut out)
                    }
                };
                out.push(StreamEvent::TextDelta {
                    choice: None,
                    index,
                    text: delta,
                });
            }
            "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
                if let Some(OpenBlock {
                    index,
                    open: Open::Tool { raw, .. },
                    ..
                }) = self.current(output_index, 0)
                {
                    raw.push_str(&delta);
                    let index = *index;
                    out.push(StreamEvent::ToolInputDelta {
                        choice: None,
                        index,
                        raw: delta,
                    });
                }
            }
            t @ ("response.reasoning_text.delta" | "response.reasoning_summary_text.delta") => {
                let summary_index = n("summary_index") as usize;
                let index = match self
                    .open
                    .as_mut()
                    .filter(|b| b.output_index == output_index)
                {
                    Some(OpenBlock {
                        index,
                        open: Open::Reasoning { .. },
                        ..
                    }) => *index,
                    _ => self.open(
                        header(BlockKind::Reasoning),
                        output_index,
                        0,
                        Open::Reasoning {
                            text: String::new(),
                            summary: vec![],
                        },
                        &mut out,
                    ),
                };
                if let Some(OpenBlock {
                    open: Open::Reasoning { text, summary },
                    ..
                }) = self.open.as_mut()
                {
                    if t == "response.reasoning_text.delta" {
                        text.push_str(&delta);
                        out.push(StreamEvent::ReasoningDelta {
                            choice: None,
                            index,
                            text: delta,
                        });
                    } else {
                        if summary.len() <= summary_index {
                            summary.resize(summary_index + 1, String::new());
                        }
                        summary[summary_index].push_str(&delta);
                        out.push(StreamEvent::ReasoningSummaryDelta {
                            choice: None,
                            index,
                            summary_index: summary_index as u32,
                            text: delta,
                        });
                    }
                }
            }
            "response.output_item.done" => {
                let item = ev.get("item").unwrap_or(&Value::Null);
                if let Some(OpenBlock {
                    index,
                    open: Open::Tool { raw, kind, .. },
                    ..
                }) = self.current(output_index, 0)
                {
                    // Arguments that came only with the finished item.
                    let full = item
                        .get(if *kind == InputKind::Json {
                            "arguments"
                        } else {
                            "input"
                        })
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if raw.is_empty() && !full.is_empty() {
                        *raw = full.to_string();
                        let index = *index;
                        out.push(StreamEvent::ToolInputDelta {
                            choice: None,
                            index,
                            raw: full.to_string(),
                        });
                    }
                }
                if self
                    .open
                    .as_ref()
                    .is_some_and(|b| b.output_index == output_index)
                {
                    self.close(&mut out);
                } else if !self.seen.contains(&output_index) {
                    self.whole(item, output_index, &mut out);
                }
            }
            "response.completed" | "response.incomplete" => {
                self.close(&mut out);
                self.done = true;
                let r = ev.get("response").unwrap_or(&Value::Null);
                let mut u = usage(r.get("usage"));
                if r.get("usage").is_none_or(Value::is_null) {
                    u.source = UsageSource::Estimated;
                }
                out.push(StreamEvent::ChoiceEnd {
                    choice: None,
                    stop_reason: stop_reason(r),
                });
                out.push(StreamEvent::ResponseEnd {
                    usage: u,
                    warnings: None,
                });
            }
            "response.failed" => {
                self.done = true;
                out.push(StreamEvent::Error {
                    error: error_of(ev.pointer("/response/error")),
                });
            }
            "error" => {
                self.done = true;
                out.push(StreamEvent::Error {
                    error: error_of(Some(ev)),
                });
            }
            _ => {}
        }
        out
    }

    /// Events at the end of the upstream stream: an error if no final event came.
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.done {
            return out;
        }
        self.done = true;
        self.start(&mut out);
        out.push(StreamEvent::Error {
            error: error_of(Some(
                &json!({"message": "the provider stream ended before response.completed"}),
            )),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_tier_is_a_warning_and_verbosity_is_written() {
        let req: CanonicalRequest = serde_json::from_value(json!({
            "id": "req_1", "model": "m", "stream": false,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
            "generation": {"verbosity": "low", "service_tier": "flex"},
            "client": {"dialect": "chat_completions", "api_key_id": "key_1"}}))
        .unwrap();
        let out = build_request(&req, "gpt-5.4-nano", Target { reasoning: true }).unwrap();
        assert_eq!(out.body["text"]["verbosity"], "low");
        assert!(out.body.get("service_tier").is_none());
        assert_eq!(out.warnings, [Warning::service_tier_dropped()]);
    }
}
