//! Redaction of personal data and secrets in recorded payloads (ADR-0005, ADR-0025).
//!
//! Runs on the node, before a payload is written to disk or leaves the process. Each
//! match is replaced with `[REDACTED:<rule>]`. Card numbers must pass the Luhn check and
//! IBANs the ISO 7064 checksum, so ordinary numbers stay as they are. In JSON only string
//! values are redacted, never keys.

use std::collections::BTreeMap;

use lgw_guardrails::detectors::REDACTION;
use serde_json::Value;

/// Replacements per detector.
pub type Counts = BTreeMap<&'static str, u64>;

/// `s` with every match replaced; `None` when nothing matched.
pub fn redact_str(s: &str, counts: &mut Counts) -> Option<String> {
    let mut out: Option<String> = None;
    for search in REDACTION.iter() {
        let current = out.as_deref().unwrap_or(s);
        let found = search.find(current);
        if found.is_empty() {
            continue;
        }
        let name = search.detector.as_str();
        *counts.entry(name).or_default() += found.len() as u64;
        let mut redacted = String::with_capacity(current.len());
        let mut copied = 0;
        for (start, end) in found {
            redacted.push_str(&current[copied..start]);
            redacted.push_str(&format!("[REDACTED:{name}]"));
            copied = end;
        }
        redacted.push_str(&current[copied..]);
        out = Some(redacted);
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
        // The digits around a card do not hide it.
        let (out, _) = r("4111 1111 1111 1111 12/25, pratica 123456 5500-0000-0000-0004");
        assert_eq!(out, "[REDACTED:card] 12/25, pratica 123456 [REDACTED:card]");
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
