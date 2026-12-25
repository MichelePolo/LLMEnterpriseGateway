//! The Chat Completions translation checked against the canonical contract cases in
//! `spec/fixtures/canonical/0.2`.

use std::collections::HashSet;
use std::path::PathBuf;

use lgw_canonical::{CanonicalRequest, CanonicalResponse, ContentBlock, StreamEvent};
use lgw_dialect_chat::egress::{self, Target};
use lgw_dialect_chat::ingress::{self, SseOut};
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

fn json(name: &str, file: &str) -> Value {
    serde_json::from_str(&case(name, file)).unwrap()
}

fn sse_data(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| {
            if d == "[DONE]" {
                Value::String("[DONE]".into())
            } else {
                serde_json::from_str(d).unwrap()
            }
        })
        .collect()
}

fn strip_created(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("created");
    }
    v
}

#[test]
fn ingress_requests_match_the_canonical_form() {
    for (name, expected) in [
        ("01-text-simple", "canonical.request.chat_completions.json"),
        (
            "04-parallel-tool-calls",
            "canonical.request.chat_completions.json",
        ),
        (
            "08-structured-output",
            "canonical.request.chat_completions.json",
        ),
        ("11-multiple-choices", "canonical.request.json"),
    ] {
        let want: CanonicalRequest = serde_json::from_value(json(name, expected)).unwrap();
        let (got, opts) = ingress::parse_request(
            &json(name, "chat_completions.request.json"),
            want.id.clone(),
            want.client.clone(),
        )
        .unwrap();
        assert_eq!(got, want, "{name}");
        assert!(
            opts.dropped_fields.is_empty(),
            "{name}: {:?}",
            opts.dropped_fields
        );
    }
}

#[test]
fn ingress_reports_unknown_fields() {
    let body = serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "logit_bias": {}});
    let want: CanonicalRequest = serde_json::from_value(json(
        "01-text-simple",
        "canonical.request.chat_completions.json",
    ))
    .unwrap();
    let (_, opts) = ingress::parse_request(&body, "r".into(), want.client).unwrap();
    assert_eq!(opts.dropped_fields, vec!["logit_bias".to_string()]);
}

#[test]
fn ingress_renders_the_response() {
    let resp: CanonicalResponse =
        serde_json::from_value(json("01-text-simple", "canonical.response.json")).unwrap();
    assert_eq!(
        strip_created(ingress::render_response(&resp, 0)),
        strip_created(json("01-text-simple", "chat_completions.response.json"))
    );
}

#[test]
fn ingress_renders_streams() {
    for name in ["02-text-streaming", "11-multiple-choices"] {
        let events: Vec<StreamEvent> =
            serde_json::from_value(json(name, "canonical.stream.json")).unwrap();
        let mut r = ingress::StreamRenderer::new(events_model(&events), 0, true);
        let got: Vec<Value> = events
            .iter()
            .flat_map(|e| r.on_event(e))
            .filter_map(|o| match o {
                SseOut::Data(v) => Some(strip_created(v)),
                SseOut::Done => Some(Value::String("[DONE]".into())),
                SseOut::Comment(_) => None,
            })
            .collect();
        let want: Vec<Value> = sse_data(&case(name, "chat_completions.stream.sse"))
            .into_iter()
            .map(strip_created)
            .collect();
        assert_eq!(got, want, "{name}");
    }
}

fn events_model(events: &[StreamEvent]) -> String {
    match &events[0] {
        StreamEvent::ResponseStart { model, .. } => model.clone(),
        e => panic!("first event is {e:?}"),
    }
}

#[test]
fn ingress_renders_errors() {
    let err = serde_json::from_value(json(
        "11-multiple-choices",
        "canonical.error.not-allowed.json",
    ))
    .unwrap();
    let (status, body) = ingress::render_error(&err);
    assert_eq!(status, 400);
    assert_eq!(
        body,
        json(
            "11-multiple-choices",
            "chat_completions.error.not-allowed.json"
        )
    );
}

#[test]
fn egress_translates_freeform_tools() {
    let req: CanonicalRequest =
        serde_json::from_value(json("05-freeform-apply-patch", "canonical.request.json")).unwrap();
    let out = egress::build_request(&req, "qwen-coder", Target::default()).unwrap();
    assert_eq!(
        out.body,
        json(
            "05-freeform-apply-patch",
            "chat_completions.provider-request.translated.json"
        )
    );
    assert!(out.freeform_tools.contains("apply_patch"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == lgw_canonical::WarningCode::FeatureApproximated)
    );
}

#[test]
fn egress_drops_reasoning_with_tools_where_the_pair_is_refused() {
    // OpenAI refuses reasoning_effort together with function tools on Chat Completions
    // (docs/spec/bifrost.md, rule 11). Case 07 has one tool and effort `high`.
    let mut req: CanonicalRequest = serde_json::from_value(json(
        "07-provider-switch-drops-opaque",
        "canonical.request.json",
    ))
    .unwrap();
    let openai = Target {
        reasoning: true,
        max_completion_tokens: true,
        no_reasoning_with_tools: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "gpt-5.4-nano", openai).unwrap();
    assert!(out.body.get("tools").is_some());
    assert!(out.body.get("reasoning_effort").is_none());
    assert!(out.warnings.iter().any(|w| {
        w.code == lgw_canonical::WarningCode::ParameterDropped
            && w.field.as_deref() == Some("reasoning")
    }));

    // A server that takes the pair keeps it.
    let ollama = Target {
        no_reasoning_with_tools: false,
        ..openai
    };
    let out = egress::build_request(&req, "gemma", ollama).unwrap();
    assert_eq!(out.body["reasoning_effort"], "high");

    // Without tools, OpenAI gets the reasoning too.
    req.tools = None;
    let out = egress::build_request(&req, "gpt-5.4-nano", openai).unwrap();
    assert_eq!(out.body["reasoning_effort"], "high");
}

#[test]
fn egress_parses_a_stream() {
    let want: Vec<StreamEvent> =
        serde_json::from_value(json("02-text-streaming", "canonical.stream.json")).unwrap();
    let StreamEvent::ResponseStart {
        id,
        model,
        deployment,
    } = &want[0]
    else {
        panic!()
    };
    let mut p = egress::StreamParser::new(
        id.clone(),
        model.clone(),
        deployment.clone().unwrap(),
        false,
        HashSet::new(),
    );
    let mut got = Vec::new();
    for chunk in sse_data(&case("02-text-streaming", "chat_completions.stream.sse")) {
        if chunk == "[DONE]" {
            got.extend(p.finish());
        } else {
            got.extend(p.on_chunk(&chunk));
        }
    }
    let want: Vec<StreamEvent> = want
        .into_iter()
        .filter(|e| *e != StreamEvent::Keepalive)
        .collect();
    assert_eq!(got, want);
}

#[test]
fn egress_parses_multiple_choices_and_tool_calls() {
    let origin = serde_json::from_value(
        serde_json::json!({"family": "openai_compatible", "deployment": "dep_x"}),
    )
    .unwrap();
    let mut p = egress::StreamParser::new("r".into(), "m".into(), origin, true, HashSet::new());
    let mut got = Vec::new();
    for chunk in sse_data(&case("11-multiple-choices", "chat_completions.stream.sse")) {
        if chunk != "[DONE]" {
            got.extend(p.on_chunk(&chunk));
        }
    }
    got.extend(p.finish());
    let texts: Vec<(Option<u32>, String)> = got
        .iter()
        .filter_map(|e| match e {
            StreamEvent::BlockEnd {
                choice,
                block: ContentBlock::Text { text, .. },
                ..
            } => Some((*choice, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            (Some(0), "Tigre".to_string()),
            (Some(1), "Micio".to_string())
        ]
    );
    assert!(matches!(got.last(), Some(StreamEvent::ResponseEnd { .. })));

    // A tool call split over three chunks, as Ollama and vLLM send it.
    let origin = serde_json::from_value(
        serde_json::json!({"family": "openai_compatible", "deployment": "dep_x"}),
    )
    .unwrap();
    let mut p = egress::StreamParser::new("r".into(), "m".into(), origin, false, HashSet::new());
    let chunks = [
        serde_json::json!({"choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": ""}}]}}]}),
        serde_json::json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "{\"city\":"}}]}}]}),
        serde_json::json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "function": {"arguments": "\"Rome\"}"}}]}, "finish_reason": "tool_calls"}]}),
    ];
    let mut events: Vec<StreamEvent> = chunks.iter().flat_map(|c| p.on_chunk(c)).collect();
    events.extend(p.finish());
    let end = events.iter().find_map(|e| match e {
        StreamEvent::BlockEnd {
            block: ContentBlock::ToolUse { input, call_id, .. },
            ..
        } => Some((call_id.clone(), input.raw.clone())),
        _ => None,
    });
    assert_eq!(
        end,
        Some(("call_1".to_string(), "{\"city\":\"Rome\"}".to_string()))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        StreamEvent::ChoiceEnd {
            stop_reason: lgw_canonical::StopReason::ToolUse,
            ..
        }
    )));
}

#[test]
fn egress_reports_truncated_streams() {
    let origin = serde_json::from_value(
        serde_json::json!({"family": "openai_compatible", "deployment": "dep_x"}),
    )
    .unwrap();
    let mut p = egress::StreamParser::new("r".into(), "m".into(), origin, false, HashSet::new());
    p.on_chunk(&serde_json::json!({"choices": [{"index": 0, "delta": {"content": "Ciao"}}]}));
    assert!(matches!(p.finish().last(), Some(StreamEvent::Error { .. })));
}

#[test]
fn egress_removes_hosted_tools() {
    // Codex declares OpenAI's web_search; Ollama and the other servers cannot run it.
    let mut req: CanonicalRequest =
        serde_json::from_value(json("05-freeform-apply-patch", "canonical.request.json")).unwrap();
    let web_search: lgw_canonical::ToolDefinition = serde_json::from_value(serde_json::json!(
        {"name": "web_search", "kind": "hosted", "hosted": {"tool": "web_search", "family": "openai"}}
    ))
    .unwrap();
    req.tools.as_mut().unwrap().push(web_search.clone());
    let out = egress::build_request(&req, "qwen-coder", Target::default()).unwrap();
    assert_eq!(out.body["tools"].as_array().unwrap().len(), 1);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == lgw_canonical::WarningCode::HostedToolRemoved)
    );

    // With no tool left, tool options go too: OpenAI refuses them alone.
    req.tools = Some(vec![web_search]);
    req.tool_choice = Some(lgw_canonical::ToolChoice::Mode(
        lgw_canonical::ToolChoiceMode::Auto,
    ));
    req.parallel_tool_calls = Some(true);
    let out = egress::build_request(&req, "qwen-coder", Target::default()).unwrap();
    for field in ["tools", "tool_choice", "parallel_tool_calls"] {
        assert!(out.body.get(field).is_none(), "{field}");
    }
}

#[test]
fn egress_reads_reasoning_details_when_the_plain_fields_are_missing() {
    // Bifrost's Gemini (v2.9.1): text only in `reasoning_details`, the signature beside it
    // and again in the call id, which is what comes back on the next turn.
    let body = serde_json::json!({"id": "g1", "choices": [{"index": 0, "finish_reason": "tool_calls",
        "message": {"role": "assistant", "content": null, "reasoning_details": [
            {"index": 0, "type": "reasoning.text", "text": "Penso "},
            {"index": 1, "type": "reasoning.text", "text": "al meteo."},
            {"id": "tool_call_get_weather", "index": 2, "type": "reasoning.encrypted", "signature": "c2ln"}],
        "tool_calls": [{"index": 0, "type": "function", "id": "get_weather_ts_c2ln",
            "function": {"name": "get_weather", "arguments": "{}"}}]}}]});
    let origin = lgw_canonical::ProviderOrigin {
        family: lgw_canonical::ProviderFamily::Google,
        deployment: "dep_g".into(),
        model: Some("gemini-3-flash-preview".into()),
    };
    let resp =
        egress::parse_response(&body, "req_1".into(), "m".into(), origin, &HashSet::new()).unwrap();
    let content = &resp.choices[0].output.content;
    assert_eq!(content.len(), 2, "{content:?}");
    assert!(matches!(&content[0],
        ContentBlock::Reasoning { text: Some(t), opaque: None, .. } if t == "Penso al meteo."));
    assert!(matches!(&content[1],
        ContentBlock::ToolUse { call_id, .. } if call_id == "get_weather_ts_c2ln"));
}

#[test]
fn egress_keeps_stop_for_grok_without_reasoning() {
    // Grok refuses `stop` only on reasoning models (docs/spec/bifrost.md, rule 12).
    let req: CanonicalRequest = serde_json::from_value(serde_json::json!({
        "id": "req_1", "model": "m", "stream": false,
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "generation": {"stop": ["END"]},
        "client": {"dialect": "chat_completions", "api_key_id": "key_1"}}))
    .unwrap();
    let xai = Target {
        max_completion_tokens: true,
        no_minimal_effort: true,
        no_penalties: true,
        no_stop_with_reasoning: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "grok-4.3", xai).unwrap();
    assert_eq!(out.body["stop"], serde_json::json!(["END"]));
    assert!(out.warnings.is_empty());
    let reasoning = Target {
        reasoning: true,
        ..xai
    };
    let out = egress::build_request(&req, "grok-4.3", reasoning).unwrap();
    assert!(out.body.get("stop").is_none());
    assert_eq!(out.warnings[0].field.as_deref(), Some("generation.stop"));
}

#[test]
fn egress_sends_verbosity_and_the_cache_key_to_openai_and_never_the_service_tier() {
    // docs/spec/canonical-mappings.md: verbosity changes the answer, so where it cannot go
    // it is a warning; the cache key changes what is cached, so it goes without one; the
    // service tier changes the price and is never translated.
    let req: CanonicalRequest = serde_json::from_value(serde_json::json!({
        "id": "req_1", "model": "m", "stream": false,
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "generation": {"verbosity": "low", "service_tier": "priority"},
        "cache": {"key": "session-1"},
        "client": {"dialect": "chat_completions", "api_key_id": "key_1",
            "metadata": {"team": "ricerca"}}}))
    .unwrap();
    let dropped = |warnings: &[lgw_canonical::Warning]| {
        let mut fields: Vec<_> = warnings.iter().filter_map(|w| w.field.clone()).collect();
        fields.sort();
        fields
    };

    let openai = Target {
        max_completion_tokens: true,
        verbosity_and_cache_key: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "gpt-5.4-nano", openai).unwrap();
    assert_eq!(out.body["verbosity"], "low");
    assert_eq!(out.body["prompt_cache_key"], "session-1");
    for absent in ["service_tier", "metadata"] {
        assert!(out.body.get(absent).is_none(), "{absent}");
    }
    assert_eq!(dropped(&out.warnings), ["generation.service_tier"]);

    let ollama = Target::default();
    let out = egress::build_request(&req, "gemma", ollama).unwrap();
    for absent in ["verbosity", "prompt_cache_key", "service_tier", "metadata"] {
        assert!(out.body.get(absent).is_none(), "{absent}");
    }
    assert_eq!(
        dropped(&out.warnings),
        ["generation.service_tier", "generation.verbosity"]
    );
}
