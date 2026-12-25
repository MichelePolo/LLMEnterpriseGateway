//! Streaming events of the canonical model.

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::{
    CanonicalError, ContentBlock, Extensions, InputKind, ProviderOrigin, StopReason, Usage, Warning,
};

/// One event of a canonical stream. A stream starts with `response_start` and ends
/// with `response_end` or `error`.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StreamEvent {
    ResponseStart {
        id: String,
        model: String,
        deployment: Option<ProviderOrigin>,
    },
    BlockStart {
        choice: Option<u32>,
        index: u32,
        block: BlockHeader,
    },
    TextDelta {
        choice: Option<u32>,
        index: u32,
        text: String,
    },
    ToolInputDelta {
        choice: Option<u32>,
        index: u32,
        raw: String,
    },
    ReasoningDelta {
        choice: Option<u32>,
        index: u32,
        text: String,
    },
    ReasoningSummaryDelta {
        choice: Option<u32>,
        index: u32,
        summary_index: u32,
        text: String,
    },
    OpaqueDelta {
        choice: Option<u32>,
        index: u32,
        signature: Option<String>,
        encrypted: Option<String>,
    },
    /// Carries the complete block, equal to the sum of its deltas.
    BlockEnd {
        choice: Option<u32>,
        index: u32,
        block: ContentBlock,
    },
    Usage {
        usage: Usage,
    },
    Keepalive,
    /// Extension values of a choice from one provider chunk, since 0.2.2: right before the
    /// deltas of the same chunk (docs/spec/canonical-model.md#extensions).
    Extension {
        choice: Option<u32>,
        ext: Extensions,
    },
    ChoiceEnd {
        choice: Option<u32>,
        stop_reason: StopReason,
    },
    ResponseEnd {
        usage: Usage,
        warnings: Option<Vec<Warning>>,
    },
    Error {
        error: CanonicalError,
    },
}

/// Header of a block announced by `block_start`.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockHeader {
    #[serde(rename = "type")]
    pub kind: BlockKind,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub namespace: Option<String>,
    pub input_kind: Option<InputKind>,
    pub item_id: Option<String>,
    pub tool: Option<String>,
}

/// Block types that can be streamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Text,
    ToolUse,
    Reasoning,
    RedactedReasoning,
    HostedToolCall,
    HostedToolResult,
    Refusal,
}
