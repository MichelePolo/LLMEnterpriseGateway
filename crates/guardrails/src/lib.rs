//! Guardrails: rules on the content of requests and responses (ADR-0063).
//!
//! A rule looks for personal data and secrets, a pattern of the organization or a tool, and
//! flags the request, keeps it on premises or blocks it. It never changes the text and runs
//! in the process, without calling a model. The meaning of the rules is in
//! `docs/spec/guardrails.md` and in the reference evaluator `spec/tools/guardrails.py`; the
//! tests replay its vectors.
//!
//! Node and control plane share this crate, so the Admin API accepts exactly the rules a
//! node can run.

pub mod detectors;
mod engine;
mod rule;
mod text;

pub use detectors::Detector;
pub use engine::{
    GuardrailStream, Guardrails, Level, Patterns, blocked, label, no_local_destination,
    receipt_labels, stops,
};
pub use rule::{Check, MAX_PATTERN_CHARS, MAX_RULES, MAX_TOOLS, Reason, Rule, RuleError};
