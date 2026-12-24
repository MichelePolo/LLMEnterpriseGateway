//! Request side of the canonical model: messages, content blocks, tools, parameters.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_with::skip_serializing_none;

use crate::Extensions;

/// Family of an upstream provider; decides where opaque content may be forwarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFamily {
    Openai,
    Anthropic,
    Xai,
    Google,
    OpenaiCompatible,
    Other,
}

/// Where a piece of provider-specific content came from.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderOrigin {
    pub family: ProviderFamily,
    pub deployment: String,
    pub model: Option<String>,
}

/// Prompt-cache breakpoint on a block.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheMarker {
    pub ttl_seconds: Option<u32>,
}

/// A request in the canonical format, whatever dialect the client used.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalRequest {
    pub id: String,
    /// Logical model name requested by the client.
    pub model: String,
    pub system: Option<Vec<TextBlock>>,
    pub messages: Vec<Message>,
    pub tools: Option<Vec<ToolDefinition>>,
    pub tool_choice: Option<ToolChoice>,
    pub parallel_tool_calls: Option<bool>,
    pub generation: Option<GenerationParams>,
    pub reasoning: Option<ReasoningParams>,
    pub output_format: Option<OutputFormat>,
    pub stream: bool,
    pub cache: Option<CacheParams>,
    pub client: ClientContext,
    pub ext: Option<Extensions>,
}

/// Request-level prompt cache parameters.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheParams {
    pub key: Option<String>,
    pub ttl_seconds: Option<u32>,
}

/// External API dialect the client spoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    ChatCompletions,
    Messages,
    Responses,
    /// OpenAI embeddings (`POST /v1/embeddings`), since canonical model 0.2.
    Embeddings,
}

/// Who is calling and how; filled by the gateway, never by the client.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientContext {
    pub dialect: Dialect,
    pub api_key_id: String,
    pub tenant: Option<Tenant>,
    pub user_agent: Option<String>,
    pub session_hint: Option<String>,
    pub forwardable_headers: Option<BTreeMap<String, String>>,
    pub metadata: Option<BTreeMap<String, String>>,
    /// Read from `x-gateway-constraints`; `None` without the header (ADR-0054).
    pub constraints: Option<crate::RequestConstraints>,
    /// Top-level fields of the body the gateway does not understand, as
    /// [`unknown_fields`] keeps them; `None` when there are none.
    pub unknown_fields: Option<Vec<String>>,
}

/// How many unknown fields [`unknown_fields`] names; the others become `*`.
pub const MAX_UNKNOWN_FIELDS: usize = 16;

/// The unknown top-level fields of a client body as `ClientContext.unknown_fields` carries
/// them (docs/spec/inference-api.md#campi-sconosciuti). The client chooses the names, so
/// at most [`MAX_UNKNOWN_FIELDS`] plain identifiers in alphabetical order, then one `*` for
/// the other names and for those beyond the limit: memory and warnings stay bounded however
/// many fields the body carries.
pub fn unknown_fields<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut named = std::collections::BTreeSet::new();
    let mut others = false;
    for name in names {
        let plain = (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !plain {
            others = true;
            continue;
        }
        named.insert(name);
        if named.len() > MAX_UNKNOWN_FIELDS {
            named.pop_last();
            others = true;
        }
    }
    let mut out: Vec<String> = named.into_iter().map(str::to_string).collect();
    if others {
        out.push("*".to_string());
    }
    (!out.is_empty()).then_some(out)
}

/// Tenant of the calling key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tenant {
    pub organization_id: String,
    pub project_id: String,
}

/// Author of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

/// One turn of the conversation.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
    pub phase: Option<String>,
}

/// Plain text block, also used for system instructions.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextBlock {
    /// Always `text`; kept as a field so that unknown keys are still rejected.
    #[serde(rename = "type")]
    pub kind: TextType,
    pub text: String,
    pub citations: Option<Vec<Value>>,
    pub cache: Option<CacheMarker>,
    pub ext: Option<Extensions>,
}

/// The only value of [`TextBlock::kind`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextType {
    #[default]
    Text,
}

/// Every kind of content block.
///
/// Note: the schema restricts `tool_result.content` to text, image and document
/// blocks; this type accepts any block there and leaves that check to validation.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContentBlock {
    Text {
        text: String,
        citations: Option<Vec<Value>>,
        cache: Option<CacheMarker>,
        ext: Option<Extensions>,
    },
    Image {
        source: MediaSource,
        cache: Option<CacheMarker>,
        ext: Option<Extensions>,
    },
    Document {
        source: MediaSource,
        title: Option<String>,
        cache: Option<CacheMarker>,
        ext: Option<Extensions>,
    },
    ToolUse {
        call_id: String,
        name: String,
        namespace: Option<String>,
        input: ToolInput,
        item_id: Option<String>,
        cache: Option<CacheMarker>,
        ext: Option<Extensions>,
    },
    ToolResult {
        call_id: String,
        tool_kind: Option<ToolKind>,
        content: Vec<ContentBlock>,
        is_error: Option<bool>,
        cache: Option<CacheMarker>,
        ext: Option<Extensions>,
    },
    Reasoning {
        text: Option<String>,
        summary: Option<Vec<String>>,
        opaque: Option<OpaqueReasoning>,
        ext: Option<Extensions>,
    },
    RedactedReasoning {
        opaque: OpaqueReasoning,
        ext: Option<Extensions>,
    },
    HostedToolCall {
        call_id: String,
        tool: String,
        origin: ProviderOrigin,
        payload: Value,
        ext: Option<Extensions>,
    },
    HostedToolResult {
        call_id: String,
        tool: String,
        origin: ProviderOrigin,
        payload: Value,
        ext: Option<Extensions>,
    },
    Refusal {
        text: String,
        ext: Option<Extensions>,
    },
}

/// Where the bytes of an image or document come from.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MediaSource {
    Url {
        url: String,
        detail: Option<String>,
    },
    Base64 {
        media_type: String,
        data: String,
        detail: Option<String>,
    },
    File {
        file_id: String,
    },
    Text {
        text: String,
        media_type: Option<String>,
    },
}

/// Kind of tool input: JSON arguments or free text (e.g. a patch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Json,
    Text,
}

/// Input of a tool call: the raw string is authoritative, `value` is its parsed form.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolInput {
    pub kind: InputKind,
    pub raw: String,
    pub value: Option<Value>,
}

/// Kind of the client tool a result answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Function,
    Freeform,
}

/// Provider-bound reasoning content that must be forwarded untouched.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpaqueReasoning {
    pub origin: ProviderOrigin,
    pub signature: Option<String>,
    pub encrypted: Option<String>,
    pub item_id: Option<String>,
}

/// Kind of tool offered to the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolDefinitionKind {
    Function,
    Freeform,
    Hosted,
}

/// A tool offered to the model.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDefinition {
    pub kind: ToolDefinitionKind,
    pub name: String,
    pub namespace: Option<String>,
    pub description: Option<String>,
    /// JSON Schema of the arguments (function tools).
    pub parameters: Option<Value>,
    pub strict: Option<bool>,
    pub format: Option<FreeformFormat>,
    pub hosted: Option<HostedTool>,
    pub defer_loading: Option<bool>,
    pub cache: Option<CacheMarker>,
    pub ext: Option<Extensions>,
}

/// Grammar of a freeform tool's input.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FreeformFormat {
    pub syntax: String,
    pub definition: Option<String>,
}

/// A tool executed by the provider itself (web search, code execution...).
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedTool {
    pub tool: String,
    pub family: Option<ProviderFamily>,
    pub config: Option<Value>,
}

/// How the model may choose tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolChoice {
    Mode(ToolChoiceMode),
    Tool(NamedToolChoice),
}

/// Generic tool choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoiceMode {
    Auto,
    None,
    Required,
}

/// Force one specific tool.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedToolChoice {
    pub tool: String,
    pub namespace: Option<String>,
}

/// Sampling and length parameters.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationParams {
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub stop: Option<Vec<String>>,
    pub seed: Option<i64>,
    pub n: Option<u32>,
    pub presence_penalty: Option<f64>,
    pub frequency_penalty: Option<f64>,
    pub verbosity: Option<Level>,
    pub service_tier: Option<String>,
}

/// Low / medium / high.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Low,
    Medium,
    High,
}

/// Reasoning ("thinking") parameters.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningParams {
    pub mode: ReasoningMode,
    pub effort: Option<ReasoningEffort>,
    pub budget_tokens: Option<u32>,
    pub summary: Option<ReasoningSummary>,
    pub include_opaque: Option<bool>,
}

/// How reasoning is controlled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
    Off,
    Budget,
    Adaptive,
    Effort,
}

/// Reasoning effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Minimal,
    Low,
    Medium,
    High,
    Max,
}

/// Requested reasoning summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningSummary {
    Auto,
    Concise,
    Detailed,
}

/// Required shape of the output.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputFormat {
    Text,
    JsonObject,
    JsonSchema {
        name: String,
        schema: Value,
        strict: Option<bool>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_are_sorted_and_deduplicated() {
        assert_eq!(unknown_fields([]), None);
        assert_eq!(
            unknown_fields(["top_logprobs", "logprobs", "logprobs"]),
            Some(vec!["logprobs".to_string(), "top_logprobs".to_string()])
        );
    }

    /// The client chooses the names: a thousand invented fields are 16 names and `*`, and
    /// a name that is not a plain identifier never reaches a warning or a header.
    #[test]
    fn unknown_fields_are_at_most_16_names_and_a_star() {
        let many: Vec<String> = (0..1000).map(|i| format!("f{i:04}")).collect();
        let out = unknown_fields(many.iter().rev().map(String::as_str)).unwrap();
        assert_eq!(out.len(), MAX_UNKNOWN_FIELDS + 1);
        assert_eq!(out[0], "f0000");
        assert_eq!(out[15], "f0015");
        assert_eq!(out[16], "*");

        let long = "x".repeat(65);
        for odd in ["", "a\"b", "spazio vuoto", "accentò", long.as_str(), "*"] {
            assert_eq!(
                unknown_fields(["logprobs", odd]),
                Some(vec!["logprobs".to_string(), "*".to_string()]),
                "{odd:?}"
            );
        }
        assert_eq!(
            unknown_fields(["x".repeat(64).as_str()]).unwrap()[0].len(),
            64
        );
    }
}
