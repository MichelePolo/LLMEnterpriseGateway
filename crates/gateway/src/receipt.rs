//! The receipt of a request (ADR-0054, docs/spec/inference-api.md#ricevuta): what the node
//! did with it, in the `x-gateway-receipt` header, an RFC 9651 Dictionary. It is on every
//! response that follows a plan, errors included; not on the errors that come before (key,
//! body, size, constraints header) nor on an admission refusal (rate limits, budgets).
//!
//! The signed receipt (ADR-0061, docs/spec/inference-api.md#ricevuta-firmata) says the same
//! facts to whoever does not trust the bearer: both come from [`Facts`].

use std::collections::BTreeSet;

use axum::http::HeaderValue;
use lgw_canonical::{ConstraintMode, Warning};
use lgw_config::signed_receipt::{BodyHash, Claims, MAX_WARNINGS, encode_salt, new_salt, sign};

use crate::metering::UsageRecord;
use crate::pipeline::wire_name;
use crate::receipt_key::Signing;

pub const HEADER: &str = "x-gateway-receipt";
/// The signed receipt.
pub const SIGNED_HEADER: &str = "x-gateway-receipt-jws";
/// The salt of the body hash of the signed receipt: only the client gets it.
pub const SALT_HEADER: &str = "x-gateway-receipt-salt";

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
    /// The installation, for the signed receipt (`installation.chat.issuer`).
    pub issuer: Option<String>,
    /// The signed receipt of the answer, once it is made: the usage event carries it.
    pub signed: Option<String>,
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
            self.0.insert((
                w.code.as_str(),
                w.field.as_deref().map(lgw_canonical::without_indices),
            ));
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

/// What a receipt says, plain or signed.
struct Facts<'a> {
    receipt: &'a Receipt,
    attempts: usize,
    local: bool,
    translated: bool,
    /// The last deployment tried, when the organization discloses it.
    deployment: Option<&'a str>,
    /// What the content rules found in the request, and how many entries are left out.
    guardrails: (Vec<String>, usize),
}

/// `None` when the record carries no receipt.
fn facts(record: &UsageRecord) -> Option<Facts<'_>> {
    let receipt = record.receipt.as_ref()?;
    let attempts = record.attempts.len();
    Some(Facts {
        receipt,
        attempts,
        // A failed attempt received the prompt too.
        local: record.attempts.iter().all(|a| a.local),
        translated: attempts > 0 && receipt.translated,
        deployment: record
            .attempts
            .last()
            .map(|a| a.deployment_id.as_str())
            .filter(|_| receipt.disclose),
        guardrails: lgw_guardrails::receipt_labels(&record.guardrails),
    })
}

/// The `guardrails` member with its separator, and `guardrails_omitted`; empty without
/// anything to say.
fn guardrails_member((labels, omitted): &(Vec<String>, usize)) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let listed: Vec<String> = labels.iter().map(|l| string(l)).collect();
    let mut out = format!(", guardrails=({})", listed.join(" "));
    if *omitted > 0 {
        out.push_str(&format!(", guardrails_omitted={omitted}"));
    }
    out
}

/// The `warnings` member, and `warnings_omitted` beyond [`MAX_WARNINGS`]. The labels are far
/// fewer, so this only bounds the header against a field that one day carried text of the
/// request.
fn warnings_member(w: &Warnings) -> String {
    let listed: Vec<String> = w.labels().take(MAX_WARNINGS).map(|l| string(&l)).collect();
    let mut out = format!("warnings=({})", listed.join(" "));
    if w.len() > MAX_WARNINGS {
        out.push_str(&format!(", warnings_omitted={}", w.len() - MAX_WARNINGS));
    }
    out
}

/// The header for `record`, once its last attempt is noted. `None` when the record carries
/// no receipt.
pub fn header(record: &UsageRecord) -> Option<HeaderValue> {
    let f = facts(record)?;
    let mut out = format!(
        "attempts={}, local={}, translated={}, mode={}, {}{}, config={}",
        f.attempts,
        boolean(f.local),
        boolean(f.translated),
        f.receipt.mode.as_str(),
        warnings_member(&f.receipt.warnings),
        guardrails_member(&f.guardrails),
        record.config_version,
    );
    if let Some(d) = f.deployment {
        out.push_str(&format!(", deployment={}", string(d)));
    }
    HeaderValue::from_str(&out).ok()
}

/// The signed receipt of `record` for a request with this body, and its salt. `None` when
/// the record carries no receipt, or when it cannot be signed: the log says why.
pub fn signed(
    record: &UsageRecord,
    body: &[u8],
    count_tokens: bool,
    with: &Signing,
) -> Option<(String, String)> {
    static NO_ISSUER: std::sync::Once = std::sync::Once::new();

    let f = facts(record)?;
    let Some(iss) = f.receipt.issuer.clone() else {
        NO_ISSUER.call_once(|| {
            tracing::warn!("the snapshot has no public address of the installation (installation.chat): receipts are not signed");
        });
        return None;
    };
    let salt = new_salt();
    let claims = Claims {
        iss,
        iat: crate::unix_now_i64(),
        jti: record.request_id.clone(),
        org: record.organization_id.clone(),
        prj: record.project_id.clone(),
        // The chat of the console has the id of a person in its place (`cht_`).
        key: Some(record.api_key_id.clone()).filter(|k| k.starts_with("key_")),
        model: record.model.clone(),
        dialect: wire_name(record.dialect),
        count_tokens: count_tokens.then_some(true),
        attempts: f.attempts,
        local: f.local,
        translated: f.translated,
        mode: f.receipt.mode.as_str().to_string(),
        // `sign` cuts them to what fits.
        warnings: f.receipt.warnings.labels().collect(),
        warnings_omitted: None,
        guardrails_omitted: Some(f.guardrails.1).filter(|n| *n > 0),
        guardrails: Some(f.guardrails.0).filter(|l| !l.is_empty()),
        config: record.config_version,
        deployment: f.deployment.map(str::to_string),
        constraints: record
            .constraints
            .as_ref()
            .and_then(|c| serde_json::to_value(c).ok()),
        body: BodyHash::new(&salt, body),
    };
    let jws = sign(claims, &with.kid, &with.key);
    if jws.is_none() {
        tracing::warn!(request_id = %record.request_id, "the signed receipt is too long even without warnings: not sent");
    }
    Some((jws?, encode_salt(&salt)))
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
        assert_eq!(member.matches("parameter_dropped").count(), MAX_WARNINGS);
        assert!(member.ends_with(", warnings_omitted=8"), "{member}");
        assert_eq!(warnings_member(&Warnings::default()), "warnings=()");
    }
}
