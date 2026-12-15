//! Canonical requests out to OpenAI's Responses, responses and streams back: the rules
//! of docs/spec/canonical-mappings.md#responses-verso-openai beyond the contract cases.

use lgw_canonical::{
    BlockHeader, BlockKind, CanonicalRequest, ContentBlock, ErrorCategory, InputKind,
    ProviderFamily, ProviderOrigin, StopReason, StreamEvent, ToolInput, WarningCode,
};
use lgw_dialect_responses::egress::{StreamParser, Target, build_request, parse_response};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

fn origin() -> ProviderOrigin {
    ProviderOrigin {
        family: ProviderFamily::Openai,
        deployment: "dep_openai_nano".into(),
        model: Some("gpt-5.4-nano".into()),
    }
}

fn request(v: Value) -> CanonicalRequest {
    let mut base = json!({
        "id": "req_e1",
        "model": "coding-top",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "Correggi il bug"}]}],
        "stream": false,
        "client": {"dialect": "messages", "api_key_id": "key_test_01"},
    });
    for (k, v) in v.as_object().unwrap() {
        base[k] = v.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn codes(w: &[lgw_canonical::Warning]) -> Vec<(WarningCode, String)> {
    w.iter()
        .map(|w| (w.code, w.field.clone().unwrap_or_default()))
        .collect()
}

#[test]
fn a_claude_code_turn_goes_out_stateless() {
    let req = request(json!({
        "system": [{"type": "text", "text": "Sei Claude Code."}, {"type": "text", "text": "Usa gli strumenti."}],
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "Correggi il bug"}]},
            {"role": "assistant", "content": [
                {"type": "reasoning", "text": "Leggo il file.", "opaque": {
                    "origin": {"family": "anthropic", "deployment": "dep_claude", "model": "claude-x"},
                    "signature": "sig"}},
                {"type": "text", "text": "Leggo app.py."},
                {"type": "tool_use", "call_id": "toolu_1", "name": "Read", "item_id": "fc_old",
                 "input": {"kind": "json", "raw": "{\"file_path\":\"app.py\"}"}},
            ]},
            {"role": "tool", "content": [
                {"type": "tool_result", "call_id": "toolu_1", "content": [
                    {"type": "text", "text": "print(1)"},
                    {"type": "image", "source": {"kind": "base64", "media_type": "image/png", "data": "iVBO"}},
                ]},
            ]},
        ],
        "tools": [
            {"kind": "function", "name": "Read", "parameters": {"type": "object", "properties": {"file_path": {"type": "string"}}}},
            {"kind": "hosted", "name": "web_search", "hosted": {"tool": "web_search", "family": "anthropic"}},
            // Claude Code defers some tools behind Anthropic's tool search.
            {"kind": "function", "name": "NotebookEdit", "defer_loading": true, "parameters": {"type": "object", "properties": {}}},
            {"kind": "hosted", "name": "tool_search_tool_regex", "hosted": {"tool": "tool_search_tool_regex", "family": "anthropic"}},
        ],
        "tool_choice": {"tool": "Read"},
        "generation": {"max_output_tokens": 32000, "temperature": 1.0, "stop": ["\n\nHuman:"]},
        "reasoning": {"mode": "effort", "effort": "high"},
    }));
    let out = build_request(&req, "gpt-5.4-nano", Target { reasoning: true }).unwrap();
    assert_eq!(
        out.body,
        json!({
            "model": "gpt-5.4-nano",
            "store": false,
            "instructions": "Sei Claude Code.\n\nUsa gli strumenti.",
            "input": [
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Correggi il bug"}]},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Leggo app.py.", "annotations": []}]},
                // No item id: with store false it would point at nothing.
                {"type": "function_call", "call_id": "toolu_1", "name": "Read", "arguments": "{\"file_path\":\"app.py\"}"},
                {"type": "function_call_output", "call_id": "toolu_1", "output": [
                    {"type": "input_text", "text": "print(1)"},
                    {"type": "input_image", "image_url": "data:image/png;base64,iVBO", "detail": "auto"},
                ]},
            ],
            "tools": [
                {"type": "function", "name": "Read", "strict": false,
                 "parameters": {"type": "object", "properties": {"file_path": {"type": "string"}}}},
                // Without OpenAI's tool search a deferred tool is refused: loaded up front.
                {"type": "function", "name": "NotebookEdit", "strict": false,
                 "parameters": {"type": "object", "properties": {}}},
            ],
            "tool_choice": {"type": "function", "name": "Read"},
            "reasoning": {"effort": "high"},
            "max_output_tokens": 32000,
        })
    );
    assert_eq!(
        codes(&out.warnings),
        vec![
            (
                WarningCode::OpaqueReasoningDropped,
                "messages[1].content[0]".into()
            ),
            (WarningCode::HostedToolRemoved, "tools[1]".into()),
            (WarningCode::HostedToolRemoved, "tools[3]".into()),
            (WarningCode::FeatureApproximated, "tools".into()),
            (
                WarningCode::ParameterDropped,
                "generation.temperature".into()
            ),
            (WarningCode::ParameterDropped, "generation.stop".into()),
        ]
    );
}

#[test]
fn sampling_stays_without_reasoning_and_namespaces_group_their_tools() {
    let fun = |name: &str, ns: Option<&str>| {
        json!({"kind": "function", "name": name, "namespace": ns, "strict": true,
               "parameters": {"type": "object", "properties": {}}})
    };
    let req = request(json!({
        "tools": [fun("get", Some("mcp__db")), fun("ls", None), fun("put", Some("mcp__db"))],
        "parallel_tool_calls": false,
        "generation": {"temperature": 0.3},
    }));
    let out = build_request(&req, "gpt-x", Target { reasoning: true }).unwrap();
    let tool = |name: &str| json!({"type": "function", "name": name, "strict": true, "parameters": {"type": "object", "properties": {}}});
    assert_eq!(
        out.body["tools"],
        json!([
            {"type": "namespace", "name": "mcp__db", "tools": [tool("get"), tool("put")]},
            tool("ls"),
        ])
    );
    assert_eq!(out.body["temperature"], 0.3);
    assert_eq!(out.body["parallel_tool_calls"], false);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn without_tools_left_the_tool_options_go() {
    let req = request(json!({
        "tools": [{"kind": "hosted", "name": "web_search", "hosted": {"tool": "web_search", "family": "anthropic"}}],
        "tool_choice": "auto",
        "parallel_tool_calls": true,
    }));
    let out = build_request(&req, "gpt-x", Target { reasoning: false }).unwrap();
    for k in ["tools", "tool_choice", "parallel_tool_calls"] {
        assert!(out.body.get(k).is_none(), "{k}");
    }
}

#[test]
fn a_response_with_reasoning_and_calls_becomes_canonical() {
    let body = json!({
        "id": "resp_x", "status": "completed",
        "output": [
            {"type": "reasoning", "id": "rs_1", "summary": [{"type": "summary_text", "text": "Serve il file."}]},
            {"type": "reasoning", "id": "rs_2", "summary": []},
            {"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "Read", "arguments": "{\"file_path\":\"a\"}"},
            {"type": "custom_tool_call", "id": "ctc_1", "call_id": "call_2", "name": "apply_patch", "input": "*** Begin Patch"},
        ],
        "usage": {"input_tokens": 900, "input_tokens_details": {"cached_tokens": 800}, "output_tokens": 60,
                  "output_tokens_details": {"reasoning_tokens": 40}},
    });
    let resp = parse_response(&body, "req_e1".into(), "coding-top".into(), origin()).unwrap();
    let c = &resp.choices[0];
    assert_eq!(c.stop_reason, StopReason::ToolUse);
    // The empty reasoning item (no summary asked) leaves no block.
    assert_eq!(c.output.content.len(), 3);
    assert!(
        matches!(&c.output.content[0], ContentBlock::Reasoning { summary: Some(s), opaque: None, .. } if s == &["Serve il file."])
    );
    assert!(
        matches!(&c.output.content[1], ContentBlock::ToolUse { call_id, input, item_id, .. }
            if call_id == "call_1" && input.value == Some(json!({"file_path": "a"})) && item_id.as_deref() == Some("fc_1"))
    );
    assert!(
        matches!(&c.output.content[2], ContentBlock::ToolUse { input, .. } if input.kind == InputKind::Text && input.raw == "*** Begin Patch")
    );
    assert_eq!(
        (
            resp.usage.input_tokens,
            resp.usage.cache_read_tokens,
            resp.usage.reasoning_tokens
        ),
        (100, Some(800), Some(40))
    );

    let failed = json!({"status": "failed", "error": {"code": "context_length_exceeded", "message": "too long"}});
    let e = parse_response(&failed, "req_e1".into(), "m".into(), origin()).unwrap_err();
    assert_eq!(e.category, ErrorCategory::ContextExceeded);
}

fn parsed(events: &[Value]) -> Vec<StreamEvent> {
    let mut p = StreamParser::new("req_e1".into(), "coding-top".into(), origin());
    let mut out: Vec<StreamEvent> = events.iter().flat_map(|e| p.on_event(e)).collect();
    out.extend(p.finish());
    out
}

fn header(kind: BlockKind) -> BlockHeader {
    BlockHeader {
        kind,
        call_id: None,
        name: None,
        namespace: None,
        input_kind: None,
        item_id: None,
        tool: None,
    }
}

#[test]
fn reasoning_and_calls_stream_as_canonical_blocks() {
    let call = json!({"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "Read", "arguments": ""});
    let done = json!({"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "Read", "arguments": "{\"file_path\":\"a\"}"});
    let events = parsed(&[
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "reasoning", "id": "rs_1", "summary": []}}),
        json!({"type": "response.reasoning_summary_part.added", "output_index": 0, "summary_index": 0}),
        json!({"type": "response.reasoning_summary_text.delta", "output_index": 0, "summary_index": 0, "delta": "Serve "}),
        json!({"type": "response.reasoning_summary_text.delta", "output_index": 0, "summary_index": 0, "delta": "il file."}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": {"type": "reasoning", "id": "rs_1"}}),
        json!({"type": "response.output_item.added", "output_index": 1, "item": call}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1, "delta": "{\"file_path\""}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1, "delta": ":\"a\"}"}),
        json!({"type": "response.output_item.done", "output_index": 1, "item": done}),
        json!({"type": "response.completed", "response": {"status": "completed", "output": [done],
            "usage": {"input_tokens": 50, "output_tokens": 20, "output_tokens_details": {"reasoning_tokens": 12}}}}),
    ]);
    let tool_header = BlockHeader {
        call_id: Some("call_1".into()),
        name: Some("Read".into()),
        input_kind: Some(InputKind::Json),
        item_id: Some("fc_1".into()),
        ..header(BlockKind::ToolUse)
    };
    assert_eq!(events.len(), 11, "{events:#?}");
    assert_eq!(
        events[1],
        StreamEvent::BlockStart {
            choice: None,
            index: 0,
            block: header(BlockKind::Reasoning)
        }
    );
    assert!(
        matches!(&events[3], StreamEvent::ReasoningSummaryDelta { index: 0, summary_index: 0, text, .. } if text == "il file.")
    );
    assert!(
        matches!(&events[4], StreamEvent::BlockEnd { index: 0, block: ContentBlock::Reasoning { summary: Some(s), .. }, .. } if s == &["Serve il file."])
    );
    assert_eq!(
        events[5],
        StreamEvent::BlockStart {
            choice: None,
            index: 1,
            block: tool_header
        }
    );
    assert!(
        matches!(&events[7], StreamEvent::ToolInputDelta { index: 1, raw, .. } if raw == ":\"a\"}")
    );
    assert!(
        matches!(&events[8], StreamEvent::BlockEnd { index: 1, block: ContentBlock::ToolUse { input: ToolInput { value: Some(v), .. }, .. }, .. } if v == &json!({"file_path": "a"}))
    );
    assert_eq!(
        events[9],
        StreamEvent::ChoiceEnd {
            choice: None,
            stop_reason: StopReason::ToolUse
        }
    );
    assert!(
        matches!(&events[10], StreamEvent::ResponseEnd { usage, .. } if usage.reasoning_tokens == Some(12))
    );
}

#[test]
fn items_without_deltas_arrive_whole() {
    let msg = json!({"type": "message", "id": "msg_1", "role": "assistant",
                     "content": [{"type": "output_text", "text": "Fatto."}]});
    let events = parsed(&[
        json!({"type": "response.output_item.done", "output_index": 0, "item": msg}),
        json!({"type": "response.completed", "response": {"status": "completed", "output": [msg]}}),
    ]);
    assert_eq!(
        events[1..4],
        [
            StreamEvent::BlockStart {
                choice: None,
                index: 0,
                block: header(BlockKind::Text)
            },
            StreamEvent::TextDelta {
                choice: None,
                index: 0,
                text: "Fatto.".into()
            },
            StreamEvent::BlockEnd {
                choice: None,
                index: 0,
                block: ContentBlock::Text {
                    text: "Fatto.".into(),
                    citations: None,
                    cache: None,
                    ext: None
                }
            },
        ]
    );
}

#[test]
fn truncated_failed_and_cut_streams() {
    let incomplete = parsed(&[
        json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "Inizio"}),
        json!({"type": "response.incomplete", "response": {"status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}, "usage": {"input_tokens": 5, "output_tokens": 9}}}),
    ]);
    assert!(incomplete.contains(&StreamEvent::ChoiceEnd {
        choice: None,
        stop_reason: StopReason::MaxTokens
    }));
    assert!(matches!(incomplete[3], StreamEvent::BlockEnd { .. }));

    let failed = parsed(&[
        json!({"type": "response.failed", "response": {"status": "failed",
        "error": {"code": "context_length_exceeded", "message": "too long"}}}),
    ]);
    assert!(
        matches!(&failed[1], StreamEvent::Error { error } if error.category == ErrorCategory::ContextExceeded)
    );
    assert_eq!(failed.len(), 2, "nothing after the error");

    let cut = parsed(&[
        json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": "Ini"}),
    ]);
    assert!(matches!(cut.last(), Some(StreamEvent::Error { .. })));
}

#[test]
fn openai_tool_search_keeps_deferred_tools_deferred() {
    let req = request(json!({
        "tools": [
            {"kind": "function", "name": "rare", "defer_loading": true, "parameters": {"type": "object", "properties": {}}},
            {"kind": "hosted", "name": "tool_search", "hosted": {"tool": "tool_search", "family": "openai", "config": {"type": "tool_search"}}},
        ],
    }));
    let out = build_request(&req, "gpt-x", Target { reasoning: true }).unwrap();
    assert_eq!(out.body["tools"][0]["defer_loading"], true);
    assert_eq!(out.body["tools"][1], json!({"type": "tool_search"}));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}
