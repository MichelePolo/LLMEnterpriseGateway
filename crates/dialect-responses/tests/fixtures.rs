//! The Responses translation checked against the canonical contract cases.

use std::path::PathBuf;

use lgw_canonical::{CanonicalRequest, ProviderFamily, ProviderOrigin};
use pretty_assertions::assert_eq;
use serde_json::Value;

fn case(name: &str, file: &str) -> String {
    let p: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "../../spec/fixtures/canonical/0.2",
        name,
        file,
    ]
    .iter()
    .collect();
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn client_requests_become_canonical() {
    let origin = ProviderOrigin {
        family: ProviderFamily::Openai,
        deployment: "dep_openai_main".into(),
        model: Some("gpt-x".into()),
    };
    for (name, expected) in [
        ("01-text-simple", "canonical.request.responses.json"),
        ("04-parallel-tool-calls", "canonical.request.responses.json"),
        ("05-freeform-apply-patch", "canonical.request.json"),
        (
            "06-reasoning-opaque-roundtrip",
            "canonical.request.responses.json",
        ),
        ("08-structured-output", "canonical.request.responses.json"),
        ("15-tool-namespaces", "canonical.request.json"),
    ] {
        let want: CanonicalRequest = serde_json::from_str(&case(name, expected)).unwrap();
        let body: Value = serde_json::from_str(&case(name, "responses.request.json")).unwrap();
        let got = lgw_dialect_responses::ingress::parse_request(
            &body,
            want.id.clone(),
            want.client.clone(),
            &origin,
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(got.request, want, "{name}");
        assert!(
            got.dropped_fields.is_empty(),
            "{name}: {:?}",
            got.dropped_fields
        );
    }
}

// ------------------------------------------------------------- translated mode

use lgw_canonical::{CanonicalResponse, StreamEvent};
use lgw_dialect_responses::render::{StreamRenderer, render_response};
use serde_json::json;

fn json_of(name: &str, file: &str) -> Value {
    serde_json::from_str(&case(name, file)).unwrap()
}

/// Drops what depends on the clock or is null, and gives item ids the fixtures' form
/// (`msg_02_0` -> `msg_02`).
fn normalized(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.into_iter()
                .filter(|(k, v)| k != "created_at" && !v.is_null())
                .map(|(k, v)| (k, normalized(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.into_iter().map(normalized).collect()),
        Value::String(s) if s.starts_with("msg_") => Value::String(s.trim_end_matches("_0").into()),
        v => v,
    }
}

fn sse(text: &str) -> Vec<(String, Value)> {
    text.split("\n\n")
        .filter(|e| !e.trim().is_empty())
        .map(|e| {
            let name = e.lines().find_map(|l| l.strip_prefix("event: ")).unwrap();
            let data = e.lines().find_map(|l| l.strip_prefix("data: ")).unwrap();
            (name.to_string(), serde_json::from_str(data).unwrap())
        })
        .collect()
}

fn rendered(renderer: &mut StreamRenderer, events: &[StreamEvent]) -> Vec<(String, Value)> {
    events
        .iter()
        .flat_map(|e| renderer.on_event(e))
        .map(|e| (e.event.to_string(), e.data))
        .collect()
}

#[test]
fn translated_responses_match_the_contract() {
    let resp: CanonicalResponse =
        serde_json::from_value(json_of("01-text-simple", "canonical.response.json")).unwrap();
    let got = render_response(&resp, "req_01", "chat-fast");
    assert_eq!(
        normalized(got),
        normalized(json_of("01-text-simple", "responses.response.json"))
    );
}

#[test]
fn translated_streams_match_the_contract() {
    let request: CanonicalRequest = serde_json::from_value(json_of(
        "01-text-simple",
        "canonical.request.responses.json",
    ))
    .unwrap();
    let events: Vec<StreamEvent> =
        serde_json::from_value(json_of("02-text-streaming", "canonical.stream.json")).unwrap();
    let mut renderer = StreamRenderer::new("req_02", &request);
    let got: Vec<(String, Value)> = rendered(&mut renderer, &events)
        .into_iter()
        .map(|(n, d)| (n, normalized(d)))
        .collect();
    let want: Vec<(String, Value)> = sse(&case("02-text-streaming", "responses.stream.sse"))
        .into_iter()
        .map(|(n, d)| (n, normalized(d)))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn tool_calls_become_function_and_custom_items() {
    // Case 05: apply_patch is a free-text tool, answered by Anthropic as a function.
    let request: CanonicalRequest =
        serde_json::from_value(json_of("05-freeform-apply-patch", "canonical.request.json"))
            .unwrap();
    let patch = "*** Begin Patch\n*** End Patch\n";
    let events: Vec<StreamEvent> = serde_json::from_value(json!([
        {"type": "response_start", "id": "x", "model": "claude-x"},
        {"type": "block_start", "index": 0, "block": {"type": "tool_use", "call_id": "call_1", "name": "read_file"}},
        {"type": "tool_input_delta", "index": 0, "raw": "{\"path\":"},
        {"type": "block_end", "index": 0, "block": {"type": "tool_use", "call_id": "call_1", "name": "read_file",
            "input": {"kind": "json", "raw": "{\"path\":\"a.rs\"}"}}},
        {"type": "block_start", "index": 1, "block": {"type": "tool_use", "call_id": "call_2", "name": "apply_patch"}},
        {"type": "block_end", "index": 1, "block": {"type": "tool_use", "call_id": "call_2", "name": "apply_patch",
            "input": {"kind": "text", "raw": patch}}},
        {"type": "choice_end", "stop_reason": "tool_use"},
        {"type": "response_end", "usage": {"input_tokens": 10, "cache_read_tokens": 90, "output_tokens": 5, "source": "provider"}},
    ]))
    .unwrap();
    let got = rendered(&mut StreamRenderer::new("req_05", &request), &events);
    let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "response.created",
            "response.in_progress",
            "response.output_item.added",
            "response.function_call_arguments.delta",
            "response.function_call_arguments.done",
            "response.output_item.done",
            "response.output_item.added",
            "response.custom_tool_call_input.delta",
            "response.custom_tool_call_input.done",
            "response.output_item.done",
            "response.completed",
        ]
    );
    for (i, (_, data)) in got.iter().enumerate() {
        assert_eq!(data["sequence_number"], i as u64);
    }
    assert_eq!(got[6].1["item"]["type"], "custom_tool_call");
    let done = &got[10].1["response"];
    assert_eq!(done["status"], "completed");
    assert_eq!(
        done["output"],
        json!([
            {"type": "function_call", "id": "fc_05_0", "call_id": "call_1", "name": "read_file",
                "arguments": "{\"path\":\"a.rs\"}", "status": "completed"},
            {"type": "custom_tool_call", "id": "ctc_05_1", "call_id": "call_2", "name": "apply_patch",
                "input": patch, "status": "completed"},
        ])
    );
    // Cached tokens are part of input_tokens in Responses.
    assert_eq!(
        done["usage"],
        json!({"input_tokens": 100, "input_tokens_details": {"cached_tokens": 90},
            "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 105})
    );

    // The same call in a complete response (case 05, translated by Anthropic).
    let resp: CanonicalResponse = serde_json::from_value(json_of(
        "05-freeform-apply-patch",
        "canonical.response.translated.json",
    ))
    .unwrap();
    let body = render_response(&resp, "req_05", "gpt-x-codex");
    assert_eq!(body["output"][0]["type"], "custom_tool_call");
    assert_eq!(body["status"], "completed");
}

#[test]
fn a_call_to_a_tool_in_a_namespace_names_its_namespace() {
    let resp: CanonicalResponse =
        serde_json::from_value(json_of("15-tool-namespaces", "canonical.response.json")).unwrap();
    let want = json!({"type": "function_call", "id": "fc_15_0", "call_id": "call_n2",
        "name": "search", "namespace": "mcp__github", "arguments": "{\"query\":\"foo\"}",
        "status": "completed"});
    assert_eq!(
        render_response(&resp, "req_15", "gpt-x-codex")["output"],
        json!([want])
    );

    let request: CanonicalRequest =
        serde_json::from_value(json_of("15-tool-namespaces", "canonical.request.json")).unwrap();
    let call = serde_json::to_value(&resp.choices[0].output.content[0]).unwrap();
    let events: Vec<StreamEvent> = serde_json::from_value(json!([
        {"type": "response_start", "id": "x", "model": "m"},
        {"type": "block_start", "index": 0, "block": {"type": "tool_use", "call_id": "call_n2",
            "name": "search", "namespace": "mcp__github"}},
        {"type": "block_end", "index": 0, "block": call},
        {"type": "choice_end", "stop_reason": "tool_use"},
        {"type": "response_end", "usage": resp.usage},
    ]))
    .unwrap();
    let got = rendered(&mut StreamRenderer::new("req_15", &request), &events);
    let items: Vec<&Value> = got.iter().filter_map(|(_, d)| d.get("item")).collect();
    assert_eq!(items.len(), 2, "added and done");
    assert!(items.iter().all(|i| i["namespace"] == "mcp__github"));
    assert_eq!(items[1], &want);
}

#[test]
fn truncation_and_errors_end_the_stream() {
    let request: CanonicalRequest = serde_json::from_value(json_of(
        "01-text-simple",
        "canonical.request.responses.json",
    ))
    .unwrap();
    let start: Vec<StreamEvent> = serde_json::from_value(json!([
        {"type": "response_start", "id": "x", "model": "m"},
        {"type": "block_start", "index": 0, "block": {"type": "text"}},
        {"type": "text_delta", "index": 0, "text": "Ciao"},
    ]))
    .unwrap();

    // Out of tokens: the open item is closed and the response is incomplete.
    let mut events = start.clone();
    events.extend(
        serde_json::from_value::<Vec<StreamEvent>>(json!([
            {"type": "choice_end", "stop_reason": "max_tokens"},
            {"type": "response_end", "usage": {"input_tokens": 1, "output_tokens": 1, "source": "provider"}},
        ]))
        .unwrap(),
    );
    let got = rendered(&mut StreamRenderer::new("req_t", &request), &events);
    let (name, last) = got.last().unwrap();
    assert_eq!(name, "response.incomplete");
    assert_eq!(
        last["response"]["incomplete_details"]["reason"],
        "max_output_tokens"
    );
    assert_eq!(last["response"]["output"][0]["content"][0]["text"], "Ciao");

    // A provider error after the first byte fails the response, and nothing follows.
    let mut events = start;
    events.extend(
        serde_json::from_value::<Vec<StreamEvent>>(json!([
            {"type": "error", "error": {"category": "provider_error", "retryable": true, "message": "upstream reset"}},
            {"type": "response_end", "usage": {"input_tokens": 1, "output_tokens": 1, "source": "provider"}},
        ]))
        .unwrap(),
    );
    let got = rendered(&mut StreamRenderer::new("req_e", &request), &events);
    let (name, last) = got.last().unwrap();
    assert_eq!(name, "response.failed");
    assert_eq!(
        last["response"]["error"],
        json!({"code": "provider_error", "message": "upstream reset"})
    );
    // The item that was still streaming is not part of the failed response.
    assert_eq!(last["response"]["output"], json!([]));
}

// ------------------------------------------------------------- towards OpenAI's Responses

use lgw_dialect_responses::egress::{StreamParser, Target, build_request, parse_response};

/// The deployment of the canonical cases.
fn case_origin(name: &str, file: &str) -> ProviderOrigin {
    serde_json::from_value(json_of(name, file)["deployment"].clone()).unwrap()
}

#[test]
fn canonical_requests_go_out_as_the_contract_requests() {
    for (name, canonical) in [
        ("01-text-simple", "canonical.request.responses.json"),
        ("04-parallel-tool-calls", "canonical.request.responses.json"),
        ("05-freeform-apply-patch", "canonical.request.json"),
        ("08-structured-output", "canonical.request.responses.json"),
    ] {
        let req: CanonicalRequest = serde_json::from_str(&case(name, canonical)).unwrap();
        let out = build_request(&req, &req.model, Target { reasoning: true })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(out.warnings.is_empty(), "{name}: {:?}", out.warnings);
        let mut want = json_of(name, "responses.request.json");
        // Encrypted reasoning is never asked for: the client of a translated response
        // never sees it, so it could not send it back.
        want.as_object_mut().unwrap().remove("include");
        // `strict` is always explicit: Responses takes a missing one as true.
        for t in want
            .get_mut("tools")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if t["type"] == "function" && t.get("strict").is_none() {
                t["strict"] = json!(false);
            }
        }
        assert_eq!(out.body, want, "{name}");
    }
}

#[test]
fn responses_become_canonical() {
    let mut want = json_of("01-text-simple", "canonical.response.json");
    let body = json_of("01-text-simple", "responses.response.json");
    let got = parse_response(
        &body,
        want["id"].as_str().unwrap().into(),
        want["model"].as_str().unwrap().into(),
        case_origin("01-text-simple", "canonical.response.json"),
    )
    .unwrap();
    // The provider's id is OpenAI's, not the one of the case (written for Anthropic).
    want["provider_response_id"] = json!("resp_01");
    assert_eq!(serde_json::to_value(got).unwrap(), want);
}

#[test]
fn streams_become_canonical() {
    let want: Vec<StreamEvent> = serde_json::from_str::<Vec<StreamEvent>>(&case(
        "02-text-streaming",
        "canonical.stream.json",
    ))
    .unwrap()
    .into_iter()
    // Keepalives are the gateway's, not the provider's.
    .filter(|e| *e != StreamEvent::Keepalive)
    .collect();
    let StreamEvent::ResponseStart {
        id,
        model,
        deployment: Some(origin),
    } = &want[0]
    else {
        panic!("the case starts with response_start")
    };
    let mut parser = StreamParser::new(id.clone(), model.clone(), origin.clone());
    let mut got: Vec<StreamEvent> = sse(&case("02-text-streaming", "responses.stream.sse"))
        .iter()
        .flat_map(|(_, data)| parser.on_event(data))
        .collect();
    got.extend(parser.finish());
    assert_eq!(got, want);
}
