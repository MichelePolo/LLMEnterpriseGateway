//! The receipt of a request (ADR-0054, docs/spec/inference-api.md#ricevuta): what the node
//! did with it, in the `x-gateway-receipt` header, an RFC 9651 Dictionary. It is on every
//! response that follows a plan, errors included; not on the errors that come before (key,
//! body, size, constraints header) nor on an admission refusal (rate limits, budgets).

use axum::http::HeaderValue;
use lgw_canonical::{ConstraintMode, Warning};

use crate::metering::UsageRecord;
use crate::runtime::Target;

pub const HEADER: &str = "x-gateway-receipt";

/// What the receipt needs beyond the usage record. The record carries one once the node
/// computes a plan.
#[derive(Debug, Clone, Default)]
pub struct Receipt {
    pub mode: ConstraintMode,
    /// The organization discloses the deployment (`disclose_deployment_header`).
    pub disclose: bool,
    /// The last attempt answers in another dialect than the client's.
    pub translated: bool,
    /// The warnings born on the request in the last attempt.
    pub warnings: Vec<Warning>,
}

/// The header for `record`, counting `pending`, the attempt about to answer, as one more.
/// `None` when the record carries no receipt.
pub fn header(record: &UsageRecord, pending: Option<&Target>) -> Option<HeaderValue> {
    let r = record.receipt.as_ref()?;
    let attempts = record.attempts.len() + usize::from(pending.is_some());
    // A failed attempt received the prompt too.
    let local = record.attempts.iter().all(|a| a.local) && pending.is_none_or(|t| t.local);
    let last = pending
        .map(|t| t.deployment.id.as_str())
        .or_else(|| record.attempts.last().map(|a| a.deployment_id.as_str()));
    let mut out = format!(
        "attempts={attempts}, local={}, translated={}, mode={}, warnings=({}), config={}",
        boolean(local),
        boolean(attempts > 0 && r.translated),
        r.mode.as_str(),
        r.warnings
            .iter()
            .map(|w| string(&w.label()))
            .collect::<Vec<_>>()
            .join(" "),
        record.config_version,
    );
    if let Some(d) = last.filter(|_| r.disclose) {
        out.push_str(&format!(", deployment={}", string(d)));
    }
    HeaderValue::from_str(&out).ok()
}

fn boolean(b: bool) -> &'static str {
    if b { "?1" } else { "?0" }
}

/// An RFC 9651 String: printable ASCII with `"` and `\` escaped; any other character
/// becomes `?`, which keeps the header readable.
fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            _ => out.push('?'),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgw_canonical::WarningCode;

    #[test]
    fn strings_are_escaped_and_ascii() {
        assert_eq!(string(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(string("perché"), r#""perch?""#);
    }

    #[test]
    fn labels_carry_the_field_when_there_is_one() {
        let w = |field: Option<&str>| Warning {
            code: WarningCode::ParameterDropped,
            message: String::new(),
            field: field.map(str::to_string),
        };
        assert_eq!(
            w(Some("generation.seed")).label(),
            "parameter_dropped:generation.seed"
        );
        assert_eq!(w(None).label(), "parameter_dropped");
    }
}
