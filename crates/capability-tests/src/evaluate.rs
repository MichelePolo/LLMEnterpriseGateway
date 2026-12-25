//! How a request of a probe is judged (docs/spec/capability-tests.md#come-si-valuta), in
//! this order, the first rule that decides wins:
//!
//! 1. a condition of the node (budget, cost cap, snapshot, expiry...);
//! 2. a `parameter_dropped` warning on a field of the probe's feature, before sending;
//! 3. a canonical error, also inside a stream, by category;
//! 4. a stream without `response_end`, or tool argument fragments that do not give the
//!    final call;
//! 5. the same warning on the response;
//! 6. a refusal, the content filter, a context too small;
//! 7. the condition of the probe on the first choice: when it fails and the output limit
//!    stopped the answer, the model had no room to finish (`truncated`).

use std::collections::{BTreeMap, BTreeSet};

use lgw_canonical::{
    CanonicalError, CanonicalResponse, ContentBlock, ErrorCategory, InputKind, StopReason,
    StreamEvent, Usage, Warning, WarningCode, without_indices,
};
use serde_json::Value;

use crate::{Code, Color, Outcome, Probe, ProbeName, Verdict};

/// The function the tool probes ask the model to call, and the value it must pass.
const TOOL_NAME: &str = "record_number";
const TOOL_VALUE: f64 = 7.0;

/// What a node saw for one request of a probe.
#[derive(Debug, Clone, Default)]
pub struct Observation {
    /// A condition of the node stopped the request before it was sent.
    pub node: Option<Code>,
    /// The warnings born on the request (SPI `request_warnings`).
    pub request_warnings: Vec<Warning>,
    /// What came back; `None` when the request was not sent.
    pub seen: Option<Seen>,
}

#[derive(Debug, Clone)]
pub enum Seen {
    Response(Box<CanonicalResponse>),
    Stream(Vec<StreamEvent>),
    Error(CanonicalError),
}

/// The verdict of a canonical error.
pub fn category(c: ErrorCategory) -> Verdict {
    use ErrorCategory as E;
    match c {
        E::InvalidRequest => Code::RejectedByProvider,
        E::UnsupportedFeature => Code::DroppedByAdapter,
        E::Authentication | E::Permission => Code::Credentials,
        E::NotFound => Code::ModelNotFound,
        E::RateLimited | E::QuotaExceeded => Code::RateLimited,
        E::Timeout => Code::Timeout,
        E::ProviderError | E::ProviderOverloaded | E::Internal => Code::ProviderError,
        E::ContextExceeded => Code::ContextExceeded,
        E::ContentFilter => Code::Refused,
    }
    .verdict()
}

/// Whether a warning means that the gateway dropped the feature of the probe: code
/// `parameter_dropped`, and no field, or one of the probe's fields or a field inside one
/// of them. The field is compared without its indices (`messages[0].content[1]` is
/// `messages[].content[]`), as the adapters write them with. Other warnings, like an
/// approximated parameter or a dropped temperature, are recorded and decide nothing.
pub fn is_feature(warning: &Warning, fields: &[String]) -> bool {
    if warning.code != WarningCode::ParameterDropped {
        return false;
    }
    let Some(field) = warning.field.as_deref() else {
        return true;
    };
    let field = without_indices(field);
    fields.iter().any(|f| {
        field == *f
            || field
                .strip_prefix(f.as_str())
                .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('['))
    })
}

/// The first choice of an answer, as the probe looks at it.
struct Answer {
    content: Vec<ContentBlock>,
    stop: StopReason,
    usage: Usage,
    warnings: Vec<Warning>,
}

impl Answer {
    /// `None` for a response without choices, which says nothing about the capability.
    fn of(response: &CanonicalResponse) -> Option<Self> {
        let choice = response.choices.first()?;
        Some(Answer {
            content: choice.output.content.clone(),
            stop: choice.stop_reason,
            usage: response.usage.clone(),
            warnings: response.warnings.clone().unwrap_or_default(),
        })
    }
}

/// A canonical stream as an answer: the blocks of `block_end` in order, the stop reason of
/// `choice_end`, the usage and warnings of `response_end`. `Err` when the stream decides by
/// itself: an error, no end, fragments that do not give the final call.
fn reassemble(events: &[StreamEvent]) -> Result<Answer, Verdict> {
    let mut blocks: BTreeMap<u32, ContentBlock> = BTreeMap::new();
    let mut deltas: BTreeMap<u32, String> = BTreeMap::new();
    let mut stop = None;
    let mut end = None;
    for e in events {
        match e {
            StreamEvent::Error { error } => return Err(category(error.category)),
            StreamEvent::ToolInputDelta { choice, index, raw } if choice.unwrap_or(0) == 0 => {
                deltas.entry(*index).or_default().push_str(raw);
            }
            StreamEvent::BlockEnd {
                choice,
                index,
                block,
            } if choice.unwrap_or(0) == 0 => {
                blocks.insert(*index, block.clone());
            }
            StreamEvent::ChoiceEnd {
                choice,
                stop_reason,
            } if choice.unwrap_or(0) == 0 => stop = Some(*stop_reason),
            StreamEvent::ResponseEnd { usage, warnings } => end = Some((usage, warnings)),
            _ => {}
        }
    }
    let Some((usage, warnings)) = end else {
        return Err(Code::StreamInterrupted.verdict());
    };
    for (index, raw) in &deltas {
        match blocks.get(index) {
            Some(ContentBlock::ToolUse { input, .. }) if input.raw == *raw => {}
            _ => return Err(Code::StreamMismatch.verdict()),
        }
    }
    Ok(Answer {
        content: blocks.into_values().collect(),
        stop: stop.unwrap_or(StopReason::EndTurn),
        usage: usage.clone(),
        warnings: warnings.clone().unwrap_or_default(),
    })
}

/// JSON as RFC 8259 reads it: `serde_json` refuses `NaN` and `Infinity` already.
fn strict_json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

fn valid(schema: &Value, value: &Value) -> bool {
    jsonschema::validator_for(schema).is_ok_and(|v| v.is_valid(value))
}

/// The condition of the probe on the first choice.
fn condition(probe: &Probe, answer: &Answer, color: Option<Color>) -> Verdict {
    let template = &probe.requests[0].request;
    let text = || {
        answer
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>()
    };
    let code = match probe.name {
        ProbeName::Tools | ProbeName::StreamingTools => {
            let calls: Vec<_> = answer
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::ToolUse { name, input, .. } => Some((name, input)),
                    _ => None,
                })
                .collect();
            match calls.as_slice() {
                [] => Code::NoToolCall,
                [_, _, ..] => Code::ExtraToolCalls,
                [(name, _)] if name.as_str() != TOOL_NAME => Code::WrongTool,
                [(_, input)] => {
                    let schema = &template["tools"][0]["parameters"];
                    let value = (input.kind == InputKind::Json)
                        .then(|| strict_json(&input.raw))
                        .flatten();
                    match value {
                        Some(v) if valid(schema, &v) => {
                            if v["n"].as_f64() == Some(TOOL_VALUE) {
                                Code::Ok
                            } else {
                                Code::WrongValue
                            }
                        }
                        _ => Code::InvalidArguments,
                    }
                }
            }
        }
        ProbeName::StructuredOutput => match strict_json(&text()) {
            None => Code::InvalidJson,
            Some(v) if valid(&template["output_format"]["schema"], &v) => Code::Ok,
            Some(_) => Code::SchemaMismatch,
        },
        ProbeName::Vision => {
            let text = text().to_lowercase();
            let named: BTreeSet<&str> = text
                .split(|c: char| !c.is_ascii_lowercase())
                .filter(|w| Color::ALL.iter().any(|c| c.as_str() == *w))
                .collect();
            match color {
                Some(c) if named.len() == 1 && named.contains(c.as_str()) => Code::Ok,
                _ => Code::WrongColor,
            }
        }
        ProbeName::Reasoning => {
            let block = answer.content.iter().any(|b| {
                matches!(
                    b,
                    ContentBlock::Reasoning { .. } | ContentBlock::RedactedReasoning { .. }
                )
            });
            if block || answer.usage.reasoning_tokens.unwrap_or(0) > 0 {
                Code::Ok
            } else {
                Code::NoReasoning
            }
        }
    };
    code.verdict()
}

/// The verdict of one request of a probe. `color` is the color of its image, for `vision`.
pub fn evaluate_one(probe: &Probe, observation: &Observation, color: Option<Color>) -> Verdict {
    if let Some(code) = observation.node {
        return (Outcome::Inconclusive, code);
    }
    let fields = &probe.feature_fields;
    let dropped = |warnings: &[Warning]| warnings.iter().any(|w| is_feature(w, fields));
    if dropped(&observation.request_warnings) {
        return Code::DroppedByAdapter.verdict();
    }
    let answer = match &observation.seen {
        // A request that was not sent without a reason of its own: nothing came back.
        None => return Code::ProviderError.verdict(),
        Some(Seen::Error(e)) => return category(e.category),
        Some(Seen::Stream(events)) => match reassemble(events) {
            Ok(a) => a,
            Err(v) => return v,
        },
        Some(Seen::Response(r)) => match Answer::of(r) {
            Some(a) => a,
            None => return Code::ProviderError.verdict(),
        },
    };
    if dropped(&answer.warnings) {
        return Code::DroppedByAdapter.verdict();
    }
    let refusal = answer
        .content
        .iter()
        .any(|b| matches!(b, ContentBlock::Refusal { .. }));
    if matches!(answer.stop, StopReason::Refusal | StopReason::ContentFilter) || refusal {
        return Code::Refused.verdict();
    }
    if answer.stop == StopReason::ContextExceeded {
        return Code::ContextExceeded.verdict();
    }
    let verdict = condition(probe, &answer, color);
    if verdict.0 == Outcome::Failed && answer.stop == StopReason::MaxTokens {
        return Code::Truncated.verdict();
    }
    verdict
}

/// The verdict of a probe: the worst of its requests, with the code of the first request
/// that has it. `None` without requests.
pub fn worst(verdicts: &[Verdict]) -> Option<Verdict> {
    let outcome = verdicts.iter().map(|v| v.0).min()?;
    verdicts.iter().find(|v| v.0 == outcome).copied()
}
