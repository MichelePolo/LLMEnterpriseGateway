//! Response side of the canonical model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::{Extensions, Message, ProviderOrigin};

/// A complete (non-streaming) response.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalResponse {
    pub id: String,
    pub provider_response_id: Option<String>,
    pub model: String,
    pub deployment: Option<ProviderOrigin>,
    pub choices: Vec<Choice>,
    pub usage: Usage,
    pub warnings: Option<Vec<Warning>>,
    pub ext: Option<Extensions>,
}

/// One alternative produced by the model.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub index: u32,
    /// Always an assistant message.
    pub output: Message,
    pub stop_reason: StopReason,
    /// What the provider returned for a forwarded field, under the dialect's key
    /// (`chat_completions`), since 0.2.2 (docs/spec/canonical-model.md#extensions).
    #[serde(default)]
    pub ext: Option<Extensions>,
}

/// Why the gateway changed or dropped something during translation.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Warning {
    pub code: WarningCode,
    pub message: String,
    pub field: Option<String>,
}

impl Warning {
    /// `generation.service_tier` is never translated: the tier changes the price, and the
    /// price list knows only the standard one (docs/spec/canonical-mappings.md).
    pub fn service_tier_dropped() -> Self {
        Warning {
            code: WarningCode::ParameterDropped,
            message: "the service tier changes the price, which the price list does not know"
                .into(),
            field: Some("generation.service_tier".into()),
        }
    }
}

/// Warning codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    ParameterDropped,
    FeatureApproximated,
    OpaqueReasoningDropped,
    HostedToolRemoved,
}

/// The field of a warning without its indices: `messages[12].content[3]` becomes
/// `messages[].content[]`; brackets with anything else than digits stay as they are. The
/// adapters write the indices of the request, the receipt, the usage event and the
/// capability tests compare fields without them (docs/spec/inference-api.md#ricevuta).
pub fn without_indices(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut rest = field;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if rest[digits..].starts_with(']') {
            rest = &rest[digits..];
        }
    }
    out.push_str(rest);
    out
}

impl WarningCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ParameterDropped => "parameter_dropped",
            Self::FeatureApproximated => "feature_approximated",
            Self::OpaqueReasoningDropped => "opaque_reasoning_dropped",
            Self::HostedToolRemoved => "hosted_tool_removed",
        }
    }
}

/// Why generation stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    Pause,
    Refusal,
    ContentFilter,
    ContextExceeded,
}

/// Token usage, as reported by the provider or estimated by the gateway.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub input_tokens: u64,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cache_write_ttl_seconds: Option<u32>,
    pub output_tokens: u64,
    pub reasoning_tokens: Option<u64>,
    /// Non-token units (images, seconds of audio, searches...).
    pub units: Option<BTreeMap<String, serde_json::Number>>,
    pub source: UsageSource,
}

/// Origin of the usage numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Provider,
    Estimated,
}

#[cfg(test)]
mod tests {
    use super::without_indices;

    #[test]
    fn fields_lose_their_indices() {
        assert_eq!(
            without_indices("messages[12].content[3]"),
            "messages[].content[]"
        );
        assert_eq!(without_indices("tools[0].strict"), "tools[].strict");
        assert_eq!(without_indices("generation.seed"), "generation.seed");
        assert_eq!(without_indices("a[x1].b[2"), "a[x1].b[2");
        assert_eq!(without_indices("a[x].b[]"), "a[x].b[]");
        assert_eq!(without_indices("[7][]"), "[][]");
    }
}
