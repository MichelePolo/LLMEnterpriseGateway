//! The receipt of a request (ADR-0054, docs/spec/inference-api.md#ricevuta): what the node
//! did with it, in the `x-gateway-receipt` header, an RFC 9651 Dictionary. It is on every
//! response that follows a plan, errors included; not on the errors that come before (key,
//! body, size, constraints header) nor on an admission refusal (rate limits, budgets).

use std::collections::BTreeSet;

use axum::http::HeaderValue;
use lgw_canonical::{ConstraintMode, Warning};

use crate::metering::UsageRecord;
use crate::runtime::Target;

pub const HEADER: &str = "x-gateway-receipt";

/// The most warnings the header lists; `warnings_omitted` counts the others. The pairs
/// without indices are far fewer, so this only bounds the header against a field that
/// one day carried text of the request.
const MAX_LISTED: usize = 32;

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
    pub warnings: Warnings,
}

/// Warnings as the receipt, the usage event and `constraints_unsatisfiable` report them:
/// code and field without the message, the field without its indices
/// (`messages[].content[]`), each pair once, in a stable order.
///
/// The fields are paths the gateway builds, so without indices their number depends on the
/// code and not on the request: a long conversation that loses a reasoning block per turn
/// gives one pair, not one per turn (docs/security.md).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Warnings(BTreeSet<(&'static str, Option<String>)>);

impl Warnings {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Code and field of each pair.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, Option<&str>)> {
        self.0.iter().map(|(code, field)| (*code, field.as_deref()))
    }

    /// `code:field`, or `code` without a field.
    pub fn labels(&self) -> impl Iterator<Item = String> + '_ {
        self.iter().map(|(code, field)| match field {
            Some(f) => format!("{code}:{f}"),
            None => code.to_string(),
        })
    }

    pub fn merge(&mut self, other: &Warnings) {
        self.0.extend(other.0.iter().cloned());
    }

    /// `{code, field}` objects, as the usage event and the plan document carry them.
    pub fn to_json(&self) -> serde_json::Value {
        self.iter()
            .map(|(code, field)| match field {
                Some(f) => serde_json::json!({"code": code, "field": f}),
                None => serde_json::json!({"code": code}),
            })
            .collect()
    }
}

impl<'a> Extend<&'a Warning> for Warnings {
    fn extend<I: IntoIterator<Item = &'a Warning>>(&mut self, iter: I) {
        for w in iter {
            self.0
                .insert((w.code.as_str(), w.field.as_deref().map(without_indices)));
        }
    }
}

impl<'a> FromIterator<&'a Warning> for Warnings {
    fn from_iter<I: IntoIterator<Item = &'a Warning>>(iter: I) -> Self {
        let mut out = Self::default();
        out.extend(iter);
        out
    }
}

/// `messages[12].content[3]` becomes `messages[].content[]`; brackets with anything else
/// than digits stay as they are.
fn without_indices(field: &str) -> String {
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

/// The `warnings` member, and `warnings_omitted` beyond [`MAX_LISTED`].
fn warnings_member(w: &Warnings) -> String {
    let listed: Vec<String> = w.labels().take(MAX_LISTED).map(|l| string(&l)).collect();
    let mut out = format!("warnings=({})", listed.join(" "));
    if w.len() > MAX_LISTED {
        out.push_str(&format!(", warnings_omitted={}", w.len() - MAX_LISTED));
    }
    out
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
        "attempts={attempts}, local={}, translated={}, mode={}, {}, config={}",
        boolean(local),
        boolean(attempts > 0 && r.translated),
        r.mode.as_str(),
        warnings_member(&r.warnings),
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

    fn warning(code: WarningCode, field: Option<&str>) -> Warning {
        Warning {
            code,
            message: "the message stays in the log".into(),
            field: field.map(str::to_string),
        }
    }

    #[test]
    fn labels_carry_the_field_when_there_is_one() {
        let w: Warnings = [
            warning(WarningCode::ParameterDropped, Some("generation.seed")),
            warning(WarningCode::ParameterDropped, None),
        ]
        .iter()
        .collect();
        assert_eq!(
            w.labels().collect::<Vec<_>>(),
            ["parameter_dropped", "parameter_dropped:generation.seed"]
        );
    }

    #[test]
    fn fields_lose_their_indices() {
        assert_eq!(
            without_indices("messages[12].content[3]"),
            "messages[].content[]"
        );
        assert_eq!(without_indices("tools[0]"), "tools[]");
        assert_eq!(without_indices("generation.seed"), "generation.seed");
        assert_eq!(without_indices("a[x1].b[2"), "a[x1].b[2");
        assert_eq!(without_indices("[7][]"), "[][]");
    }

    #[test]
    fn many_warnings_of_one_kind_are_one_pair() {
        let many: Vec<Warning> = (0..10_000)
            .map(|i| {
                let field = format!("messages[{i}].content[{}]", i % 7);
                warning(WarningCode::OpaqueReasoningDropped, Some(&field))
            })
            .collect();
        let w: Warnings = many.iter().collect();
        assert_eq!(
            w.labels().collect::<Vec<_>>(),
            ["opaque_reasoning_dropped:messages[].content[]"]
        );
        assert_eq!(
            warnings_member(&w),
            r#"warnings=("opaque_reasoning_dropped:messages[].content[]")"#
        );
    }

    #[test]
    fn the_header_lists_at_most_32_warnings() {
        let many: Vec<Warning> = (0..40)
            .map(|i| {
                warning(
                    WarningCode::ParameterDropped,
                    Some(&format!("generation.p{i}")),
                )
            })
            .collect();
        let member = warnings_member(&many.iter().collect());
        assert_eq!(member.matches("parameter_dropped").count(), MAX_LISTED);
        assert!(member.ends_with(", warnings_omitted=8"), "{member}");
        assert_eq!(warnings_member(&Warnings::default()), "warnings=()");
    }
}
