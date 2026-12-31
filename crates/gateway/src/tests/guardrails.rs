//! The content rules on requests (ADR-0063), end to end: what is blocked reaches no
//! provider, what must stay on premises does, and the receipt says it.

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
