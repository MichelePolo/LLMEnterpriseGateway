//! A content rule as the Admin API and the snapshot carry it
//! (`GuardrailRule` of `spec/schemas/guardrails/0.1`).

use lgw_spi::{FindingAction, FindingSide};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::Detector;

/// Limits of the contract. The JSON Schemas check them too: here they protect a caller that
/// did not go through a schema.
pub const MAX_RULES: usize = 32;
pub const MAX_PATTERN_CHARS: usize = 512;
pub const MAX_TOOLS: usize = 64;
/// Memory a compiled pattern may take.
const MAX_COMPILED_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Unique in its level. Errors, receipts and events show it.
    pub name: String,
    pub check: Check,
    pub on: Vec<FindingSide>,
    pub action: FindingAction,
}

/// What a rule looks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Check {
    Detectors {
        detectors: Vec<Detector>,
    },
    Pattern {
        pattern: String,
    },
    /// Exactly one of the two lists.
    Tools {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deny: Option<Vec<String>>,
    },
}

/// Why a rule cannot be used. `rule` is its position in the list.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("rule {rule}: {reason}")]
pub struct RuleError {
    pub rule: usize,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Reason {
    #[error("the pattern does not compile: {0}")]
    Pattern(String),
    #[error("the pattern is too large once compiled")]
    PatternTooLarge,
    #[error("the pattern matches the empty text, so it would match everything")]
    PatternMatchesEmpty,
    #[error("another rule of this level has the same name")]
    DuplicateName,
    #[error("a rule with the action local can only look at requests")]
    LocalOnResponse,
    #[error("a rule on tools has either allow or deny")]
    Tools,
    #[error("the rule is over the limits of the contract")]
    Limits,
}

/// Compiles a pattern with the limits of the contract. The node compiles exactly what the
/// Admin API accepted.
pub(crate) fn compile(pattern: &str) -> Result<Regex, Reason> {
    if pattern.chars().count() > MAX_PATTERN_CHARS {
        return Err(Reason::Limits);
    }
    let re = RegexBuilder::new(pattern)
        .size_limit(MAX_COMPILED_BYTES)
        .build()
        .map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => Reason::PatternTooLarge,
            e => Reason::Pattern(e.to_string()),
        })?;
    if re.is_match("") {
        return Err(Reason::PatternMatchesEmpty);
    }
    Ok(re)
}
