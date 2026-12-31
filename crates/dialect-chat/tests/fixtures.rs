//! The Chat Completions translation checked against the canonical contract cases in
//! `spec/fixtures/canonical/0.2`.

use std::path::PathBuf;

use lgw_canonical::{CanonicalRequest, CanonicalResponse, ContentBlock, StreamEvent, ToolNames};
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
        ("13-logprobs", "canonical.request.json"),
        ("14-reasoning-content", "canonical.request.json"),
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
    for name in ["01-text-simple", "13-logprobs", "14-reasoning-content"] {
        let resp: CanonicalResponse =
            serde_json::from_value(json(name, "canonical.response.json")).unwrap();
        assert_eq!(
            strip_created(ingress::render_response(&resp, 0)),
            strip_created(json(name, "chat_completions.response.json")),
            "{name}"
        );
    }
}

#[test]
fn ingress_refuses_a_wrong_forwarded_value_as_a_known_field() {
    let want: CanonicalRequest = serde_json::from_value(json(
        "01-text-simple",
        "canonical.request.chat_completions.json",
    ))
    .unwrap();
    let body = serde_json::json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "top_logprobs": 21});
    let err = ingress::parse_request(&body, "r".into(), want.client).unwrap_err();
    assert_eq!(err.category, lgw_canonical::ErrorCategory::InvalidRequest);
    let (status, body) = ingress::render_error(&err);
    assert_eq!(status, 400);
    assert_eq!(body["error"]["code"], "invalid_request");
    assert_eq!(body["error"]["param"], "top_logprobs");
}

fn render(events: &[StreamEvent]) -> Vec<Value> {
    let mut r = ingress::StreamRenderer::new("m".into(), 0, false);
    events
        .iter()
        .flat_map(|e| r.on_event(e))
        .filter_map(|o| match o {
            SseOut::Data(v) => Some(v["choices"].clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn logprobs_wait_for_the_next_chunk_of_their_choice() {
    let lp = |t: &str| serde_json::json!({"content": [{"token": t, "logprob": -0.1, "bytes": []}]});
    let ext = |t: &str| {
        serde_json::from_value::<lgw_canonical::Extensions>(
            serde_json::json!({"chat_completions": {"logprobs": lp(t), "other": 1}}),
        )
        .unwrap()
    };
    let start = StreamEvent::ResponseStart {
        id: "r".into(),
        model: "m".into(),
        deployment: None,
    };
    let end = StreamEvent::ResponseEnd {
        usage: lgw_canonical::Usage {
            input_tokens: 1,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cache_write_ttl_seconds: None,
            output_tokens: 1,
            reasoning_tokens: None,
            units: None,
            source: lgw_canonical::UsageSource::Provider,
        },
        warnings: None,
    };
    // Before a choice_end: on the last chunk, with the finish reason.
    let got = render(&[
        start.clone(),
        StreamEvent::Extension {
            choice: None,
            ext: ext("a"),
        },
        StreamEvent::ChoiceEnd {
            choice: None,
            stop_reason: lgw_canonical::StopReason::EndTurn,
        },
        end.clone(),
    ]);
    assert_eq!(
        got,
        vec![
            serde_json::json!([{"index": 0, "delta": {}, "logprobs": lp("a"), "finish_reason": "stop"}])
        ]
    );
    // Two in a row, and one left at the end: each in a chunk of its own. Only the fields
    // the list declares come back.
    let got = render(&[
        start,
        StreamEvent::Extension {
            choice: Some(1),
            ext: ext("a"),
        },
        StreamEvent::Extension {
            choice: Some(1),
            ext: ext("b"),
        },
        end,
    ]);
    assert_eq!(
        got,
        vec![
            serde_json::json!([{"index": 1, "delta": {}, "logprobs": lp("a"), "finish_reason": null}]),
            serde_json::json!([{"index": 1, "delta": {}, "logprobs": lp("b"), "finish_reason": null}]),
        ]
    );
}

#[test]
fn ingress_renders_streams() {
    for name in [
        "02-text-streaming",
        "11-multiple-choices",
        "13-logprobs",
        "14-reasoning-content",
    ] {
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
    assert!(out.tools.is_freeform("apply_patch"));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == lgw_canonical::WarningCode::FeatureApproximated)
    );
}

#[test]
fn egress_flattens_namespaces_and_reads_them_back() {
    let case = "15-tool-namespaces";
    let req: CanonicalRequest =
        serde_json::from_value(json(case, "canonical.request.json")).unwrap();
    let out = egress::build_request(&req, "qwen-coder", Target::default()).unwrap();
    assert_eq!(
        out.body,
        json(case, "chat_completions.provider-request.translated.json")
    );
    let want: CanonicalResponse =
        serde_json::from_value(json(case, "canonical.response.json")).unwrap();
    let origin = serde_json::from_value(serde_json::json!(
        {"family": "openai_compatible", "deployment": "dep_ollama"}))
    .unwrap();
    let body = json(case, "chat_completions.provider-response.json");
    let got = egress::parse_response(&body, "r".into(), "m".into(), origin, &out.tools, &[]);
    assert_eq!(got.unwrap().choices, want.choices);

    // The same call in a stream, and one to a tool nobody declared.
    let origin = serde_json::from_value(serde_json::json!(
        {"family": "openai_compatible", "deployment": "dep_ollama"}))
    .unwrap();
    let mut p = egress::StreamParser::new("r".into(), "m".into(), origin, false, out.tools);
    let call = |i: u32, id: &str, name: &str| {
        serde_json::json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": i, "id": id, "function": {"name": name, "arguments": "{\"query\":\"foo\"}"}}]}}]})
    };
    let mut events = p.on_chunk(&call(0, "call_n2", "mcp__github__search"));
    events.extend(p.on_chunk(&call(1, "call_n3", "mcp__other__search")));
    events.extend(p.finish());
    let named: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::BlockStart { block, .. } => {
                Some((block.name.as_deref()?, block.namespace.as_deref()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        named,
        [
            ("search", Some("mcp__github")),
            ("mcp__other__search", None)
        ]
    );
    let end = events.iter().find_map(|e| match e {
        StreamEvent::BlockEnd { block, .. } => Some(block),
        _ => None,
    });
    assert_eq!(end, Some(&want.choices[0].output.content[0]));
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
        ToolNames::default(),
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
fn egress_forwards_the_listed_fields_only_with_the_capability() {
    let req: CanonicalRequest =
        serde_json::from_value(json("13-logprobs", "canonical.request.json")).unwrap();
    let vllm = Target {
        logprobs: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "qwen3-8b", vllm).unwrap();
    assert_eq!(
        out.body,
        json("13-logprobs", "chat_completions.provider-request.json")
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.returned, vec!["logprobs"]);
    assert_eq!(
        egress::extra_fields(&req, vllm),
        vec!["logprobs", "top_logprobs"]
    );

    // Without the capability the body carries neither, and nothing comes back: the core
    // gives the warnings (SPI `extra_fields`).
    let out = egress::build_request(&req, "qwen3-8b", Target::default()).unwrap();
    for absent in ["logprobs", "top_logprobs"] {
        assert!(out.body.get(absent).is_none(), "{absent}");
    }
    assert!(out.returned.is_empty());
    assert!(egress::extra_fields(&req, Target::default()).is_empty());
}

#[test]
fn egress_copies_back_logprobs_only_when_they_were_forwarded() {
    let want: CanonicalResponse =
        serde_json::from_value(json("13-logprobs", "canonical.response.json")).unwrap();
    let body = json("13-logprobs", "chat_completions.provider-response.json");
    let origin = want.deployment.clone().unwrap();
    let got = egress::parse_response(
        &body,
        want.id.clone(),
        want.model.clone(),
        origin.clone(),
        &ToolNames::default(),
        &["logprobs"],
    )
    .unwrap();
    assert_eq!(got, want);
    let got = egress::parse_response(
        &body,
        want.id.clone(),
        want.model.clone(),
        origin,
        &ToolNames::default(),
        &[],
    )
    .unwrap();
    assert_eq!(got.choices[0].ext, None);
}

#[test]
fn egress_puts_the_extension_event_before_the_deltas_of_its_chunk() {
    let want: Vec<StreamEvent> =
        serde_json::from_value(json("13-logprobs", "canonical.stream.json")).unwrap();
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
        true,
        ToolNames::default(),
    )
    .returning(vec!["logprobs"]);
    // The provider sends the same chunks the client gets.
    let mut got = Vec::new();
    for chunk in sse_data(&case("13-logprobs", "chat_completions.stream.sse")) {
        if chunk == "[DONE]" {
            got.extend(p.finish());
        } else {
            got.extend(p.on_chunk(&chunk));
        }
    }
    assert_eq!(got, want);
}

#[test]
fn egress_parses_multiple_choices_and_tool_calls() {
    let origin = serde_json::from_value(
        serde_json::json!({"family": "openai_compatible", "deployment": "dep_x"}),
    )
    .unwrap();
    let mut p =
        egress::StreamParser::new("r".into(), "m".into(), origin, true, ToolNames::default());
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
    let mut p =
        egress::StreamParser::new("r".into(), "m".into(), origin, false, ToolNames::default());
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
    let mut p =
        egress::StreamParser::new("r".into(), "m".into(), origin, false, ToolNames::default());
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
    let resp = egress::parse_response(
        &body,
        "req_1".into(),
        "m".into(),
        origin,
        &ToolNames::default(),
        &[],
    )
    .unwrap();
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

fn reasoning_client() -> lgw_canonical::ClientContext {
    let want: CanonicalRequest =
        serde_json::from_value(json("14-reasoning-content", "canonical.request.json")).unwrap();
    want.client
}

#[test]
fn ingress_reads_reasoning_content_only_when_it_has_text() {
    let mut body = json("14-reasoning-content", "chat_completions.request.json");
    for empty in [Value::String(String::new()), Value::Null] {
        body["messages"][1]["reasoning_content"] = empty;
        let (got, _) = ingress::parse_request(&body, "r".into(), reasoning_client()).unwrap();
        assert!(
            !got.messages[1]
                .content
                .iter()
                .any(|b| matches!(b, ContentBlock::Reasoning { .. }))
        );
    }
    body["messages"][1]["reasoning_content"] = serde_json::json!(["no"]);
    let err = ingress::parse_request(&body, "r".into(), reasoning_client()).unwrap_err();
    assert_eq!(err.category, lgw_canonical::ErrorCategory::InvalidRequest);
    assert_eq!(err.field.as_deref(), Some("messages[1].reasoning_content"));
}

#[test]
fn egress_sends_reasoning_back_only_where_it_is_taken() {
    let req: CanonicalRequest =
        serde_json::from_value(json("14-reasoning-content", "canonical.request.json")).unwrap();
    let compatible = Target {
        reasoning: true,
        reasoning_history: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "DeepSeek-V4-Pro", compatible).unwrap();
    assert_eq!(
        out.body,
        json(
            "14-reasoning-content",
            "chat_completions.provider-request.json"
        )
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    // A deployment that does not reason, or a Bifrost route: no reasoning, no warning.
    for target in [
        Target {
            reasoning_history: true,
            ..Target::default()
        },
        Target {
            reasoning: true,
            ..Target::default()
        },
    ] {
        let out = egress::build_request(&req, "m", target).unwrap();
        for name in ["reasoning", "reasoning_content"] {
            assert!(out.body["messages"][1].get(name).is_none(), "{target:?}");
        }
        assert!(
            !out.warnings
                .iter()
                .any(|w| w.field.as_deref() == Some("messages[1].content[0]")),
            "{:?}",
            out.warnings
        );
    }
}

#[test]
fn egress_parses_the_reasoning_of_the_response() {
    let want: CanonicalResponse =
        serde_json::from_value(json("14-reasoning-content", "canonical.response.json")).unwrap();
    let got = egress::parse_response(
        &json(
            "14-reasoning-content",
            "chat_completions.provider-response.json",
        ),
        want.id.clone(),
        want.model.clone(),
        want.deployment.clone().unwrap(),
        &ToolNames::default(),
        &[],
    )
    .unwrap();
    assert_eq!(got, want);
}

#[test]
fn signed_reasoning_reaches_the_client_but_never_a_compatible_server() {
    let signed = ContentBlock::Reasoning {
        text: Some("penso".into()),
        summary: None,
        opaque: Some(lgw_canonical::OpaqueReasoning {
            origin: serde_json::from_value(serde_json::json!({
                "family": "anthropic", "deployment": "dep_claude", "model": "claude"
            }))
            .unwrap(),
            signature: Some("sig".into()),
            encrypted: None,
            item_id: None,
        }),
        ext: None,
    };
    let mut resp: CanonicalResponse =
        serde_json::from_value(json("14-reasoning-content", "canonical.response.json")).unwrap();
    resp.choices[0].output.content[0] = signed.clone();
    assert_eq!(
        ingress::render_response(&resp, 0)["choices"][0]["message"]["reasoning_content"],
        "penso"
    );

    let mut req: CanonicalRequest =
        serde_json::from_value(json("14-reasoning-content", "canonical.request.json")).unwrap();
    req.messages[1].content[0] = signed;
    let compatible = Target {
        reasoning: true,
        reasoning_history: true,
        ..Target::default()
    };
    let out = egress::build_request(&req, "m", compatible).unwrap();
    for name in ["reasoning", "reasoning_content"] {
        assert!(out.body["messages"][1].get(name).is_none(), "{name}");
    }
    assert_eq!(
        out.warnings[0].code,
        lgw_canonical::WarningCode::OpaqueReasoningDropped
    );
}
