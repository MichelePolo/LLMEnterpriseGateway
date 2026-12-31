//! How long the content rules take, on the documents and the sources of this repository
//! (docs/development.md#tempi-dei-guardrail):
//!
//! `cargo run --release -p lgw-guardrails --example timing`

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lgw_canonical::{CanonicalRequest, Dialect, StreamEvent};
use lgw_guardrails::{Guardrails, Level, Patterns, Rule};
use lgw_spi::{FilterRequest, FindingLevel, RouteRequest, StreamInterceptor};
use serde_json::{Value, json};

const RUNS: usize = 200;

/// Text of the kind a coding CLI sends.
fn corpus() -> String {
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, out);
            } else if matches!(path.extension().and_then(|e| e.to_str()), Some("rs" | "md")) {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![];
    collect(&root.join("docs/spec"), &mut files);
    collect(&root.join("crates/gateway/src"), &mut files);
    files.sort();
    let texts = files.iter().map(|p| std::fs::read_to_string(p).unwrap());
    texts.collect()
}

/// The first `bytes` of `text`, up to a character.
fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn rules(rules: Value) -> Guardrails {
    let rules: Vec<Rule> = serde_json::from_value(rules).unwrap();
    let level = Level::compile(FindingLevel::Organization, &rules, &mut Patterns::default());
    Guardrails::new(vec![Arc::new(level.unwrap())])
}

/// Median and 95th percentile of `RUNS` runs, in milliseconds.
fn time(mut work: impl FnMut()) -> (f64, f64) {
    let mut times: Vec<f64> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            work();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    (times[RUNS / 2], times[RUNS * 95 / 100])
}

fn main() {
    let both = json!(["request", "response"]);
    let detectors = json!({"name": "all", "on": both, "action": "flag",
        "check": {"type": "detectors", "detectors": ["secret", "email", "iban", "card", "phone"]}});
    let pattern = |i: usize| {
        json!({"name": format!("p{i}"), "on": both, "action": "flag",
            "check": {"type": "pattern", "pattern": format!("(?i)progetto\\s+(aurora|borea){i}")}})
    };
    let mut all = vec![detectors.clone()];
    all.extend((0..10).map(pattern));
    let sets = [
        ("detectors", rules(json!([detectors]))),
        ("detectors and 10 patterns", rules(json!(all))),
    ];

    let text = corpus();
    println!("median and 95th percentile of {RUNS} runs, milliseconds");
    for (name, rules) in &sets {
        for bytes in [10_000, 100_000, 1_000_000] {
            // Messages of a few kilobytes, as in a conversation.
            let text = prefix(&text, bytes);
            let (mut rest, mut messages) = (text, vec![]);
            while !rest.is_empty() {
                let part = prefix(rest, 4_000);
                messages.push(json!({"role": "user", "content": part}));
                rest = &rest[part.len()..];
            }
            let body = json!({"model": "m", "messages": messages});
            let request: CanonicalRequest = serde_json::from_value(json!({
                "id": "req_1", "model": "m", "messages": [], "stream": false,
                "client": {"dialect": "chat_completions", "api_key_id": "key_1"},
            }))
            .unwrap();
            let (p50, p95) = time(|| {
                std::hint::black_box(rules.check_request(FilterRequest {
                    request: RouteRequest::Chat(&request),
                    dialect: Dialect::ChatCompletions,
                    body: &body,
                }));
            });
            println!(
                "{name}, request of {} KB: {p50:.3} {p95:.3}",
                text.len() / 1000
            );
        }
        // Fragments of a word, with the window already full.
        let mut stream = rules.stream().unwrap();
        let mut fragments = text.split_inclusive(' ').map(|w| StreamEvent::TextDelta {
            choice: None,
            index: 0,
            text: w.to_string(),
        });
        for e in fragments.by_ref().take(2_000) {
            stream.on_event(&e);
        }
        let (p50, p95) = time(|| {
            stream.on_event(&fragments.next().unwrap());
        });
        println!("{name}, fragment of a stream: {p50:.4} {p95:.4}");
    }
}
