//! OpenAI Chat Completions dialect.
//!
//! The same wire format sits on both edges of the gateway:
//! - [`ingress`]: a client speaks Chat Completions to the gateway (request in, response
//!   and stream out);
//! - [`egress`]: the gateway speaks Chat Completions to an OpenAI-compatible server such as
//!   Ollama, vLLM or LM Studio (request out, response and stream in).
//!
//! Mappings: `docs/spec/canonical-mappings.md`. Bodies are handled as JSON values rather
//! than closed structs, because the dialect is open: unknown client fields are reported,
//! never rejected by a schema.

pub mod egress;
pub mod forwarded;
pub mod ingress;

use lgw_canonical::{
    CanonicalError, ContentBlock, ErrorCategory, MediaSource, StopReason, Usage, UsageSource,
};
use serde_json::{Map, Value, json};

/// `finish_reason` for a canonical stop reason.
pub fn finish_reason(stop: StopReason) -> &'static str {
    match stop {
        StopReason::EndTurn
        | StopReason::StopSequence
        | StopReason::Pause
        | StopReason::Refusal => "stop",
        StopReason::MaxTokens => "length",
        StopReason::ToolUse => "tool_calls",
        StopReason::ContentFilter => "content_filter",
        StopReason::ContextExceeded => "length",
    }
}

/// Canonical stop reason for a `finish_reason`.
pub fn stop_reason(finish: &str) -> StopReason {
    match finish {
        "length" => StopReason::MaxTokens,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "content_filter" => StopReason::ContentFilter,
        _ => StopReason::EndTurn,
    }
}

/// Chat `usage` object: cached tokens are added back into `prompt_tokens`.
pub fn usage_to_chat(u: &Usage) -> Value {
    let cached = u.cache_read_tokens.unwrap_or(0);
    let prompt = u.input_tokens + cached;
    let mut out = json!({
        "prompt_tokens": prompt,
        "completion_tokens": u.output_tokens,
        "total_tokens": prompt + u.output_tokens,
    });
    if cached > 0 {
        out["prompt_tokens_details"] = json!({"cached_tokens": cached});
    }
    if let Some(r) = u.reasoning_tokens {
        out["completion_tokens_details"] = json!({"reasoning_tokens": r});
    }
    out
}

/// Canonical usage from a Chat `usage` object.
///
/// Canonical output includes reasoning. Most servers count it inside
/// `completion_tokens`; xAI's Grok, also when Azure serves it, counts it only in
/// `total_tokens`. A total that equals prompt, completion and reasoning together says
/// the reasoning was left out, and it is added back.
pub fn usage_from_chat(v: &Value) -> Usage {
    let n = |p: &str| v.pointer(p).and_then(Value::as_u64);
    let prompt = n("/prompt_tokens").unwrap_or(0);
    let cached = n("/prompt_tokens_details/cached_tokens").unwrap_or(0);
    let completion = n("/completion_tokens").unwrap_or(0);
    let reasoning = n("/completion_tokens_details/reasoning_tokens");
    let output = match (reasoning, n("/total_tokens")) {
        (Some(r), Some(total)) if r > 0 && total == prompt + completion + r => completion + r,
        _ => completion,
    };
    Usage {
        input_tokens: prompt.saturating_sub(cached),
        cache_read_tokens: (cached > 0).then_some(cached),
        cache_write_tokens: None,
        cache_write_ttl_seconds: None,
        output_tokens: output,
        reasoning_tokens: reasoning,
        units: None,
        source: UsageSource::Provider,
    }
}

/// Usage of a request that produced nothing measurable.
pub fn zero_usage(source: UsageSource) -> Usage {
    Usage {
        input_tokens: 0,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cache_write_ttl_seconds: None,
        output_tokens: 0,
        reasoning_tokens: None,
        units: None,
        source,
    }
}

pub(crate) fn invalid(message: impl Into<String>, field: &str) -> CanonicalError {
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

pub(crate) fn text_block(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_string(),
        citations: None,
        cache: None,
        ext: None,
    }
}

/// Chat message `content` (string or parts) to canonical blocks.
pub(crate) fn parts_to_blocks(
    content: &Value,
    field: &str,
) -> Result<Vec<ContentBlock>, CanonicalError> {
    match content {
        Value::Null => Ok(vec![]),
        Value::String(s) => Ok(vec![text_block(s)]),
        Value::Array(parts) => parts
            .iter()
            .enumerate()
            .map(|(i, p)| part_to_block(p, &format!("{field}[{i}]")))
            .collect(),
        _ => Err(invalid(
            "content must be a string or an array of parts",
            field,
        )),
    }
}

fn part_to_block(part: &Value, field: &str) -> Result<ContentBlock, CanonicalError> {
    match part.get("type").and_then(Value::as_str) {
        Some("text") => Ok(text_block(
            part.get("text").and_then(Value::as_str).unwrap_or(""),
        )),
        Some("image_url") => {
            let url = part
                .pointer("/image_url/url")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("image_url.url is required", field))?;
            let detail = part
                .pointer("/image_url/detail")
                .and_then(Value::as_str)
                .map(str::to_string);
            Ok(ContentBlock::Image {
                source: url_to_source(url, detail),
                cache: None,
                ext: None,
            })
        }
        Some("refusal") => Ok(ContentBlock::Refusal {
            text: part
                .get("refusal")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            ext: None,
        }),
        other => Err(CanonicalError {
            category: ErrorCategory::UnsupportedFeature,
            retryable: false,
            retry_after: None,
            message: format!("content part {other:?} is not supported yet"),
            field: Some(field.to_string()),
            provider: None,
            code: None,
        }),
    }
}

fn url_to_source(url: &str, detail: Option<String>) -> MediaSource {
    if let Some(rest) = url.strip_prefix("data:")
        && let Some((media_type, data)) = rest.split_once(";base64,")
    {
        return MediaSource::Base64 {
            media_type: media_type.to_string(),
            data: data.to_string(),
            detail,
        };
    }
    MediaSource::Url {
        url: url.to_string(),
        detail,
    }
}

/// Canonical blocks to Chat message `content`: a plain string when there is a single
/// text block, parts otherwise, `null` when empty. Non-content blocks are skipped.
pub(crate) fn blocks_to_content(blocks: &[ContentBlock]) -> Value {
    let parts: Vec<Value> = blocks
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text { text, .. } => Some(json!({"type": "text", "text": text})),
            ContentBlock::Image { source, .. } => source_to_url(source).map(|(url, detail)| {
                let mut image = Map::new();
                image.insert("url".into(), Value::String(url));
                if let Some(d) = detail {
                    image.insert("detail".into(), Value::String(d));
                }
                json!({"type": "image_url", "image_url": image})
            }),
            _ => None,
        })
        .collect();
    match parts.as_slice() {
        [] => Value::Null,
        [one] if one["type"] == "text" => one["text"].clone(),
        _ => Value::Array(parts),
    }
}

fn source_to_url(source: &MediaSource) -> Option<(String, Option<String>)> {
    match source {
        MediaSource::Url { url, detail } => Some((url.clone(), detail.clone())),
        MediaSource::Base64 {
            media_type,
            data,
            detail,
        } => Some((format!("data:{media_type};base64,{data}"), detail.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::usage_from_chat;
    use serde_json::json;

    #[test]
    fn reasoning_left_out_of_the_completion_is_added_back() {
        // Grok 4.7 on Azure AI Foundry, 2027-01-02.
        let grok = usage_from_chat(&json!({
            "prompt_tokens": 17, "completion_tokens": 11, "total_tokens": 334,
            "completion_tokens_details": {"reasoning_tokens": 306}
        }));
        assert_eq!(
            (grok.output_tokens, grok.reasoning_tokens),
            (317, Some(306))
        );

        // DeepSeek V4 Pro on the same resource: reasoning is already in the completion.
        let deepseek = usage_from_chat(&json!({
            "prompt_tokens": 96, "completion_tokens": 337, "total_tokens": 433,
            "completion_tokens_details": {"reasoning_tokens": 325}
        }));
        assert_eq!(
            (deepseek.output_tokens, deepseek.reasoning_tokens),
            (337, Some(325))
        );
    }

    #[test]
    fn without_a_total_the_completion_is_taken_as_it_is() {
        let u = usage_from_chat(&json!({
            "prompt_tokens": 120, "prompt_tokens_details": {"cached_tokens": 100},
            "completion_tokens": 30, "completion_tokens_details": {"reasoning_tokens": 12}
        }));
        assert_eq!((u.input_tokens, u.cache_read_tokens), (20, Some(100)));
        assert_eq!((u.output_tokens, u.reasoning_tokens), (30, Some(12)));
    }
}
