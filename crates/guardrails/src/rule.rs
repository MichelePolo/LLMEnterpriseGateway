//! A content rule as the Admin API and the snapshot carry it
//! (`GuardrailRule` of `spec/schemas/guardrails/0.1`).

use lgw_spi::{FindingAction, FindingSide};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::Detector;

/// Limits of the contract, the same as in the JSON Schemas.
pub const MAX_RULES: usize = 32;
pub const MAX_PATTERN_CHARS: usize = 512;
pub const MAX_TOOLS: usize = 64;
const MAX_NAME_CHARS: usize = 48;
const MAX_TOOL_CHARS: usize = 128;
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
    #[error("a level has at most {MAX_RULES} rules")]
    TooManyRules,
    #[error("a name has lowercase letters, digits and dashes, at most {MAX_NAME_CHARS}")]
    Name,
    #[error("a rule looks at request, response or both, each once")]
    Sides,
    #[error("a rule with the action local can only look at requests")]
    LocalOnResponse,
    #[error("a rule has at least one detector, each once")]
    Detectors,
    #[error("a pattern has from 1 to {MAX_PATTERN_CHARS} characters")]
    PatternLength,
    #[error("a rule on tools has either allow or deny")]
    Tools,
    #[error(
        "a list has from 1 to {MAX_TOOLS} tools, each once: names of at most {MAX_TOOL_CHARS} characters without spaces, with * only at the end"
    )]
    ToolNames,
    #[error("the pattern does not compile: {0}")]
    Pattern(String),
    #[error("the pattern is too large once compiled")]
    PatternTooLarge,
    #[error("the pattern matches the empty text, so it would match everything")]
    PatternMatchesEmpty,
    #[error("another rule of this level has the same name")]
    DuplicateName,
}

impl RuleError {
    /// Whether the schema of the contract already excludes it. The others need the rules to
    /// be compiled or compared.
    pub fn is_shape(&self) -> bool {
        !matches!(
            self.reason,
            Reason::Pattern(_)
                | Reason::PatternTooLarge
                | Reason::PatternMatchesEmpty
                | Reason::DuplicateName
        )
    }

    /// JSON Pointer to the problem, from the object that has the `rules`.
    pub fn pointer(&self) -> String {
        let field = match self.reason {
            Reason::TooManyRules => return "/rules".into(),
            Reason::Name | Reason::DuplicateName => "name",
            Reason::Sides | Reason::LocalOnResponse => "on",
            Reason::Detectors => "check/detectors",
            Reason::Tools | Reason::ToolNames => "check",
            Reason::PatternLength
            | Reason::Pattern(_)
            | Reason::PatternTooLarge
            | Reason::PatternMatchesEmpty => "check/pattern",
        };
        format!("/rules/{}/{field}", self.rule)
    }
}

fn each_once<T: PartialEq>(items: &[T]) -> bool {
    let mut rest = items;
    while let [first, others @ ..] = rest {
        if others.contains(first) {
            return false;
        }
        rest = others;
    }
    !items.is_empty()
}

impl Rule {
    /// What the JSON Schema of the contract checks, except the limits of a pattern.
    pub(crate) fn check_shape(&self) -> Result<(), Reason> {
        let in_name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if self.name.len() > MAX_NAME_CHARS
            || !self.name.chars().all(in_name)
            || self.name.is_empty()
            || self.name.starts_with('-')
        {
            return Err(Reason::Name);
        }
        if !each_once(&self.on) {
            return Err(Reason::Sides);
        }
        if self.action == FindingAction::Local && self.on != [FindingSide::Request] {
            return Err(Reason::LocalOnResponse);
        }
        match &self.check {
            Check::Detectors { detectors } if !each_once(detectors) => Err(Reason::Detectors),
            Check::Tools { allow, deny } => match (allow, deny) {
                (Some(l), None) | (None, Some(l)) => {
                    let fits = l.len() <= MAX_TOOLS && each_once(l) && l.iter().all(|t| tool(t));
                    fits.then_some(()).ok_or(Reason::ToolNames)
                }
                _ => Err(Reason::Tools),
            },
            _ => Ok(()),
        }
    }
}

fn tool(name: &str) -> bool {
    let stem = name.strip_suffix('*').unwrap_or(name);
    (1..=MAX_TOOL_CHARS).contains(&name.chars().count())
        // U+FEFF is a space for the regular expressions of JSON Schema, not for Rust.
        && !stem.contains(|c: char| c == '*' || c == '\u{feff}' || c.is_whitespace())
}

/// Compiles a pattern with the limits of the contract. The node compiles exactly what the
/// Admin API accepted.
pub(crate) fn compile(pattern: &str) -> Result<Regex, Reason> {
    if !(1..=MAX_PATTERN_CHARS).contains(&pattern.chars().count()) {
        return Err(Reason::PatternLength);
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
