//! `lgw field`: what `--field` does on the result of `lgw api`, on a JSON document read
//! from stdin (docs/spec/lgw.md). The guide saves a response once, for example the test
//! of a provider, and reads its values one by one without JSON tools on the host.

use std::io::{IsTerminal, Read, Stdin};

use serde_json::{Value, json};

use crate::cli::FieldArgs;
use crate::report::{Code, Command, Failure, Report};

/// A larger document is not a response of the Admin API.
const LIMIT: u64 = 16 * 1024 * 1024;

pub fn run(args: &FieldArgs, stdin: Stdin) -> Report {
    if stdin.is_terminal() {
        return Report::failure(
            Command::Field,
            Failure::new(
                Code::UsageInvalid,
                "Manca il documento JSON su stdin.",
                "Passa il file con <, per esempio: lgw field /catalog/0/id < prova.json",
            ),
        );
    }
    select(&args.pointer, stdin)
}

/// The value at `pointer` of the document `input` holds.
pub fn select(pointer: &str, input: impl Read) -> Report {
    let invalid = |message: &str| {
        Report::failure(
            Command::Field,
            Failure::new(
                Code::UsageInvalid,
                message,
                "Passa su stdin un file scritto da lgw api ... --field /body, e un puntatore che comincia con /.",
            ),
        )
    };
    if !(pointer.is_empty() || pointer.starts_with('/')) {
        return invalid("Un puntatore JSON è vuoto o comincia con /.");
    }
    let mut text = Vec::new();
    if input.take(LIMIT + 1).read_to_end(&mut text).is_err() {
        return invalid("Il documento su stdin non si legge.");
    }
    if text.len() as u64 > LIMIT {
        return invalid("Il documento su stdin supera 16 MiB.");
    }
    let Ok(document) = serde_json::from_slice::<Value>(&text) else {
        return invalid("Il documento su stdin non è JSON.");
    };
    match document.pointer(pointer) {
        Some(value) => {
            // Only the value, for the command after: a string without quotes.
            let text = match value {
                Value::String(s) => format!("{s}\n"),
                other => format!("{other}\n"),
            };
            Report::success(Command::Field, false, json!({ "value": value }), text)
        }
        None => Report::failure(
            Command::Field,
            Failure::new(
                Code::FieldMissing,
                format!("Il documento non ha il campo {pointer}."),
                "In un ciclo è la fine dell'elenco; altrimenti controlla il puntatore e il file.",
            )
            .with_details(json!({ "field": pointer })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST: &str = r#"{"ok": true, "catalog": [
        {"id": "qwen4:64k", "capabilities": {"tools": true, "context_window": 65536}},
        {"id": "hf.co/org/m", "capabilities": {}}
    ]}"#;

    #[test]
    fn a_value_prints_like_field() {
        let r = select("/catalog/0/id", TEST.as_bytes());
        assert_eq!(r.to_text().0, "qwen4:64k\n");
        assert_eq!(r.to_json()["result"], json!({"value": "qwen4:64k"}));
        // Compact JSON on one line; the order of the keys depends on serde_json's features,
        // which a workspace build unifies.
        let text = select("/catalog/0/capabilities", TEST.as_bytes())
            .to_text()
            .0;
        assert_eq!(text.lines().count(), 1);
        assert!(!text.contains(' '), "{text}");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value, json!({"tools": true, "context_window": 65536}));
        assert_eq!(select("/ok", TEST.as_bytes()).to_text().0, "true\n");
        // Escaped as RFC 6901 says: ~1 is a slash.
        let doc = r#"{"a/b": 1}"#;
        assert_eq!(select("/a~1b", doc.as_bytes()).to_text().0, "1\n");
    }

    #[test]
    fn the_end_of_an_array_is_field_missing_with_nothing_on_stdout() {
        let r = select("/catalog/2/id", TEST.as_bytes());
        let out = r.to_json();
        assert_eq!(out["error"]["code"], "field.missing");
        assert_eq!(out["error"]["details"]["field"], "/catalog/2/id");
        assert_eq!(out["exit_code"], 2);
        assert_eq!(r.to_text().0, "");
    }

    #[test]
    fn what_is_not_a_document_or_a_pointer_is_a_usage_error() {
        for (pointer, input) in [("/a", "not json"), ("a", "{}"), ("/a", "")] {
            let out = select(pointer, input.as_bytes()).to_json();
            assert_eq!(out["error"]["code"], "usage.invalid", "{pointer} {input}");
        }
        let big = vec![b' '; (LIMIT + 2) as usize];
        let out = select("", big.as_slice()).to_json();
        assert_eq!(out["error"]["code"], "usage.invalid");
    }
}
