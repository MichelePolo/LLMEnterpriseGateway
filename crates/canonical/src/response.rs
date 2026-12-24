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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub index: u32,
    /// Always an assistant message.
    pub output: Message,
    pub stop_reason: StopReason,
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

/// Warning codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    ParameterDropped,
    FeatureApproximated,
    OpaqueReasoningDropped,
    HostedToolRemoved,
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

impl Warning {
    /// `code:field`, or `code` without a field: the form of the receipt and of the
    /// errors (docs/spec/inference-api.md#ricevuta).
    pub fn label(&self) -> String {
        match &self.field {
            Some(f) => format!("{}:{f}", self.code.as_str()),
            None => self.code.as_str().to_string(),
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
