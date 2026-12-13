//! Redaction of personal data and secrets in recorded payloads (ADR-0005, ADR-0025).
//!
//! Runs on the node, before a payload is written to disk or leaves the process. Each
//! match is replaced with `[REDACTED:<rule>]`. Card numbers must pass the Luhn check and
//! IBANs the ISO 7064 checksum, so ordinary numbers stay as they are. In JSON only string
//! values are redacted, never keys.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// Replacements per rule.
pub type Counts = BTreeMap<&'static str, u64>;

struct Rule {
    name: &'static str,
    re: Regex,
    /// Returns the part of the match to replace (start, end within the match), or `None`
    /// to keep the match as it is.
    check: fn(&str) -> Option<(usize, usize)>,
}

fn whole(s: &str) -> Option<(usize, usize)> {
    Some((0, s.len()))
}

fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                *d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn card(s: &str) -> Option<(usize, usize)> {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    ((13..=19).contains(&digits.len()) && luhn(&digits)).then_some((0, s.len()))
}

fn iban_valid(compact: &str) -> bool {
    if !(15..=34).contains(&compact.len()) {
        return false;
    }
    let (head, tail) = compact.split_at(4);
    let mut rem: u32 = 0;
    for c in tail.chars().chain(head.chars()) {
        let v = match c.to_digit(36) {
            Some(v) => v,
            None => return false,
        };
        // Letters count as two digits (A = 10 ... Z = 35).
        rem = if v >= 10 {
            (rem * 100 + v) % 97
        } else {
            (rem * 10 + v) % 97
        };
    }
    rem == 1
}

/// The longest prefix of the match that is a valid IBAN: the pattern can run into the
/// next word when it is in capitals.
fn iban(s: &str) -> Option<(usize, usize)> {
    let mut ends = Vec::new();
    let mut compact = String::new();
    for (i, c) in s.char_indices() {
        if c.is_ascii_alphanumeric() {
            compact.push(c);
            ends.push(i + c.len_utf8());
        }
    }
    (15..=compact.len())
        .rev()
        .find(|n| iban_valid(&compact[..*n]))
        .map(|n| (0, ends[n - 1]))
}

fn phone(s: &str) -> Option<(usize, usize)> {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    (8..=15).contains(&digits).then_some((0, s.len()))
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |name, pattern: &str, check| Rule {
        name,
        re: Regex::new(pattern).expect("static redaction pattern"),
        check,
    };
    vec![
        rule(
            "secret",
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----(?s:.)*?-----END [A-Z ]*PRIVATE KEY-----",
            whole,
        ),
        rule(
            "secret",
            r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}",
            whole,
        ),
        rule("secret", r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{16,}", whole),
        rule(
            "secret",
            concat!(
                r"\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|lgw_[A-Za-z0-9_]{20,}",
                r"|AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,}",
                r"|xox[abprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{35}|glpat-[A-Za-z0-9_-]{20,})"
            ),
            whole,
        ),
        rule(
            "email",
            r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b",
            whole,
        ),
        rule("iban", r"\b[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){11,30}\b", iban),
        rule("card", r"\b(?:[0-9][ -]?){12,18}[0-9]\b", card),
        rule(
            "phone",
            r"\+[0-9]{1,3}(?:[ .-]?\(?[0-9]{1,4}\)?){2,5}[0-9]",
            phone,
        ),
    ]
});

/// `s` with every match replaced; `None` when nothing matched.
pub fn redact_str(s: &str, counts: &mut Counts) -> Option<String> {
    let mut out: Option<String> = None;
    for rule in RULES.iter() {
        let current = out.as_deref().unwrap_or(s);
        let mut hits = 0;
        let replaced = rule.re.replace_all(current, |c: &Captures| {
            let m = &c[0];
            match (rule.check)(m) {
                Some((a, b)) => {
                    hits += 1;
                    format!("{}[REDACTED:{}]{}", &m[..a], rule.name, &m[b..])
                }
                None => m.to_string(),
            }
        });
        if hits > 0 {
            *counts.entry(rule.name).or_default() += hits;
            out = Some(replaced.into_owned());
        }
    }
    out
}

/// Redacts every string value of `v`, in place.
pub fn redact_value(v: &mut Value, counts: &mut Counts) {
    match v {
        Value::String(s) => {
            if let Some(r) = redact_str(s, counts) {
                *s = r;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| redact_value(x, counts)),
        Value::Object(o) => o.values_mut().for_each(|x| redact_value(x, counts)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn r(s: &str) -> (String, Counts) {
        let mut c = Counts::new();
        let out = redact_str(s, &mut c).unwrap_or_else(|| s.to_string());
        (out, c)
    }

    #[test]
    fn personal_data_is_replaced() {
        let (out, c) = r("Scrivi a mario.rossi@example.it o chiama +39 347 123 4567.");
        assert_eq!(out, "Scrivi a [REDACTED:email] o chiama [REDACTED:phone].");
        assert_eq!((c["email"], c["phone"]), (1, 1));
        let (out, _) = r("IBAN IT60 X054 2811 1010 0000 0123 456 PER FAVORE");
        assert_eq!(out, "IBAN [REDACTED:iban] PER FAVORE");
        let (out, _) = r("carta 4111 1111 1111 1111 scade");
        assert_eq!(out, "carta [REDACTED:card] scade");
    }

    #[test]
    fn checksums_keep_ordinary_numbers() {
        // Fails Luhn: an order number, not a card.
        assert_eq!(
            r("ordine 1234 5678 9012 3456").0,
            "ordine 1234 5678 9012 3456"
        );
        // Wrong IBAN checksum.
        assert_eq!(
            r("IT61X0542811101000000123456").0,
            "IT61X0542811101000000123456"
        );
        assert_eq!(r("versione 2.4.1 del 12/12").0, "versione 2.4.1 del 12/12");
    }

    #[test]
    fn secrets_are_replaced() {
        let (out, c) = r(
            "key sk-ant-api03-abcdefghijklmnopqrstuvwxyz and Authorization: Bearer abcdefghijklmnopqrstu",
        );
        assert_eq!(
            out,
            "key [REDACTED:secret] and Authorization: [REDACTED:secret]"
        );
        assert_eq!(c["secret"], 2);
        let (out, _) = r("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----!");
        assert_eq!(out, "[REDACTED:secret]!");
        assert_eq!(r("AKIAABCDEFGHIJKLMNOP").0, "[REDACTED:secret]");
    }

    #[test]
    fn json_strings_only() {
        let mut v = json!({"a@b.it": "x", "messages": [{"content": "mail a@b.it"}], "n": 4111111111111111u64});
        let mut c = Counts::new();
        redact_value(&mut v, &mut c);
        assert_eq!(v["messages"][0]["content"], "mail [REDACTED:email]");
        assert!(v.get("a@b.it").is_some());
        assert_eq!(v["n"], 4111111111111111u64);
    }
}
