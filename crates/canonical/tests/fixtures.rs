//! Contract tests: every canonical fixture in `spec/fixtures/canonical/0.2` must
//! (1) validate against the JSON Schema in `spec/schemas/canonical/0.2` and
//! (2) round-trip through the Rust types without losing or adding anything.
//! Streams are also checked for the ordering invariants of the canonical model.
//! This is the Rust counterpart of `spec/tools/validate_canonical.py`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ContentBlock, EmbeddingRequest,
    EmbeddingResponse, StreamEvent,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Canonical fixture files, with the schema kind taken from the file name.
fn canonical_fixtures() -> Vec<(String, PathBuf)> {
    let dir = repo_root().join("spec/fixtures/canonical/0.2");
    let mut out = Vec::new();
    for case in fs::read_dir(&dir).expect("fixtures dir") {
        let case = case.unwrap().path();
        if !case.is_dir() {
            continue;
        }
        for file in fs::read_dir(&case).unwrap() {
            let file = file.unwrap().path();
            let name = file.file_name().unwrap().to_string_lossy().to_string();
            if let Some(rest) = name.strip_prefix("canonical.")
                && name.ends_with(".json")
            {
                let kind = rest.split('.').next().unwrap().to_string();
                out.push((kind, file));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    assert!(
        out.len() >= 10,
        "too few fixtures found in {}",
        dir.display()
    );
    out
}

fn validators() -> BTreeMap<&'static str, jsonschema::Validator> {
    let dir = repo_root().join("spec/schemas/canonical/0.2");
    let mut registry = jsonschema::Registry::new();
    let mut by_file = BTreeMap::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let schema = read_json(&path);
        let id = schema["$id"].as_str().expect("$id").to_string();
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        registry = registry.add(id, schema.clone()).expect("schema resource");
        by_file.insert(file, schema);
    }
    let registry = registry.prepare().expect("schema registry");
    let build = |file: &str| {
        jsonschema::options()
            .with_registry(&registry)
            .build(&by_file[file])
            .unwrap_or_else(|e| panic!("{file}: {e}"))
    };
    BTreeMap::from([
        ("request", build("request.schema.json")),
        ("response", build("response.schema.json")),
        ("stream", build("stream.schema.json")),
        ("error", build("error.schema.json")),
        ("embedding-request", build("embedding-request.schema.json")),
        (
            "embedding-response",
            build("embedding-response.schema.json"),
        ),
    ])
}

fn round_trip<T: DeserializeOwned + Serialize>(value: &Value) -> Result<(), String> {
    let typed: T = serde_json::from_value(value.clone()).map_err(|e| format!("decode: {e}"))?;
    let back = serde_json::to_value(&typed).map_err(|e| format!("encode: {e}"))?;
    if &back == value {
        Ok(())
    } else {
        Err(format!(
            "round trip changed the document\n expected: {value}\n   actual: {back}"
        ))
    }
}

#[test]
fn fixtures_validate_against_schema() {
    let validators = validators();
    let mut failures = Vec::new();
    for (kind, path) in canonical_fixtures() {
        let doc = read_json(&path);
        let validator = &validators[kind.as_str()];
        for err in validator.iter_errors(&doc) {
            failures.push(format!(
                "{}: {} at {}",
                path.display(),
                err,
                err.instance_path()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn fixtures_round_trip_through_rust_types() {
    let mut failures = Vec::new();
    for (kind, path) in canonical_fixtures() {
        let doc = read_json(&path);
        let result = match kind.as_str() {
            "request" => round_trip::<CanonicalRequest>(&doc),
            "response" => round_trip::<CanonicalResponse>(&doc),
            "stream" => round_trip::<Vec<StreamEvent>>(&doc),
            "error" => round_trip::<CanonicalError>(&doc),
            "embedding-request" => round_trip::<EmbeddingRequest>(&doc),
            "embedding-response" => round_trip::<EmbeddingResponse>(&doc),
            other => Err(format!("unknown fixture kind {other}")),
        };
        if let Err(e) = result {
            failures.push(format!("{}: {e}", path.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn streams_respect_ordering_invariants() {
    for (kind, path) in canonical_fixtures() {
        if kind != "stream" {
            continue;
        }
        let events: Vec<StreamEvent> = serde_json::from_value(read_json(&path)).unwrap();
        // Case 09 is a stream cut by a client disconnect: it must end with open blocks.
        let aborted = path
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n.to_string_lossy().starts_with("09-"));
        if let Err(e) = check_stream(&events, aborted) {
            panic!("{}: {e}", path.display());
        }
    }
}

#[derive(Default)]
struct Acc {
    text: String,
    raw: String,
    reasoning: String,
}

fn check_stream(events: &[StreamEvent], aborted: bool) -> Result<(), String> {
    use StreamEvent as E;
    if !matches!(events.first(), Some(E::ResponseStart { .. })) {
        return Err("first event is not response_start".into());
    }
    if !aborted && !matches!(events.last(), Some(E::ResponseEnd { .. } | E::Error { .. })) {
        return Err("last event is not response_end or error".into());
    }
    let mut open: BTreeMap<(u32, u32), (lgw_canonical::BlockKind, Acc)> = BTreeMap::new();
    let mut last_index: BTreeMap<u32, u32> = BTreeMap::new();
    let mut ended: BTreeSet<u32> = BTreeSet::new();
    for ev in &events[1..] {
        match ev {
            E::BlockStart {
                choice,
                index,
                block,
            } => {
                let ch = choice.unwrap_or(0);
                let expected = last_index.get(&ch).map_or(0, |i| i + 1);
                if *index != expected {
                    return Err(format!(
                        "block index {index} not consecutive in choice {ch}"
                    ));
                }
                last_index.insert(ch, *index);
                open.insert((ch, *index), (block.kind, Acc::default()));
            }
            E::TextDelta {
                choice,
                index,
                text,
            } => {
                acc(&mut open, *choice, *index)?.text.push_str(text);
            }
            E::ToolInputDelta { choice, index, raw } => {
                acc(&mut open, *choice, *index)?.raw.push_str(raw);
            }
            E::ReasoningDelta {
                choice,
                index,
                text,
            } => {
                acc(&mut open, *choice, *index)?.reasoning.push_str(text);
            }
            E::ReasoningSummaryDelta { choice, index, .. }
            | E::OpaqueDelta { choice, index, .. } => {
                acc(&mut open, *choice, *index)?;
            }
            E::BlockEnd {
                choice,
                index,
                block,
            } => {
                let key = (choice.unwrap_or(0), *index);
                let (_kind, a) = open
                    .remove(&key)
                    .ok_or(format!("block_end without block_start {key:?}"))?;
                match block {
                    ContentBlock::Text { text, .. } if !a.text.is_empty() && *text != a.text => {
                        return Err(format!("text of block {key:?} differs from its deltas"));
                    }
                    ContentBlock::ToolUse { input, .. }
                        if !a.raw.is_empty() && input.raw != a.raw =>
                    {
                        return Err(format!(
                            "tool input of block {key:?} differs from its deltas"
                        ));
                    }
                    ContentBlock::Reasoning { text, .. }
                        if !a.reasoning.is_empty()
                            && text.as_deref() != Some(a.reasoning.as_str()) =>
                    {
                        return Err(format!(
                            "reasoning of block {key:?} differs from its deltas"
                        ));
                    }
                    _ => {}
                }
            }
            E::ChoiceEnd { choice, .. } => {
                let ch = choice.unwrap_or(0);
                if open.keys().any(|(c, _)| *c == ch) {
                    return Err(format!("choice_end with open blocks in choice {ch}"));
                }
                if !ended.insert(ch) {
                    return Err(format!("choice_end repeated for choice {ch}"));
                }
            }
            E::ResponseEnd { .. } => {
                if !open.is_empty() {
                    return Err("response_end with open blocks".into());
                }
                if ended.is_empty() || last_index.keys().any(|c| !ended.contains(c)) {
                    return Err("response_end before every choice ended".into());
                }
            }
            E::Extension { choice, .. } => {
                let ch = choice.unwrap_or(0);
                if ended.contains(&ch) {
                    return Err(format!("extension after choice_end in choice {ch}"));
                }
            }
            E::ResponseStart { .. } => return Err("response_start repeated".into()),
            E::Usage { .. } | E::Keepalive | E::Error { .. } => {}
        }
    }
    if aborted && open.is_empty() {
        return Err("interrupted case without open blocks".into());
    }
    Ok(())
}

fn acc(
    open: &mut BTreeMap<(u32, u32), (lgw_canonical::BlockKind, Acc)>,
    choice: Option<u32>,
    index: u32,
) -> Result<&mut Acc, String> {
    let key = (choice.unwrap_or(0), index);
    open.get_mut(&key)
        .map(|(_, a)| a)
        .ok_or(format!("delta outside an open block {key:?}"))
}

#[test]
fn unknown_fields_are_rejected_inside_tagged_blocks() {
    let block = serde_json::json!({
        "type": "tool_use", "call_id": "c1", "name": "f",
        "input": {"kind": "json", "raw": "{}"}, "surprise": true
    });
    assert!(serde_json::from_value::<ContentBlock>(block).is_err());
    let text = serde_json::json!({"type": "text", "text": "hi", "surprise": 1});
    assert!(serde_json::from_value::<lgw_canonical::TextBlock>(text).is_err());
    let wrong = serde_json::json!({"type": "image", "text": "hi"});
    assert!(serde_json::from_value::<lgw_canonical::TextBlock>(wrong).is_err());
}
