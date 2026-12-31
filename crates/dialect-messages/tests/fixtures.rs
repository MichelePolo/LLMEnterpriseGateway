//! The Messages translation checked against the canonical contract cases.

use std::path::PathBuf;

use lgw_canonical::{CanonicalRequest, StreamEvent, ToolNames, WarningCode};
use lgw_dialect_messages::{StreamParser, Target, build_request};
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

const TARGET: Target = Target {
    default_max_tokens: 8192,
    reasoning: true,
};

#[test]
fn requests_match_the_provider_form() {
    for (name, input, expected) in [
        (
            "05-freeform-apply-patch",
            "canonical.request.json",
            "messages.provider-request.translated.json",
        ),
        (
            "07-provider-switch-drops-opaque",
            "canonical.request.routed-to-anthropic.json",
            "messages.provider-request.json",
        ),
        (
            "08-structured-output",
            "canonical.request.chat_completions.json",
            "messages.provider-request.json",
        ),
    ] {
        let req: CanonicalRequest = serde_json::from_value(json(name, input)).unwrap();
        let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
        assert_eq!(out.body, json(name, expected), "{name}");
    }
}

#[test]
fn cache_markers_and_system_blocks() {
    let req: CanonicalRequest =
        serde_json::from_value(json("03-system-cache-blocks", "canonical.request.json")).unwrap();
    let out = build_request(&req, "coding-top", "dep_x", TARGET).unwrap();
    let mut want = json("03-system-cache-blocks", "messages.request.json");
    // The client sent a plain string; the canonical form keeps blocks, which is equivalent.
    if let Some(m) = want["messages"][0]["content"].as_str().map(str::to_string) {
        want["messages"][0]["content"] = serde_json::json!([{"type": "text", "text": m}]);
    }
    assert_eq!(out.body, want);
}

#[test]
fn opaque_reasoning_from_another_deployment_is_dropped_with_a_warning() {
    let req: CanonicalRequest = serde_json::from_value(json(
        "07-provider-switch-drops-opaque",
        "canonical.request.json",
    ))
    .unwrap();
    let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
    assert_eq!(
        out.body["messages"],
        json(
            "07-provider-switch-drops-opaque",
            "messages.provider-request.json"
        )["messages"]
    );
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == WarningCode::OpaqueReasoningDropped)
    );
}

fn parse(name: &str) -> (Vec<StreamEvent>, Vec<StreamEvent>) {
    let want: Vec<StreamEvent> =
        serde_json::from_value(json(name, "canonical.stream.json")).unwrap();
    let StreamEvent::ResponseStart {
        id,
        model,
        deployment,
    } = &want[0]
    else {
        panic!()
    };
    let mut p = StreamParser::new(
        id.clone(),
        model.clone(),
        deployment.clone().unwrap(),
        ToolNames::default(),
    );
    let mut got = Vec::new();
    for line in case(name, "messages.stream.sse").lines() {
        if let Some(d) = line.strip_prefix("data: ") {
            got.extend(p.on_event(&serde_json::from_str(d).unwrap()));
        }
    }
    got.extend(p.finish());
    (got, want)
}

#[test]
fn streams_match_the_canonical_events() {
    for name in ["02-text-streaming", "10-pause-turn"] {
        let (got, want) = parse(name);
        assert_eq!(got, want, "{name}");
    }
}

fn client(dialect_case: &CanonicalRequest) -> lgw_canonical::ClientContext {
    dialect_case.client.clone()
}

#[test]
fn client_requests_become_canonical() {
    let origin = lgw_canonical::ProviderOrigin {
        family: lgw_canonical::ProviderFamily::Anthropic,
        deployment: "dep_anthropic_main".into(),
        model: Some("claude-x".into()),
    };
    for (name, expected) in [
        ("01-text-simple", "canonical.request.messages.json"),
        ("03-system-cache-blocks", "canonical.request.json"),
        ("04-parallel-tool-calls", "canonical.request.messages.json"),
        (
            "06-reasoning-opaque-roundtrip",
            "canonical.request.messages.json",
        ),
        ("08-structured-output", "canonical.request.messages.json"),
    ] {
        let want: CanonicalRequest = serde_json::from_str(&case(name, expected)).unwrap();
        let got = lgw_dialect_messages::ingress::parse_request(
            &json(name, "messages.request.json"),
            want.id.clone(),
            client(&want),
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

#[test]
fn namespaces_are_flattened_and_read_back() {
    let case = "15-tool-namespaces";
    let req: CanonicalRequest =
        serde_json::from_value(json(case, "canonical.request.json")).unwrap();
    let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
    assert_eq!(
        out.body,
        json(case, "messages.provider-request.translated.json")
    );
    let want: lgw_canonical::CanonicalResponse =
        serde_json::from_value(json(case, "canonical.response.json")).unwrap();
    let origin: lgw_canonical::ProviderOrigin = serde_json::from_value(serde_json::json!(
        {"family": "anthropic", "deployment": "dep_anthropic_main"}))
    .unwrap();
    let body = json(case, "messages.provider-response.json");
    let got = lgw_dialect_messages::parse_response(
        &body,
        "r".into(),
        "m".into(),
        origin.clone(),
        &out.tools,
    );
    assert_eq!(got.choices, want.choices);

    let mut p = StreamParser::new("r".into(), "m".into(), origin, out.tools);
    let mut call = body["content"][0].clone();
    call["input"] = serde_json::json!({});
    let mut events = Vec::new();
    for ev in [
        serde_json::json!({"type": "content_block_start", "index": 0, "content_block": call}),
        serde_json::json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "input_json_delta", "partial_json": "{\"query\":\"foo\"}"}}),
        serde_json::json!({"type": "content_block_stop", "index": 0}),
    ] {
        events.extend(p.on_event(&ev));
    }
    let start = events.iter().find_map(|e| match e {
        StreamEvent::BlockStart { block, .. } => Some(block),
        _ => None,
    });
    let start = start.unwrap();
    assert_eq!(start.name.as_deref(), Some("search"));
    assert_eq!(start.namespace.as_deref(), Some("mcp__github"));
    let end = events.iter().find_map(|e| match e {
        StreamEvent::BlockEnd { block, .. } => Some(block),
        _ => None,
    });
    assert_eq!(end, Some(&want.choices[0].output.content[0]));
}

#[test]
fn hosted_tools_of_another_family_are_removed() {
    // Codex declares OpenAI's web_search: Anthropic cannot run it (docs/clients.md).
    let mut req: CanonicalRequest =
        serde_json::from_value(json("05-freeform-apply-patch", "canonical.request.json")).unwrap();
    let web_search: lgw_canonical::ToolDefinition = serde_json::from_value(serde_json::json!(
        {"name": "web_search", "kind": "hosted", "hosted": {"tool": "web_search", "family": "openai"}}
    ))
    .unwrap();
    req.tools.as_mut().unwrap().push(web_search.clone());
    req.tool_choice = Some(lgw_canonical::ToolChoice::Mode(
        lgw_canonical::ToolChoiceMode::Auto,
    ));
    let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
    let names: Vec<&str> = out.body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["apply_patch"]);
    assert!(
        out.warnings
            .iter()
            .any(|w| w.code == WarningCode::HostedToolRemoved)
    );

    // With no tool left, the tool choice goes too: Anthropic refuses it alone.
    req.tools = Some(vec![web_search]);
    let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
    assert!(out.body.get("tools").is_none());
    assert!(out.body.get("tool_choice").is_none());
}

#[test]
fn structured_output_without_a_counterpart_is_refused() {
    // JSON without a schema has no Messages form (docs/spec/canonical-mappings.md#output-strutturato).
    let mut req: CanonicalRequest = serde_json::from_value(json(
        "08-structured-output",
        "canonical.request.chat_completions.json",
    ))
    .unwrap();
    req.output_format = Some(lgw_canonical::OutputFormat::JsonObject);
    let err = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap_err();
    assert_eq!(
        err.category,
        lgw_canonical::ErrorCategory::UnsupportedFeature
    );
    assert_eq!(err.field.as_deref(), Some("output_format"));

    let origin = lgw_canonical::ProviderOrigin {
        family: lgw_canonical::ProviderFamily::Anthropic,
        deployment: "dep_anthropic_main".into(),
        model: Some("claude-x".into()),
    };
    let want: CanonicalRequest = serde_json::from_value(json(
        "08-structured-output",
        "canonical.request.messages.json",
    ))
    .unwrap();
    for (format, category) in [
        (
            serde_json::json!({"type": "regex", "pattern": "a+"}),
            lgw_canonical::ErrorCategory::UnsupportedFeature,
        ),
        (
            serde_json::json!({"type": "json_schema"}),
            lgw_canonical::ErrorCategory::InvalidRequest,
        ),
        (
            serde_json::json!({"schema": {"type": "object"}}),
            lgw_canonical::ErrorCategory::InvalidRequest,
        ),
    ] {
        let mut body = json("08-structured-output", "messages.request.json");
        body["output_config"]["format"] = format.clone();
        let err = lgw_dialect_messages::ingress::parse_request(
            &body,
            want.id.clone(),
            client(&want),
            &origin,
        )
        .unwrap_err();
        assert_eq!(err.category, category, "{format}");
        assert_eq!(
            err.field.as_deref(),
            Some("output_config.format"),
            "{format}"
        );
    }
}

#[test]
fn verbosity_and_the_service_tier_are_warnings_toward_anthropic() {
    let req: CanonicalRequest = serde_json::from_value(serde_json::json!({
        "id": "req_1", "model": "m", "stream": false,
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "generation": {"max_output_tokens": 64, "verbosity": "high", "service_tier": "auto"},
        "client": {"dialect": "chat_completions", "api_key_id": "key_1"}}))
    .unwrap();
    let out = build_request(&req, "claude-x", "dep_anthropic_main", TARGET).unwrap();
    for absent in ["verbosity", "service_tier"] {
        assert!(out.body.get(absent).is_none(), "{absent}");
    }
    let mut fields: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| w.code == WarningCode::ParameterDropped)
        .filter_map(|w| w.field.clone())
        .collect();
    fields.sort();
    assert_eq!(fields, ["generation.service_tier", "generation.verbosity"]);
}

/// A parser for a relay says everything with the event that carries it: the text of the
/// event that opens a block, the arguments and the results of the provider's tools.
#[test]
fn a_relay_parser_holds_nothing_back() {
    let origin =
        serde_json::from_value(serde_json::json!({"family": "anthropic", "deployment": "d"}));
    let mut p = StreamParser::for_relay("r".into(), "m".into(), origin.unwrap());
    let mut said = |ev: Value| p.on_event(&ev);
    let start = |index: u32, block: Value| serde_json::json!({"type": "content_block_start", "index": index, "content_block": block});
    let text = said(start(
        0,
        serde_json::json!({"type": "text", "text": "Ciao"}),
    ));
    assert!(matches!(&text[1], StreamEvent::TextDelta { text, .. } if text == "Ciao"));
    let thinking = said(start(
        1,
        serde_json::json!({"type": "thinking", "thinking": "hm"}),
    ));
    assert!(matches!(&thinking[1], StreamEvent::ReasoningDelta { text, .. } if text == "hm"));
    let whole = said(start(
        2,
        serde_json::json!({"type": "tool_use", "id": "t", "name": "Read", "input": {"a": 1}}),
    ));
    assert!(matches!(&whole[1], StreamEvent::ToolInputDelta { raw, .. } if raw == r#"{"a":1}"#));
    said(start(
        3,
        serde_json::json!({"type": "server_tool_use", "id": "s", "name": "web_search", "input": {}}),
    ));
    let part = said(
        serde_json::json!({"type": "content_block_delta", "index": 3,
        "delta": {"type": "input_json_delta", "partial_json": "{\"query\""}}),
    );
    assert!(matches!(&part[0], StreamEvent::ToolInputDelta { raw, .. } if raw == "{\"query\""));
    let result = said(start(
        4,
        serde_json::json!({"type": "web_search_tool_result", "tool_use_id": "s",
        "content": [{"type": "web_search_result", "title": "Un titolo"}]}),
    ));
    assert!(
        matches!(&result[1], StreamEvent::BlockEnd { .. }),
        "{result:?}"
    );
    // Nor does it say it twice.
    assert!(said(serde_json::json!({"type": "content_block_stop", "index": 4})).is_empty());
}
