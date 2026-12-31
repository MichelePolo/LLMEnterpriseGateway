//! Client side: a Responses request becomes a [`CanonicalRequest`].
//!
//! Codex sends `store: false` and the whole history in `input` at every turn
//! (docs/clients.md#openai-codex-cli). Consecutive assistant items (reasoning, function
//! calls, assistant messages) form one canonical assistant message; consecutive tool
//! outputs form one canonical tool message.

use lgw_canonical::{
    CacheParams, CanonicalError, CanonicalRequest, ClientContext, ContentBlock, ErrorCategory,
    FreeformFormat, GenerationParams, HostedTool, InputKind, Level, MediaSource, Message,
    NamedToolChoice, OpaqueReasoning, OutputFormat, ProviderFamily, ProviderOrigin,
    ReasoningEffort, ReasoningMode, ReasoningParams, ReasoningSummary, Role, TextBlock, TextType,
    ToolChoice, ToolChoiceMode, ToolDefinition, ToolDefinitionKind, ToolInput, ToolKind,
};
use serde_json::Value;

/// Top-level fields the canonical model carries (or that only matter to the gateway).
const KNOWN: &[&str] = &[
    "model",
    "instructions",
    "input",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning",
    "include",
    "text",
    "max_output_tokens",
    "temperature",
    "top_p",
    "stream",
    "store",
    "prompt_cache_key",
    "service_tier",
    "metadata",
    "client_metadata",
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

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn text(s: &str) -> ContentBlock {
    ContentBlock::Text {
        text: s.to_string(),
        citations: None,
        cache: None,
        ext: None,
    }
}

fn text_block(s: &str) -> TextBlock {
    TextBlock {
        kind: TextType::Text,
        text: s.to_string(),
        citations: None,
        cache: None,
        ext: None,
    }
}

/// Content parts of a message item.
fn parts(content: &Value, field: &str) -> Result<Vec<ContentBlock>, CanonicalError> {
    match content {
        Value::String(s) => Ok(vec![text(s)]),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let f = format!("{field}[{i}]");
                match str_of(p, "type") {
                    Some("input_text" | "output_text" | "text") => Ok(ContentBlock::Text {
                        text: str_of(p, "text").unwrap_or_default().to_string(),
                        citations: p
                            .get("annotations")
                            .and_then(Value::as_array)
                            .filter(|a| !a.is_empty())
                            .cloned(),
                        cache: None,
                        ext: None,
                    }),
                    Some("refusal") => Ok(ContentBlock::Refusal {
                        text: str_of(p, "refusal").unwrap_or_default().to_string(),
                        ext: None,
                    }),
                    Some("input_image") => {
                        let detail = str_of(p, "detail").map(str::to_string);
                        let source = match (str_of(p, "image_url"), str_of(p, "file_id")) {
                            (Some(url), _) => match url
                                .strip_prefix("data:")
                                .and_then(|r| r.split_once(";base64,"))
                            {
                                Some((media_type, data)) => MediaSource::Base64 {
                                    media_type: media_type.into(),
                                    data: data.into(),
                                    detail,
                                },
                                None => MediaSource::Url {
                                    url: url.into(),
                                    detail,
                                },
                            },
                            (None, Some(id)) => MediaSource::File { file_id: id.into() },
                            _ => return Err(invalid("input_image needs image_url or file_id", &f)),
                        };
                        Ok(ContentBlock::Image {
                            source,
                            cache: None,
                            ext: None,
                        })
                    }
                    Some("input_file") => Ok(ContentBlock::Document {
                        source: match (str_of(p, "file_id"), str_of(p, "file_data")) {
                            (Some(id), _) => MediaSource::File { file_id: id.into() },
                            (None, Some(data)) => MediaSource::Base64 {
                                media_type: "application/pdf".into(),
                                data: data.into(),
                                detail: None,
                            },
                            _ => return Err(invalid("input_file needs file_id or file_data", &f)),
                        },
                        title: str_of(p, "filename").map(str::to_string),
                        cache: None,
                        ext: None,
                    }),
                    other => Err(invalid(format!("unsupported content part {other:?}"), &f)),
                }
            })
            .collect(),
        _ => Err(invalid("content must be a string or an array", field)),
    }
}

/// Tool output: a string, or content parts.
fn output(v: Option<&Value>, field: &str) -> Result<Vec<ContentBlock>, CanonicalError> {
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::String(s)) => Ok(vec![text(s)]),
        Some(other) => parts(other, field),
    }
}

fn push(out: &mut Vec<Message>, role: Role, block: ContentBlock) {
    match out.last_mut() {
        Some(m) if m.role == role => m.content.push(block),
        _ => out.push(Message {
            role,
            content: vec![block],
            phase: None,
        }),
    }
}

/// `input` as canonical messages, plus system text from `system`/`developer` messages.
fn input(
    body: &Value,
    origin: &ProviderOrigin,
) -> Result<(Vec<Message>, Vec<TextBlock>), CanonicalError> {
    let mut out: Vec<Message> = vec![];
    let mut system = vec![];
    let items = match body.get("input") {
        Some(Value::String(s)) => {
            return Ok((
                vec![Message {
                    role: Role::User,
                    content: vec![text(s)],
                    phase: None,
                }],
                system,
            ));
        }
        Some(Value::Array(a)) => a,
        _ => return Err(invalid("input is required", "input")),
    };
    for (i, item) in items.iter().enumerate() {
        let f = format!("input[{i}]");
        let kind = str_of(item, "type").unwrap_or(if item.get("role").is_some() {
            "message"
        } else {
            ""
        });
        let call_id = || {
            str_of(item, "call_id")
                .map(str::to_string)
                .ok_or_else(|| invalid("call_id is required", &f))
        };
        let item_id = str_of(item, "id").map(str::to_string);
        match kind {
            "message" => {
                let content = parts(
                    item.get("content").unwrap_or(&Value::Null),
                    &format!("{f}.content"),
                )?;
                let phase = str_of(item, "phase").map(str::to_string);
                match str_of(item, "role") {
                    Some("user") => out.push(Message {
                        role: Role::User,
                        content,
                        phase,
                    }),
                    Some("assistant") => {
                        for b in content {
                            push(&mut out, Role::Assistant, b);
                        }
                        if let (Some(p), Some(m)) = (phase, out.last_mut()) {
                            m.phase = Some(p);
                        }
                    }
                    Some("system" | "developer") => {
                        for b in content {
                            if let ContentBlock::Text { text, .. } = b {
                                system.push(text_block(&text));
                            }
                        }
                    }
                    _ => return Err(invalid("unknown message role", &f)),
                }
            }
            "function_call" => {
                let raw = str_of(item, "arguments").unwrap_or_default().to_string();
                push(
                    &mut out,
                    Role::Assistant,
                    ContentBlock::ToolUse {
                        call_id: call_id()?,
                        name: str_of(item, "name").unwrap_or_default().to_string(),
                        namespace: str_of(item, "namespace").map(str::to_string),
                        input: ToolInput {
                            kind: InputKind::Json,
                            value: serde_json::from_str(&raw).ok(),
                            raw,
                        },
                        item_id,
                        cache: None,
                        ext: None,
                    },
                );
            }
            "custom_tool_call" => push(
                &mut out,
                Role::Assistant,
                ContentBlock::ToolUse {
                    call_id: call_id()?,
                    name: str_of(item, "name").unwrap_or_default().to_string(),
                    namespace: str_of(item, "namespace").map(str::to_string),
                    input: ToolInput {
                        kind: InputKind::Text,
                        raw: str_of(item, "input").unwrap_or_default().to_string(),
                        value: None,
                    },
                    item_id,
                    cache: None,
                    ext: None,
                },
            ),
            "function_call_output" | "custom_tool_call_output" => push(
                &mut out,
                Role::Tool,
                ContentBlock::ToolResult {
                    call_id: call_id()?,
                    tool_kind: Some(if kind == "function_call_output" {
                        ToolKind::Function
                    } else {
                        ToolKind::Freeform
                    }),
                    content: output(item.get("output"), &format!("{f}.output"))?,
                    is_error: None,
                    cache: None,
                    ext: None,
                },
            ),
            "reasoning" => {
                let summary: Vec<String> = item
                    .get("summary")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| str_of(s, "text"))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let reasoning_text: Option<String> = item
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| str_of(s, "text"))
                            .collect::<Vec<_>>()
                            .join("")
                    })
                    .filter(|t| !t.is_empty());
                let encrypted = str_of(item, "encrypted_content").map(str::to_string);
                push(
                    &mut out,
                    Role::Assistant,
                    ContentBlock::Reasoning {
                        text: reasoning_text,
                        summary: (!summary.is_empty()).then_some(summary),
                        opaque: (encrypted.is_some() || item_id.is_some()).then(|| {
                            OpaqueReasoning {
                                origin: origin.clone(),
                                signature: None,
                                encrypted,
                                item_id,
                            }
                        }),
                        ext: None,
                    },
                );
            }
            // Calls of hosted tools (web search, shell...) carried as they are.
            t if t.ends_with("_call") => push(
                &mut out,
                Role::Assistant,
                ContentBlock::HostedToolCall {
                    call_id: str_of(item, "call_id")
                        .or(item_id.as_deref())
                        .unwrap_or_default()
                        .to_string(),
                    tool: t.trim_end_matches("_call").to_string(),
                    origin: origin.clone(),
                    payload: item.clone(),
                    ext: None,
                },
            ),
            t if t.ends_with("_call_output") => push(
                &mut out,
                Role::Tool,
                ContentBlock::HostedToolResult {
                    call_id: str_of(item, "call_id").unwrap_or_default().to_string(),
                    tool: t.trim_end_matches("_call_output").to_string(),
                    origin: origin.clone(),
                    payload: item.clone(),
                    ext: None,
                },
            ),
            other => {
                return Err(invalid(
                    format!("unsupported input item type {other:?}"),
                    &f,
                ));
            }
        }
    }
    Ok((out, system))
}

fn tool(
    t: &Value,
    namespace: Option<&str>,
    field: &str,
    out: &mut Vec<ToolDefinition>,
) -> Result<(), CanonicalError> {
    let kind = str_of(t, "type").unwrap_or_default();
    let name = str_of(t, "name").map(str::to_string);
    let base = |kind, name: String| ToolDefinition {
        kind,
        name,
        namespace: namespace.map(str::to_string),
        description: str_of(t, "description").map(str::to_string),
        parameters: None,
        strict: None,
        format: None,
        hosted: None,
        defer_loading: t.get("defer_loading").and_then(Value::as_bool),
        cache: None,
        ext: None,
    };
    match kind {
        "function" => out.push(ToolDefinition {
            parameters: t.get("parameters").cloned(),
            strict: t.get("strict").and_then(Value::as_bool),
            ..base(
                ToolDefinitionKind::Function,
                name.ok_or_else(|| invalid("function tool without name", field))?,
            )
        }),
        "custom" => out.push(ToolDefinition {
            format: t
                .get("format")
                .filter(|f| str_of(f, "type") == Some("grammar"))
                .map(|f| FreeformFormat {
                    syntax: str_of(f, "syntax").unwrap_or("lark").to_string(),
                    definition: str_of(f, "definition").map(str::to_string),
                }),
            ..base(
                ToolDefinitionKind::Freeform,
                name.ok_or_else(|| invalid("custom tool without name", field))?,
            )
        }),
        "namespace" => {
            let ns = name.ok_or_else(|| invalid("namespace without name", field))?;
            for (i, inner) in t
                .get("tools")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                tool(inner, Some(&ns), &format!("{field}.tools[{i}]"), out)?;
            }
        }
        "" => return Err(invalid("tool without type", field)),
        hosted => out.push(ToolDefinition {
            hosted: Some(HostedTool {
                tool: hosted.to_string(),
                family: Some(ProviderFamily::Openai),
                config: Some(t.clone()),
            }),
            ..base(
                ToolDefinitionKind::Hosted,
                name.unwrap_or_else(|| hosted.to_string()),
            )
        }),
    }
    Ok(())
}

fn tools(body: &Value) -> Result<Option<Vec<ToolDefinition>>, CanonicalError> {
    let Some(list) = body.get("tools") else {
        return Ok(None);
    };
    let list = list
        .as_array()
        .ok_or_else(|| invalid("tools must be an array", "tools"))?;
    let mut out = vec![];
    for (i, t) in list.iter().enumerate() {
        tool(t, None, &format!("tools[{i}]"), &mut out)?;
    }
    Ok(Some(out))
}

fn tool_choice(v: Option<&Value>) -> Result<Option<ToolChoice>, CanonicalError> {
    Ok(match v {
        None => None,
        Some(Value::String(s)) => Some(ToolChoice::Mode(match s.as_str() {
            "auto" => ToolChoiceMode::Auto,
            "none" => ToolChoiceMode::None,
            "required" => ToolChoiceMode::Required,
            _ => return Err(invalid("unknown tool_choice", "tool_choice")),
        })),
        Some(o) => match (str_of(o, "type"), str_of(o, "name")) {
            (Some("function" | "custom"), Some(name)) => Some(ToolChoice::Tool(NamedToolChoice {
                tool: name.into(),
                namespace: str_of(o, "namespace").map(str::to_string),
            })),
            // allowed_tools and hosted tool choices have no canonical form: provider default.
            _ => Some(ToolChoice::Mode(ToolChoiceMode::Auto)),
        },
    })
}

fn enum_of<T: serde::de::DeserializeOwned>(v: Option<&str>) -> Option<T> {
    v.and_then(|s| serde_json::from_value(Value::String(s.into())).ok())
}

/// A parsed request and the top-level fields the canonical model does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRequest {
    pub request: CanonicalRequest,
    pub dropped_fields: Vec<String>,
}

/// Parses a Responses request. `origin` is attached to encrypted reasoning the client
/// sends back (fixture 06): the deployment chosen for this request.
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
    let model = str_of(body, "model")
        .ok_or_else(|| invalid("model is required", "model"))?
        .to_string();
    let (messages, extra_system) = input(body, origin)?;
    let mut system: Vec<TextBlock> = str_of(body, "instructions")
        .map(text_block)
        .into_iter()
        .collect();
    system.extend(extra_system);
    let generation = GenerationParams {
        max_output_tokens: body
            .get("max_output_tokens")
            .and_then(Value::as_u64)
            .map(|v| v as u32),
        temperature: body.get("temperature").and_then(Value::as_f64),
        top_p: body.get("top_p").and_then(Value::as_f64),
        top_k: None,
        stop: None,
        seed: None,
        n: None,
        presence_penalty: None,
        frequency_penalty: None,
        verbosity: enum_of::<Level>(body.pointer("/text/verbosity").and_then(Value::as_str)),
        service_tier: str_of(body, "service_tier").map(str::to_string),
    };
    let has_generation = generation.max_output_tokens.is_some()
        || generation.temperature.is_some()
        || generation.top_p.is_some()
        || generation.verbosity.is_some()
        || generation.service_tier.is_some();
    let include_opaque = body
        .get("include")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v == "reasoning.encrypted_content"));
    let reasoning = body.get("reasoning").filter(|r| !r.is_null()).map(|r| {
        let effort = enum_of::<ReasoningEffort>(str_of(r, "effort"));
        ReasoningParams {
            mode: if str_of(r, "effort") == Some("none") {
                ReasoningMode::Off
            } else {
                ReasoningMode::Effort
            },
            effort,
            budget_tokens: None,
            summary: enum_of::<ReasoningSummary>(str_of(r, "summary")),
            include_opaque: include_opaque.then_some(true),
        }
    });
    let output_format = match body.pointer("/text/format") {
        Some(f) => match str_of(f, "type") {
            Some("json_schema") => Some(OutputFormat::JsonSchema {
                name: str_of(f, "name").unwrap_or("response").to_string(),
                schema: f.get("schema").cloned().unwrap_or(Value::Null),
                strict: f.get("strict").and_then(Value::as_bool),
            }),
            Some("json_object") => Some(OutputFormat::JsonObject),
            _ => None,
        },
        None => None,
    };
    let request = CanonicalRequest {
        id,
        model,
        system: (!system.is_empty()).then_some(system),
        messages,
        tools: tools(body)?,
        tool_choice: tool_choice(body.get("tool_choice"))?,
        parallel_tool_calls: body.get("parallel_tool_calls").and_then(Value::as_bool),
        generation: has_generation.then_some(generation),
        reasoning,
        output_format,
        stream: body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        cache: str_of(body, "prompt_cache_key").map(|k| CacheParams {
            key: Some(k.to_string()),
            ttl_seconds: None,
        }),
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
