//! The content rules (ADR-0063), end to end: what is blocked reaches no provider or, in an
//! answer, no client; what must stay on premises does, and the receipt says it.

use std::sync::atomic::AtomicUsize;

use super::*;

/// An IBAN of the documentation, valid by its check digits.
const IBAN: &str = "IT60X0542811101000000123456";

/// Rules on the organization, the project and the key of the example.
fn rules(doc: &mut Value) {
    let rule = |name: &str, check: Value, action: &str| json!({"name": name, "check": check, "on": ["request"], "action": action});
    let detector = |d: &str| json!({"type": "detectors", "detectors": [d]});
    let set = |level: &str, id: &str, rules: Value| json!({"level": level, "id": id, "organization_id": "org_default01", "rules": rules});
    doc["guardrails"] = json!([
        set(
            "organization",
            "org_default01",
            json!([
                rule("iban-in-casa", detector("iban"), "local"),
                rule("email", detector("email"), "flag"),
            ])
        ),
        set(
            "project",
            "prj_default01",
            json!([
                rule(
                    "aurora",
                    json!({"type": "pattern", "pattern": "(?i)progetto aurora"}),
                    "block"
                ),
                rule(
                    "niente-web",
                    json!({"type": "tools", "deny": ["web_search"]}),
                    "block"
                ),
            ])
        ),
        set(
            "key",
            "key_example0001",
            json!([rule(
                "borea",
                json!({"type": "pattern", "pattern": "borea"}),
                "block"
            ),])
        ),
    ]);
}

/// Every provider of the node: it counts the requests and refuses them.
async fn counting_provider() -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let answer = move || {
        seen.fetch_add(1, Ordering::SeqCst);
        async { StatusCode::INTERNAL_SERVER_ERROR }
    };
    (serve(Router::new().fallback(answer)).await, calls)
}

fn message(text: &str) -> Value {
    json!([{"role": "user", "content": text}])
}

/// The same text in a request of every endpoint, forwarded and translated.
fn everywhere(text: &str) -> Vec<(&'static str, Value)> {
    let responses = |model: &str| json!({"model": model, "input": text});
    let messages =
        |model: &str| json!({"model": model, "max_tokens": 10, "messages": message(text)});
    vec![
        (
            "/v1/chat/completions",
            json!({"model": "local-chat", "messages": message(text)}),
        ),
        (
            "/v1/chat/completions",
            json!({"model": "claude-fast", "stream": true, "messages": message(text)}),
        ),
        ("/v1/messages", messages("claude-fast")),
        ("/v1/messages", messages("local-chat")),
        ("/v1/messages/count_tokens", messages("claude-fast")),
        ("/v1/messages/count_tokens", messages("local-chat")),
        ("/v1/responses", responses("codex-fast")),
        ("/v1/responses", responses("local-chat")),
        (
            "/v1/embeddings",
            json!({"model": "embed-local", "input": ["Ciao", text]}),
        ),
    ]
}

/// What the error says, whatever the dialect.
fn error(out: &str) -> Value {
    let v: Value = serde_json::from_str(out).unwrap_or_else(|_| panic!("{out}"));
    v["error"].clone()
}

/// In every endpoint: no provider sees a blocked request, the receipts and the usage event
/// say which rule, and nothing repeats the text.
#[tokio::test]
async fn a_blocked_request_reaches_no_provider() {
    let (provider, calls) = counting_provider().await;
    let (state, sink, keys) = signing_node(&provider, |doc| {
        with_embeddings(doc);
        rules(doc);
        doc["sidecars"]["bifrost"]["base_url"] = json!(provider.clone());
        // One request an hour: a blocked one does not use it.
        doc["limits"][1]["rate_limits"] =
            json!([{"metric": "requests", "limit": 1, "window_seconds": 3600}]);
    })
    .await;
    let cases = everywhere("Parliamo del Progetto Aurora");
    let served = cases
        .iter()
        .filter(|(uri, _)| !uri.ends_with("count_tokens"))
        .count();
    for (uri, body) in cases {
        let body = body.to_string();
        let (status, h, out) = call_at(&state, uri, body.clone(), Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {out}");
        let e = error(&out);
        assert_eq!(e["code"], "guardrail_blocked", "{uri} {out}");
        assert_eq!(
            e["message"], "blocked by the guardrail project/aurora",
            "{uri}"
        );
        if uri.starts_with("/v1/messages") {
            assert_eq!(h["x-should-retry"], "false");
        }
        let r = receipt(&h);
        assert_eq!(r["attempts"], "0", "{uri}");
        assert_eq!(r["guardrails"], r#"("block:project/aurora")"#, "{uri}");
        let signed = verified(&h, &keys, &body);
        assert_eq!(signed.claims["guardrails"], json!(["block:project/aurora"]));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no provider was called");

    let ev = events(&sink, served).await;
    assert_eq!(ev.len(), served, "count_tokens makes no event");
    for e in &ev {
        assert_valid_event(e);
        assert_eq!(e.data["outcome"]["error_category"], "content_filter");
        assert_eq!(e.data["attempts"], json!([]));
        assert_eq!(
            e.data["guardrails"],
            json!({"matches": [{"level": "project", "rule": "aurora", "action": "block",
                "on": "request", "matches": 1}]})
        );
        assert!(!e.data.to_string().contains("Aurora"), "{}", e.data);
    }
}

/// `local` takes the remote destinations out of the plan, and a failure on premises does
/// not fall back to them.
#[tokio::test]
async fn a_request_kept_on_premises_never_leaves() {
    let text = format!("Il mio conto è {IBAN}");
    let (state, sink) = node_with(&fake_ollama().await, rules).await;
    let body = json!({"model": "local-chat", "messages": message(&text)});
    let (status, h, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let r = receipt(&h);
    assert_eq!((&*r["attempts"], &*r["local"]), ("1", "?1"));
    assert_eq!(r["guardrails"], r#"("local:org/iban-in-casa")"#);
    let ev = events(&sink, 1).await;
    assert_valid_event(&ev[0]);
    assert!(
        ev[0].data.get("constraints").is_none(),
        "the client declared no constraint"
    );

    // Without a destination on premises: an error of the rule, also with other constraints.
    for constraints in ["mode=compatible", "families=(anthropic)"] {
        let mut remote = body.clone();
        remote["model"] = json!("claude-fast");
        let (status, _, out) = chat_with(&state, remote, constraints).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
        assert_eq!(error(&out)["code"], "guardrail_blocked", "{out}");
        assert!(
            out.contains("org/iban-in-casa") && !out.contains(IBAN),
            "{out}"
        );
    }
    // The client had already asked for it: its own constraint is the one not satisfied.
    let mut remote = body.clone();
    remote["model"] = json!("claude-fast");
    let (_, _, out) = chat_with(&state, remote, "local").await;
    assert_eq!(error(&out)["code"], "constraints_unsatisfiable", "{out}");

    // Ollama is down: Anthropic, next in the route, is not tried.
    let (down, _) = node_with("http://127.0.0.1:9", rules).await;
    let (status, h, _) = call(&down, body, Some(KEY)).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let r = receipt(&h);
    assert_eq!((&*r["attempts"], &*r["local"]), ("1", "?1"));
}

/// A flagged request goes on, and the receipt says what no rule could read.
#[tokio::test]
async fn the_receipt_says_what_was_found_and_what_was_not_read() {
    let (state, sink) = node_with(&fake_ollama().await, rules).await;
    let body = json!({"model": "claude-fast", "max_tokens": 10, "messages": [{"role": "user", "content": [
        {"type": "text", "text": "Scrivi a persona@example.com"},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}},
    ]}]});
    let (status, h, out) = call_at(&state, "/v1/messages", body.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        receipt(&h)["guardrails"],
        r#"("unread:image" "flag:org/email")"#
    );
    let ev = events(&sink, 1).await;
    assert_valid_event(&ev[0]);
    assert_eq!(ev[0].data["guardrails"]["unread"], json!(["image"]));
    // Nothing to say, nothing in the receipt.
    let (_, h, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert!(!receipt(&h).contains_key("guardrails"));
}

/// The dry run shows the plan the rules leave.
#[tokio::test]
async fn a_dry_run_shows_the_rules() {
    let (state, sink) = node_with("http://127.0.0.1:9", |doc| {
        with_embeddings(doc);
        rules(doc);
    })
    .await;
    for (uri, body) in everywhere("progetto aurora") {
        let (status, h, out) = dry_run(&state, uri, body.to_string(), None).await;
        let p = plan(status, &out);
        assert_eq!(p["error"]["code"], "guardrail_blocked", "{uri}");
        assert_eq!(p["destinations"], json!([]), "{uri}");
        assert_eq!(p["guardrails"]["matches"][0]["rule"], "aurora", "{uri}");
        assert_eq!(receipt(&h)["guardrails"], r#"("block:project/aurora")"#);
    }
    let chat = json!({"model": "local-chat", "messages": message(IBAN)}).to_string();
    let (status, _, out) = dry_run(&state, "/v1/chat/completions", chat, None).await;
    let p = plan(status, &out);
    assert_eq!(p["error"], Value::Null);
    assert_eq!(p["destinations"][1]["planned"], true);
    assert_eq!(p["destinations"][2]["removed_by"]["reason"], "local");
    assert!(p.get("constraints").is_none());
    assert!(sink.0.lock().unwrap().is_empty());
}

/// A large body is read on another thread, with the same answer; so is a hosted tool.
#[tokio::test]
async fn a_large_body_is_read_too() {
    let (state, _) = node_with("http://127.0.0.1:9", rules).await;
    let long = format!("{} progetto aurora", "parola ".repeat(40_000));
    for (uri, mut body) in everywhere(&long) {
        if uri == "/v1/embeddings" {
            continue;
        }
        body["user"] = json!("x");
        let (status, _, out) = call_at(&state, uri, body.to_string(), Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {out}");
        assert_eq!(error(&out)["code"], "guardrail_blocked", "{uri} {out}");
    }
    let mut body: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    body["tools"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "web_search_preview"}));
    for padding in ["", &long.replace("aurora", "")] {
        body["instructions"] = json!(padding);
        let (_, _, out) = call_at(&state, "/v1/responses", body.to_string(), Some(KEY), &[]).await;
        assert!(out.contains("project/niente-web"), "{out}");
    }
}

/// The console chat has no key: the rules of organization and project apply, those of a
/// key do not. What comes before the plan has no receipt and no rule to report.
#[tokio::test]
async fn the_rules_follow_who_asks() {
    let (state, _) = node_with(&fake_ollama().await, rules).await;
    let body = |text: &str| {
        json!({"model": "local-chat", "max_tokens": 10, "messages": message(text)}).to_string()
    };
    let token = chat_token(|_| {});
    for (text, with_key, in_chat) in [("progetto aurora", 400, 400), ("borea", 400, 200)] {
        let (status, _, out) = call_at(&state, "/v1/messages", body(text), Some(KEY), &[]).await;
        assert_eq!(status, with_key, "{text} {out}");
        let origin = [("origin", CONSOLE)];
        let (status, _, out) =
            call_at(&state, "/v1/messages", body(text), Some(&token), &origin).await;
        assert_eq!(status, in_chat, "{text} {out}");
    }
    let unknown = json!({"model": "no-such-model", "messages": message("progetto aurora")});
    let (status, h, _) = call(&state, unknown, Some(KEY)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!h.contains_key(RECEIPT));
}

/// What a scripted provider did.
#[derive(Default)]
struct Provider {
    calls: AtomicUsize,
    /// Its streams the node has let go.
    closed: AtomicUsize,
}

/// Counts when the stream that holds it is dropped.
struct Closing(Arc<Provider>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

fn sse_of(events: &[Value]) -> String {
    let event = |e: &Value| match e["type"].as_str() {
        Some(name) => format!("event: {name}\ndata: {e}\n\n"),
        None => format!("data: {e}\n\n"),
    };
    events.iter().map(event).collect()
}

/// An answer that says `pieces`, in the dialect of `path`: complete, and as the events of a
/// stream.
fn answer(path: &str, pieces: &[&str]) -> (Value, String) {
    let text = pieces.concat();
    if path.contains("anthropic") {
        let mut events = vec![
            json!({"type": "message_start", "message": {"id": "msg_s", "usage": {"input_tokens": 20, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
        ];
        events.extend(pieces.iter().map(|p| json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": p}})));
        events.extend([
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}}),
            json!({"type": "message_stop"}),
        ]);
        let whole = json!({"id": "msg_1", "type": "message", "role": "assistant", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": text}], "usage": {"input_tokens": 20, "output_tokens": 5}});
        return (whole, sse_of(&events));
    }
    if path.contains("openai") {
        let part = json!({"type": "output_text", "text": text, "annotations": []});
        let item =
            json!({"type": "message", "id": "m1", "role": "assistant", "content": [part.clone()]});
        let whole = json!({"id": "resp_1", "object": "response", "status": "completed", "output": [item.clone()],
            "usage": {"input_tokens": 20, "output_tokens": 5}});
        let mut events = vec![
            json!({"type": "response.created", "response": {"id": "resp_1", "object": "response",
                "created_at": 1_767_000_000, "status": "in_progress", "model": "gpt-5.4-nano", "output": []}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message", "id": "m1", "role": "assistant", "content": []}}),
        ];
        events.extend(pieces.iter().map(|p| json!({"type": "response.output_text.delta", "item_id": "m1", "output_index": 0, "content_index": 0, "delta": p})));
        events.extend([
            json!({"type": "response.output_text.done", "item_id": "m1", "output_index": 0, "content_index": 0, "text": text}),
            json!({"type": "response.content_part.done", "item_id": "m1", "output_index": 0, "content_index": 0, "part": part}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
            json!({"type": "response.completed", "response": whole}),
        ]);
        for (i, e) in events.iter_mut().enumerate() {
            e["sequence_number"] = json!(i);
        }
        return (whole, sse_of(&events));
    }
    let usage = json!({"prompt_tokens": 20, "completion_tokens": 5, "total_tokens": 25});
    let whole = json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}], "usage": usage});
    let mut events: Vec<Value> = pieces
        .iter()
        .map(|p| json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": p}}]}))
        .collect();
    events.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}));
    events.push(json!({"choices": [], "usage": usage}));
    (whole, sse_of(&events) + "data: [DONE]\n\n")
}

/// Every provider of the node, answering with what `script` gives for the path. Its streams
/// come in chunks of seven bytes, which respect no event.
async fn scripted(
    script: impl Fn(&str) -> (String, String) + Clone + Send + Sync + 'static,
) -> (String, Arc<Provider>) {
    let provider = Arc::new(Provider::default());
    let seen = provider.clone();
    let handler = move |uri: axum::http::Uri, Json(body): Json<Value>| async move {
        seen.calls.fetch_add(1, Ordering::SeqCst);
        let (whole, stream) = script(uri.path());
        if body["stream"] != true {
            return ([(header::CONTENT_TYPE, "application/json")], whole).into_response();
        }
        let guard = Closing(seen.clone());
        let chunks: Vec<_> = stream.as_bytes().chunks(7).map(<[u8]>::to_vec).collect();
        let chunks = futures::stream::iter(chunks);
        let body = futures::StreamExt::map(chunks, move |c| {
            let _held = &guard;
            Ok::<_, std::convert::Infallible>(bytes::Bytes::from(c))
        });
        let kind = [(header::CONTENT_TYPE, "text/event-stream")];
        (kind, Body::from_stream(body)).into_response()
    };
    let app = Router::new().fallback(handler);
    let app = app.layer(axum::middleware::from_fn(bifrost_direct_keys));
    (serve(app).await, provider)
}

/// Rules on what the models answer.
fn response_rules(doc: &mut Value) {
    let rule = |name: &str, check: Value, action: &str| json!({"name": name, "check": check, "on": ["response"], "action": action});
    doc["guardrails"] = json!([{"level": "organization", "id": "org_default01", "organization_id": "org_default01", "rules": [
        rule("aurora", json!({"type": "pattern", "pattern": "(?i)progetto aurora"}), "block"),
        rule("email", json!({"type": "detectors", "detectors": ["email"]}), "flag"),
        rule("niente-bash", json!({"type": "tools", "deny": ["Bash", "web_search"]}), "block"),
    ]}]);
}

/// A node with the rules on responses, whose providers are all `url`.
async fn watching(url: &str) -> (Arc<AppState>, Arc<MemorySink>) {
    node_with(url, |doc| {
        response_rules(doc);
        priced(doc);
        doc["sidecars"]["bifrost"]["base_url"] = json!(url);
    })
    .await
}

/// A request of every endpoint that generates, forwarded (`true`) and translated.
fn askers(stream: bool) -> Vec<(&'static str, bool, String)> {
    let chat = json!({"model": "local-chat", "stream": stream, "messages": message("Ciao")});
    let mut local = chat.clone();
    local["max_tokens"] = json!(10);
    let mut remote = local.clone();
    remote["model"] = json!("claude-fast");
    vec![
        ("/v1/chat/completions", false, chat.to_string()),
        ("/v1/messages", true, remote.to_string()),
        ("/v1/messages", false, local.to_string()),
        ("/v1/responses", true, codex_body("codex-fast", stream)),
        (
            "/v1/responses",
            false,
            json!({"model": "local-chat", "stream": stream, "input": "Ciao"}).to_string(),
        ),
    ]
}

/// A complete answer the rules refuse: the client gets the error alone, no other deployment
/// is tried, and what the provider did is counted.
#[tokio::test]
async fn a_blocked_response_never_reaches_the_client() {
    let (url, provider) = scripted(|path| {
        let (whole, stream) = answer(path, &["Ecco il Progetto Aurora"]);
        (whole.to_string(), stream)
    })
    .await;
    let (state, sink) = watching(&url).await;
    for (i, (uri, faithful, body)) in askers(false).into_iter().enumerate() {
        let (status, h, out) = call_at(&state, uri, body, Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {out}");
        let e = error(&out);
        assert_eq!(e["code"], "guardrail_blocked", "{uri} {out}");
        assert_eq!(e["message"], "blocked by the guardrail org/aurora");
        assert!(!out.contains("Ecco"), "{out}");
        let r = receipt(&h);
        assert_eq!(r["attempts"], "1", "{uri}");
        assert!(
            !r.contains_key("guardrails"),
            "the receipt is about the request"
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), i + 1, "no fallback");

        let ev = &events(&sink, i + 1).await[i];
        assert_valid_event(ev);
        let d = &ev.data;
        assert_eq!(d["outcome"]["status"], "error", "{uri} {d}");
        assert_eq!(d["outcome"]["error_category"], "content_filter");
        assert_eq!(d["outcome"]["http_status"], 400);
        assert_eq!(d["usage"]["input_tokens"], 20, "{uri} {d}");
        assert_eq!(d["usage"]["output_tokens"], 5);
        assert!(d["deployment"]["id"].is_string(), "{d}");
        if !faithful {
            assert_eq!(d["cost"]["amount"], "0.00025", "{uri} {d}");
        }
        assert_eq!(
            d["guardrails"],
            json!({"matches": [{"level": "organization", "rule": "aurora", "action": "block",
                "on": "response", "matches": 1}]})
        );
        assert!(!d.to_string().contains("Progetto"), "{d}");
    }
}

/// The last event is a `response.failed` that goes on from the others: same response, next
/// number.
fn assert_ends_as_codex_reads(out: &str) {
    let events: Vec<Value> = out
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    let last = events.last().unwrap();
    assert!(out.contains("event: response.failed\n"), "{out}");
    assert_eq!(last["type"], "response.failed", "{last}");
    assert_eq!(last["response"]["status"], "failed", "{last}");
    let first = &events[0]["response"];
    for field in ["id", "object", "created_at", "model"] {
        assert!(!first[field].is_null(), "{field}: {first}");
        assert_eq!(last["response"][field], first[field], "{field}");
    }
    for (i, e) in events.iter().enumerate() {
        assert_eq!(e["sequence_number"], i, "{e}");
    }
}

/// In a stream, what was sent before stays; the event that completes the match does not
/// leave, the error of the dialect takes its place, and the provider is let go.
#[tokio::test]
async fn a_stream_stops_at_the_event_that_completes_the_match() {
    let (url, provider) = scripted(|path| {
        let (whole, mut stream) = answer(path, &["Parlo del Proge", "tto ", "Aurora", " e basta"]);
        // Much more than any buffer on the way: only a closed connection ends it early.
        stream.push_str(&": filler\n\n".repeat(1_000_000));
        (whole.to_string(), stream)
    })
    .await;
    let (state, sink) = watching(&url).await;
    for (i, (uri, _, body)) in askers(true).into_iter().enumerate() {
        let (status, _, out) = call_at(&state, uri, body, Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::OK, "{uri} {out}");
        assert!(out.contains("Proge") && out.contains("tto "), "{uri} {out}");
        assert!(!out.contains("Aurora"), "{uri} {out}");
        assert!(!out.contains("basta"), "{uri} {out}");
        let last = out.trim_end().rsplit("\n\n").next().unwrap();
        let data = last.lines().find_map(|l| l.strip_prefix("data: ")).unwrap();
        let e: Value = serde_json::from_str(data).unwrap();
        let e = if e["error"].is_object() {
            &e["error"]
        } else if e["response"].is_object() {
            &e["response"]["error"]
        } else {
            &e
        };
        // Codex asks again after any code it does not know.
        let code = if uri == "/v1/responses" {
            assert_ends_as_codex_reads(&out);
            "invalid_prompt"
        } else {
            "guardrail_blocked"
        };
        assert_eq!(e["code"], code, "{uri} {last}");
        assert_eq!(e["message"], "blocked by the guardrail org/aurora");
        for _ in 0..200 {
            if provider.closed.load(Ordering::SeqCst) > i {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(provider.closed.load(Ordering::SeqCst), i + 1, "{uri}");
        assert_eq!(provider.calls.load(Ordering::SeqCst), i + 1, "no fallback");

        let ev = &events(&sink, i + 1).await[i];
        assert_valid_event(ev);
        let d = &ev.data;
        assert_eq!(d["outcome"]["status"], "error", "{uri} {d}");
        assert_eq!(d["outcome"]["error_category"], "content_filter");
        assert_eq!(d["usage"]["source"], "estimated", "{uri} {d}");
        assert!(d["usage"]["output_tokens"].as_u64() > Some(0), "{uri} {d}");
        assert_eq!(d["guardrails"]["matches"][0]["rule"], "aurora", "{uri}");
        assert_eq!(d["guardrails"]["matches"][0]["matches"], 1, "{uri}");
        assert!(!d.to_string().contains("Aurora"), "{d}");
    }
}

/// Rules that find nothing to stop change nothing: the same bytes of the provider, or the
/// same answer as without rules. What they flag is counted once, however the stream cuts it
/// and however many times the provider repeats it.
#[tokio::test]
async fn a_response_the_rules_let_through_is_the_same() {
    let pieces = ["Scrivi a perso", "na@example", ".com, ciao"];
    let (url, _) = scripted(move |path| {
        let (whole, stream) = answer(path, &pieces);
        (whole.to_string(), stream)
    })
    .await;
    let (state, sink) = watching(&url).await;
    let (plain, _) = node_with(&url, |doc| {
        doc["sidecars"]["bifrost"]["base_url"] = json!(url);
    })
    .await;
    let mut n = 0;
    for stream in [false, true] {
        for (uri, faithful, body) in askers(stream) {
            let (status, _, out) = call_at(&state, uri, body.clone(), Some(KEY), &[]).await;
            assert_eq!(status, StatusCode::OK, "{uri} {out}");
            if faithful {
                let path = if uri == "/v1/messages" {
                    "anthropic"
                } else {
                    "openai"
                };
                let (whole, events) = answer(path, &pieces);
                let sent = if stream { events } else { whole.to_string() };
                assert_eq!(out, sent, "{uri}");
            } else {
                // The ids and the times change at every request; their length does not.
                let (_, _, without) = call_at(&plain, uri, body, Some(KEY), &[]).await;
                assert_eq!(out.len(), without.len(), "{uri} {out} {without}");
            }
            n += 1;
            let ev = &events(&sink, n).await[n - 1];
            assert_valid_event(ev);
            let d = &ev.data;
            assert_eq!(d["outcome"]["status"], "success", "{uri} {d}");
            assert_eq!(d["usage"]["input_tokens"], 20, "{uri} {d}");
            assert_eq!(d["usage"]["output_tokens"], 5, "{uri} {d}");
            assert_eq!(
                d["guardrails"],
                json!({"matches": [{"level": "organization", "rule": "email", "action": "flag",
                    "on": "response", "matches": 1}]}),
                "{uri} {stream}"
            );
        }
    }
}

/// The tools the model calls, and those the provider runs, are stopped with the event that
/// names them.
#[tokio::test]
async fn a_forbidden_tool_is_never_called() {
    let call = |kind: &str, name: &str| {
        sse_of(&[
            json!({"type": "message_start", "message": {"id": "msg_s", "usage": {"input_tokens": 20, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": kind, "id": "t1", "name": name, "input": {}}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"command\": \"ls\"}"}}),
        ])
    };
    let item = |item: Value| {
        sse_of(&[
            json!({"type": "response.created", "response": {"id": "resp_1"}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": item}),
        ])
    };
    let (messages, responses) = ("/v1/messages", "/v1/responses");
    for (uri, stream, name) in [
        (messages, call("tool_use", "Bash"), "Bash"),
        (
            messages,
            call("server_tool_use", "web_search"),
            "web_search",
        ),
        (
            responses,
            item(
                json!({"type": "function_call", "id": "f1", "call_id": "c1", "name": "Bash", "arguments": ""}),
            ),
            "Bash",
        ),
        (
            responses,
            item(json!({"type": "web_search_call", "id": "w1", "status": "in_progress"})),
            "web_search",
        ),
    ] {
        let (url, _) = scripted(move |_| (String::new(), stream.clone())).await;
        let (state, sink) = watching(&url).await;
        let body = askers(true)
            .into_iter()
            .find(|(u, faithful, _)| *u == uri && *faithful)
            .unwrap()
            .2;
        let (_, _, out) = call_at(&state, uri, body, Some(KEY), &[]).await;
        assert!(out.contains("org/niente-bash"), "{uri} {out}");
        assert!(!out.contains(name) && !out.contains("command"), "{out}");
        let ev = events(&sink, 1).await;
        assert_eq!(
            ev[0].data["guardrails"]["matches"][0]["rule"],
            "niente-bash"
        );
    }
}

/// With rules on the response, what the node cannot read does not go through.
#[tokio::test]
async fn an_unreadable_answer_is_an_error() {
    let garbage = || {
        let stream = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\ndata: Progetto Aurora\n\n";
        ("Progetto Aurora".to_string(), stream.to_string())
    };
    let (url, _) = scripted(move |_| garbage()).await;
    let (state, sink) = watching(&url).await;
    for stream in [false, true] {
        for (uri, _, body) in askers(stream).into_iter().filter(|a| a.1) {
            let (status, _, out) = call_at(&state, uri, body, Some(KEY), &[]).await;
            let expected = if stream { 200 } else { 502 };
            assert_eq!(status, expected, "{uri} {out}");
            assert!(out.contains("cannot read"), "{uri} {out}");
            assert!(!out.contains("Aurora"), "{uri} {out}");
        }
    }
    for e in events(&sink, 4).await {
        assert_eq!(e.data["outcome"]["error_category"], "provider_error");
    }
}

/// A long answer is read on another thread, with the same outcome.
#[tokio::test]
async fn a_large_response_is_read_too() {
    let (url, _) = scripted(|path| {
        let long = format!("{} progetto aurora", "parola ".repeat(40_000));
        let (whole, stream) = answer(path, &[&long]);
        (whole.to_string(), stream)
    })
    .await;
    let (state, _) = watching(&url).await;
    for (uri, _, body) in askers(false) {
        let (status, _, out) = call_at(&state, uri, body, Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(error(&out)["code"], "guardrail_blocked", "{uri} {out}");
    }
}
