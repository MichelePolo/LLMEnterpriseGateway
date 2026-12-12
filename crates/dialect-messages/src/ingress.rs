//! Client side: a Messages request becomes a [`CanonicalRequest`].
//!
//! The canonical form serves keys, routing, policy and metering. When the request goes to
//! Anthropic in faithful mode the original body is forwarded instead, so fields the
//! canonical model does not carry (`context_management`, `mcp_servers`, `container`...)
//! are listed in `dropped_fields` but not lost.

use std::collections::HashSet;

use lgw_canonical::{
    CacheMarker, CanonicalError, CanonicalRequest, ClientContext, ContentBlock, ErrorCategory,
    GenerationParams, HostedTool, MediaSource, Message, ProviderFamily, ProviderOrigin,
    ReasoningEffort, ReasoningMode, ReasoningParams, Role, TextBlock, TextType, ToolChoice,
    ToolChoiceMode, ToolDefinition, ToolDefinitionKind, ToolKind,
};
use serde_json::Value;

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
        _ => to_block(v, origin, &HashSet::new())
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
    client: ClientContext,
    origin: &ProviderOrigin,
) -> Result<ParsedRequest, CanonicalError> {
    let obj = body
        .as_object()
        .ok_or_else(|| invalid("the body must be a JSON object", "body"))?;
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
        output_format: None,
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
}
