//! The rules mean what the contract says: every vector of `spec/fixtures/guardrails/0.1`,
//! read by the parsers of the dialects as the node does, gives the answer of the reference
//! evaluator.

use std::sync::Arc;

use lgw_canonical::{
    CanonicalRequest, ClientContext, Dialect, EmbeddingRequest, ProviderFamily, ProviderOrigin,
    StreamEvent, Tenant,
};
use lgw_guardrails::{
    Check, Guardrails, Level, Patterns, Reason, Rule, label, receipt_labels, stops,
};
use lgw_spi::{
    Filter, FilterRequest, Finding, FindingAction, FindingLevel, FindingSide, Findings,
    RequestContext, RequestDecision, ResponseDecision, RouteRequest, StreamInterceptor,
};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("../../../spec/fixtures/guardrails/0.1/vectors.json");

fn vectors(kind: &str) -> Vec<Value> {
    let doc: Value = serde_json::from_str(VECTORS).unwrap();
    doc[kind].as_array().unwrap().clone()
}

fn guardrails(levels: &Value) -> Guardrails {
    let levels = levels.as_array().unwrap().iter().map(|l| {
        let level: FindingLevel = serde_json::from_value(l["level"].clone()).unwrap();
        let rules: Vec<Rule> = serde_json::from_value(l["rules"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&rules).unwrap(), l["rules"]);
        Arc::new(Level::compile(level, &rules, &mut Patterns::default()).unwrap())
    });
    // The order of the levels does not depend on the caller.
    Guardrails::new(levels.rev().collect())
}

fn client(dialect: Dialect) -> ClientContext {
    serde_json::from_value(json!({
        "dialect": dialect,
        "tenant": tenant(),
        "api_key_id": "key_example0001",
    }))
    .unwrap()
}

fn tenant() -> Tenant {
    Tenant {
        organization_id: "org_default01".into(),
        project_id: "prj_default01".into(),
    }
}

fn context() -> RequestContext {
    RequestContext {
        request_id: "req_1".into(),
        tenant: tenant(),
        api_key_id: "key_example0001".into(),
    }
}

enum Parsed {
    Chat(Box<CanonicalRequest>),
    Embeddings(Box<EmbeddingRequest>),
}

fn parse(dialect: Dialect, body: &Value) -> Parsed {
    let origin = |family| -> ProviderOrigin {
        serde_json::from_value(json!({"family": family, "deployment": "dep_example0001"})).unwrap()
    };
    let (id, client) = ("req_1".to_string(), client(dialect));
    match dialect {
        Dialect::ChatCompletions => Parsed::Chat(Box::new(
            lgw_dialect_chat::ingress::parse_request(body, id, client)
                .unwrap()
                .0,
        )),
        Dialect::Messages => {
            let origin = origin(ProviderFamily::Anthropic);
            let parsed = lgw_dialect_messages::ingress::parse_request(body, id, client, &origin);
            Parsed::Chat(Box::new(parsed.unwrap().request))
        }
        Dialect::Responses => {
            let origin = origin(ProviderFamily::Openai);
            let parsed = lgw_dialect_responses::ingress::parse_request(body, id, client, &origin);
            Parsed::Chat(Box::new(parsed.unwrap().request))
        }
        Dialect::Embeddings => Parsed::Embeddings(Box::new(
            lgw_dialect_embeddings::ingress::parse_request(body, id, client)
                .unwrap()
                .0,
        )),
    }
}

#[test]
fn every_request_vector_gives_the_reference_answer() {
    for v in vectors("requests") {
        let name = v["name"].as_str().unwrap();
        let dialect: Dialect = serde_json::from_value(v["dialect"].clone()).unwrap();
        eprintln!("{name}");
        let parsed = parse(dialect, &v["body"]);
        let request = FilterRequest {
            request: match &parsed {
                Parsed::Chat(r) => RouteRequest::Chat(r),
                Parsed::Embeddings(r) => RouteRequest::Embeddings(r),
            },
            dialect,
            body: &v["body"],
        };
        let rules = guardrails(&v["levels"]);
        let (decision, findings) =
            futures::executor::block_on(rules.on_request(&context(), request));
        let expected: Findings =
            serde_json::from_value(json!({"matches": v["matches"], "unread": v["unread"]}))
                .unwrap();
        assert_eq!(findings, expected, "{name}");
        let (labels, omitted) = receipt_labels(&findings);
        assert_eq!(json!(labels), v["labels"], "{name}");
        assert_eq!(json!(omitted), v["labels_omitted"], "{name}");
        match v["outcome"].as_str() {
            Some("block") => {
                let RequestDecision::Reject(e) = decision else {
                    panic!("{name}: {decision:?}")
                };
                assert_eq!(e.code.unwrap().as_str(), "guardrail_blocked");
                assert!(!e.retryable);
                let first = labels[0].strip_prefix("block:").unwrap();
                assert_eq!(e.message, format!("blocked by the guardrail {first}"));
            }
            Some("local") => assert_eq!(decision, RequestDecision::KeepLocal, "{name}"),
            _ => assert_eq!(decision, RequestDecision::Continue, "{name}"),
        }
    }
}

fn stopped_by(findings: &[Finding], on_premises: bool) -> Value {
    stops(findings, on_premises).map(label).into()
}

#[test]
fn every_mcp_request_vector_gives_the_reference_answer() {
    for v in vectors("mcp_requests") {
        let name = v["name"].as_str().unwrap();
        let rules = guardrails(&v["levels"]);
        let server = v["server"].as_str().unwrap();
        let on_premises = v["on_premises"].as_bool().unwrap();
        let tool = v["tool"].as_str().map(|t| format!("mcp__{server}__{t}"));
        let of_the_name = tool.map_or(Vec::new(), |t| rules.check_mcp_tool(&t));
        let listed = stops(&of_the_name, on_premises).is_none();
        assert_eq!(json!(listed), v["listed"], "{name}");

        let mut params = v["params"].as_object().unwrap().clone();
        if let Some(uri) = params.get_mut("uri") {
            // The node decodes it with the reading of the policies.
            *uri = uri.as_str().unwrap().replace("%40", "@").into();
        }
        let mut found = rules.check_mcp_request(&params);
        found.extend(of_the_name);
        // In the order of the levels, as the reference gives them.
        found.sort_by_key(|f| f.level);
        assert_eq!(json!(found), v["matches"], "{name}");
        assert_eq!(stopped_by(&found, on_premises), v["stopped_by"], "{name}");
    }
}

#[test]
fn every_mcp_result_vector_gives_the_reference_answer() {
    for v in vectors("mcp_results") {
        let name = v["name"].as_str().unwrap();
        let rules = guardrails(&v["levels"]);
        let found = rules.check_mcp_result(v["result"].as_object().unwrap());
        assert_eq!(json!(found.matches), v["matches"], "{name}");
        assert_eq!(json!(found.unread), v["unread"], "{name}");
        assert_eq!(stopped_by(&found.matches, true), v["stopped_by"], "{name}");
    }
}

fn event(e: &Value) -> StreamEvent {
    let index = e["block"].clone();
    serde_json::from_value(match &e["tool"] {
        Value::String(name) => json!({
            "type": "block_start", "index": index,
            "block": {"type": "tool_use", "call_id": "c1", "name": name, "input_kind": "json"},
        }),
        _ if e["arguments"].is_string() => {
            json!({"type": "tool_input_delta", "index": index, "raw": e["arguments"]})
        }
        _ => json!({"type": "text_delta", "index": index, "text": e["text"]}),
    })
    .unwrap()
}

#[test]
fn every_stream_vector_stops_at_the_reference_event() {
    for v in vectors("streams") {
        let name = v["name"].as_str().unwrap();
        let rules = guardrails(&v["levels"]);
        let mut stopped = None;
        let mut found = Vec::new();
        if let Some(mut stream) = rules.stream() {
            for (i, e) in v["events"].as_array().unwrap().iter().enumerate() {
                if let ResponseDecision::Abort(e) = stream.on_event(&event(e)) {
                    assert_eq!(e.code.unwrap().as_str(), "guardrail_blocked");
                    stopped = Some(i);
                    break;
                }
            }
            found = stream.findings().matches;
        }
        assert_eq!(json!(stopped), v["stopped_at"], "{name}");
        assert_eq!(serde_json::to_value(found).unwrap(), v["matches"], "{name}");
    }
}

/// Some providers send a part of a block only when it opens or ends: a reasoning with only
/// a summary, a text already in the event that opens its block.
#[test]
fn what_comes_only_with_the_end_of_a_block_is_read() {
    let rules = guardrails(&json!([{"level": "key", "rules": [
        {"name": "iban", "check": {"type": "detectors", "detectors": ["iban"]},
         "on": ["response"], "action": "flag"}]}]));
    let iban = "IT60X0542811101000000123456";
    let text = |t: &str| json!({"type": "text_delta", "index": 0, "text": t});
    let end = |block: Value| json!({"type": "block_end", "index": 0, "block": block});
    let hosted = |kind: &str, payload: Value| {
        json!({"type": kind, "call_id": "c", "tool": "web_search", "payload": payload,
               "origin": {"family": "anthropic", "deployment": "dep_example0001"}})
    };
    let whole = |t: &str| end(json!({"type": "text", "text": t}));
    let cases = [
        // Only in the end.
        (
            vec![end(
                json!({"type": "reasoning", "summary": ["penso", iban]}),
            )],
            1,
        ),
        // Half in the event that opens the block.
        (vec![text(&iban[9..]), whole(iban)], 1),
        // All in the deltas: it counts once.
        (vec![text(&iban[..9]), text(&iban[9..]), whole(iban)], 1),
        // What a tool of the provider got and gave back.
        (
            vec![end(hosted(
                "hosted_tool_call",
                json!({"input": {"query": iban}}),
            ))],
            1,
        ),
        (
            vec![end(hosted(
                "hosted_tool_result",
                json!({"content": [{"title": iban, "encrypted_content": iban}]}),
            ))],
            1,
        ),
        // The arguments of the call in fragments: they count once.
        (
            vec![
                json!({"type": "tool_input_delta", "index": 0, "raw": format!(r#"{{"query":"{iban}"}}"#)}),
                end(hosted(
                    "hosted_tool_call",
                    json!({"input": {"query": iban}}),
                )),
            ],
            1,
        ),
        // Two blocks, one after the other, with the same index.
        (
            vec![
                text(&iban[..9]),
                whole(&iban[..9]),
                text(&iban[9..]),
                whole(&iban[9..]),
            ],
            0,
        ),
    ];
    for (i, (events, expected)) in cases.into_iter().enumerate() {
        let mut stream = rules.stream().unwrap();
        for e in events {
            stream.on_event(&serde_json::from_value(e).unwrap());
        }
        let found: u64 = stream.findings().matches.iter().map(|f| f.matches).sum();
        assert_eq!(found, expected, "case {i}");
    }
}

/// The input of a freeform tool is not JSON: a backslash is a backslash.
#[test]
fn free_text_for_a_tool_is_read_as_it_is() {
    let rules = guardrails(&json!([{"level": "key", "rules": [
        {"name": "p", "check": {"type": "pattern", "pattern": r"C:\\nome"},
         "on": ["response"], "action": "block"}]}]));
    for (kind, stops) in [("text", true), ("json", false)] {
        let mut stream = rules.stream().unwrap();
        let start: StreamEvent = serde_json::from_value(json!({
            "type": "block_start", "index": 0,
            "block": {"type": "tool_use", "call_id": "c", "name": "apply_patch", "input_kind": kind},
        }))
        .unwrap();
        assert_eq!(stream.on_event(&start), ResponseDecision::Continue);
        let delta: StreamEvent = serde_json::from_value(
            json!({"type": "tool_input_delta", "index": 0, "raw": r"C:\nome"}),
        )
        .unwrap();
        let stopped = stream.on_event(&delta) != ResponseDecision::Continue;
        assert_eq!(stopped, stops, "{kind}");
    }
}

/// A client picks the text, so no text may take more than linear time.
#[test]
fn a_long_run_of_digits_takes_linear_time() {
    let rules = guardrails(&json!([{"level": "key", "rules": [
        {"name": "all", "on": ["request"], "action": "flag", "check":
         {"type": "detectors", "detectors": ["secret", "email", "iban", "card", "phone"]}}]}]));
    for piece in [
        "1 ",
        "1111 ",
        "AB12 ",
        "+1 ",
        "a@",
        "a.",
        "4111 1111 1111 1111 ",
    ] {
        let body = json!({"model": "m", "messages": [
            {"role": "user", "content": piece.repeat(1_000_000 / piece.len())}]});
        let Parsed::Chat(request) = parse(Dialect::ChatCompletions, &body) else {
            unreachable!()
        };
        let started = std::time::Instant::now();
        rules.check_request(FilterRequest {
            request: RouteRequest::Chat(&request),
            dialect: Dialect::ChatCompletions,
            body: &body,
        });
        let took = started.elapsed();
        eprintln!("{piece:?}: {took:?}");
        // Generous for a debug build on a busy machine: quadratic would take hours.
        assert!(took.as_secs() < 30, "{piece:?} took {took:?}");
    }
}

#[test]
fn a_whole_response_is_read_block_by_block() {
    let response = |content: Value| {
        serde_json::from_value(json!({
            "id": "r", "model": "m",
            "choices": [{"index": 0, "stop_reason": "end_turn",
                         "output": {"role": "assistant", "content": content}}],
            "usage": {"input_tokens": 1, "output_tokens": 1, "source": "provider"},
        }))
        .unwrap()
    };
    let rules = guardrails(&json!([{"level": "key", "rules": [
        {"name": "iban", "check": {"type": "detectors", "detectors": ["iban"]},
         "on": ["response"], "action": "block"},
        {"name": "rm", "check": {"type": "tools", "deny": ["fs__rm"]},
         "on": ["response"], "action": "flag"},
    ]}]));
    let iban = "IT60X0542811101000000123456";
    let (decision, findings) = rules.check_response(&response(json!([
        {"type": "reasoning", "text": "penso", "summary": [iban]},
        {"type": "tool_use", "call_id": "c", "name": "rm", "namespace": "fs",
         "input": {"kind": "json", "raw": format!("{{\"a\":\"{iban}\"}}")}},
    ])));
    let ResponseDecision::Abort(e) = decision else {
        panic!("not blocked")
    };
    assert_eq!(e.message, "blocked by the guardrail key/iban");
    let counts: Vec<_> = findings
        .matches
        .iter()
        .map(|f| (f.rule.as_str(), f.matches, f.on, f.action))
        .collect();
    assert_eq!(
        counts,
        [
            ("iban", 2, FindingSide::Response, FindingAction::Block),
            ("rm", 1, FindingSide::Response, FindingAction::Flag),
        ]
    );
    // In a stream too, a summary is a text of its own.
    let mut stream = rules.stream().unwrap();
    let deltas = [
        json!({"type": "reasoning_delta", "index": 0, "text": "penso"}),
        json!({"type": "reasoning_summary_delta", "index": 0, "summary_index": 0, "text": &iban[..9]}),
        json!({"type": "reasoning_delta", "index": 0, "text": "ancora"}),
        json!({"type": "reasoning_summary_delta", "index": 0, "summary_index": 0, "text": &iban[9..]}),
    ];
    let stops = deltas.map(|d| {
        let event = serde_json::from_value(d).unwrap();
        stream.on_event(&event) != ResponseDecision::Continue
    });
    assert_eq!(stops, [false, false, false, true]);
    // The two halves are in two blocks: they are not one number.
    let halves =
        json!([{"type": "text", "text": &iban[..12]}, {"type": "text", "text": &iban[12..]}]);
    let (decision, findings) = rules.check_response(&response(halves));
    assert_eq!(decision, ResponseDecision::Continue);
    assert!(findings.is_empty());
}

#[test]
fn rules_a_node_cannot_run_are_refused_with_their_position() {
    let rule = |name: &str, check: Value, on: Value, action: &str| -> Rule {
        serde_json::from_value(json!({"name": name, "check": check, "on": on, "action": action}))
            .unwrap()
    };
    let pattern = |p: &str| {
        rule(
            "p",
            json!({"type": "pattern", "pattern": p}),
            json!(["request"]),
            "flag",
        )
    };
    let ok = rule(
        "ok",
        json!({"type": "detectors", "detectors": ["email"]}),
        json!(["request", "response"]),
        "block",
    );
    let refused = |r: Rule| {
        let e = Level::compile(
            FindingLevel::Project,
            &[ok.clone(), r],
            &mut Patterns::default(),
        )
        .unwrap_err();
        assert_eq!(e.rule, 1);
        e.reason
    };
    assert!(matches!(refused(pattern("(")), Reason::Pattern(_)));
    assert!(matches!(refused(pattern("(?=a)")), Reason::Pattern(_)));
    assert_eq!(refused(pattern("a*")), Reason::PatternMatchesEmpty);
    assert_eq!(
        refused(pattern(r"(?:\w{1000}){100}")),
        Reason::PatternTooLarge
    );
    assert_eq!(refused(pattern(&"a".repeat(513))), Reason::PatternLength);
    for name in ["", "-a", "Iban", "a b", &"a".repeat(49)] {
        let named = Rule {
            name: name.into(),
            ..ok.clone()
        };
        assert_eq!(refused(named), Reason::Name, "{name}");
    }
    for tools in [
        json!([]),
        json!(["a", "a"]),
        json!([""]),
        json!(["a*b"]),
        json!(["a b"]),
        json!(["a\u{feff}b"]),
        json!(["a".repeat(129)]),
        json!((0..65).map(|i| format!("t{i}")).collect::<Vec<_>>()),
    ] {
        let check = json!({"type": "tools", "allow": tools});
        let r = rule("t", check, json!(["request"]), "flag");
        assert_eq!(refused(r), Reason::ToolNames, "{tools}");
    }
    let detectors = |d: Value| json!({"type": "detectors", "detectors": d});
    let r = rule("d", detectors(json!([])), json!(["request"]), "flag");
    assert_eq!(refused(r), Reason::Detectors);
    let twice = json!(["request", "request"]);
    let r = rule("d", detectors(json!(["iban"])), twice, "flag");
    assert_eq!(refused(r), Reason::Sides);
    assert_eq!(refused(ok.clone()), Reason::DuplicateName);
    let tools = json!({"type": "tools", "deny": ["rm"]});
    let on_response = rule("l", tools, json!(["request", "response"]), "local");
    assert_eq!(refused(on_response), Reason::LocalOnResponse);
    let mut both = ok.clone();
    both.name = "both".into();
    both.check = Check::Tools {
        allow: None,
        deny: None,
    };
    assert_eq!(refused(both), Reason::Tools);
    let many: Vec<Rule> = (0..33)
        .map(|i| Rule {
            name: format!("r-{i}"),
            ..ok.clone()
        })
        .collect();
    assert_eq!(
        Level::compile(FindingLevel::Key, &many, &mut Patterns::default())
            .unwrap_err()
            .reason,
        Reason::TooManyRules
    );
}
