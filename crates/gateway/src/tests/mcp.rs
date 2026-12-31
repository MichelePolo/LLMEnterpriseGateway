//! The MCP gateway (ADR-0064), end to end against a fake server.

use lgw_config::secrets::NodeKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

const NEW: &str = "2026-07-28";
const GITHUB: &str = "/mcp/github";

/// What a fake MCP server received.
#[derive(Clone)]
struct Got {
    headers: HeaderMap,
    body: Value,
}

type Seen = Arc<Mutex<Vec<Got>>>;

fn result(got: &Got, result: Value) -> Response {
    Json(json!({"jsonrpc": "2.0", "id": got.body["id"], "result": result})).into_response()
}

async fn mcp_server(
    answer: impl Fn(&Got) -> Response + Clone + Send + Sync + 'static,
) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let keep = seen.clone();
    let handler = move |headers: HeaderMap, Json(body): Json<Value>| {
        let got = Got { headers, body };
        let response = answer(&got);
        keep.lock().unwrap().push(got);
        async move { response }
    };
    (
        serve(Router::new().route("/mcp", post(handler))).await,
        seen,
    )
}

/// A node with the server `github` of the example at `url`, changed by `edit`.
async fn node_at(url: &str, edit: impl FnOnce(&mut Value)) -> Arc<AppState> {
    recording_node(url, edit).await.0
}

async fn recording_node(
    url: &str,
    edit: impl FnOnce(&mut Value),
) -> (Arc<AppState>, Arc<MemorySink>) {
    let url = format!("{url}/mcp");
    node_with("http://127.0.0.1:9", |doc| {
        doc["mcp_servers"][0]["url"] = json!(url);
        doc["policies"] = json!([]);
        doc["guardrails"] = json!([]);
        edit(doc);
    })
    .await
}

/// The data of the first `n` events, each valid for the schema.
async fn calls(sink: &MemorySink, n: usize) -> Vec<Value> {
    let schema = include_str!("../../../../spec/schemas/events/0.1/mcp-call.schema.json");
    let schema = jsonschema::validator_for(&serde_json::from_str(schema).unwrap()).unwrap();
    let events = events(sink, n).await;
    assert_eq!(events.len(), n);
    let data = events.into_iter().map(|e| {
        let whole = serde_json::to_value(&e).unwrap();
        let errors: Vec<_> = schema.iter_errors(&whole).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?} in {whole}");
        e.data
    });
    data.collect()
}

/// Rules of the organization: (name, check, on, action).
fn rules(doc: &mut Value, rules: &[(&str, Value, &str, &str)]) {
    let rules = rules.iter().map(|(name, check, on, action)| {
        json!({"name": name, "check": check, "on": [on], "action": action})
    });
    doc["guardrails"] = json!([{
        "level": "organization", "id": "org_default01", "organization_id": "org_default01",
        "rules": rules.collect::<Vec<_>>(),
    }]);
}

fn word(word: &str) -> Value {
    json!({"type": "pattern", "pattern": word})
}

/// What the model reads of a call the gateway stopped.
fn stopped(answer: &Value) -> String {
    assert_eq!(answer["result"]["isError"], true, "{answer}");
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("[gateway] "), "{text}");
    text.to_string()
}

fn message(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
}

/// A message as an older client sends it, which needs no headers.
async fn ask(state: &Arc<AppState>, body: &Value) -> (StatusCode, Value) {
    let (status, headers, text) = call_at(state, GITHUB, body.to_string(), Some(KEY), &[]).await;
    assert!(headers.contains_key(REQUEST_ID_HEADER));
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

fn search(query: &str) -> Value {
    let params = json!({"name": "search_issues", "arguments": {"query": query}});
    message("tools/call", params)
}

fn done(got: &Got) -> Response {
    result(
        got,
        json!({"resultType": "complete", "content": [{"type": "text", "text": "found"}]}),
    )
}

#[tokio::test]
async fn who_may_call_the_address() {
    let (url, seen) = mcp_server(done).await;
    let state = node_at(&url, |doc| {
        doc["mcp_servers"][1]["project_ids"] = json!(["prj_onlylocal1"]);
    })
    .await;
    let list = message("tools/list", json!({})).to_string();
    for method in ["GET", "DELETE"] {
        let request = Request::builder().method(method).uri(GITHUB);
        let request = request.body(Body::empty()).unwrap();
        let response = app(state.clone()).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
    let origin = [("origin", "http://localhost:5173")];
    let (status, _, _) = call_at(&state, GITHUB, list.clone(), Some(KEY), &origin).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for key in [None, Some("wrong")] {
        let (status, headers, text) = call_at(&state, GITHUB, list.clone(), key, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!headers.contains_key("www-authenticate"));
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["error"]["code"], -32600);
        assert_eq!(body["id"], Value::Null);
    }
    // Not assigned to the project, or not there: the same answer.
    let mut answers = Vec::new();
    for uri in ["/mcp/wiki", "/mcp/nothing"] {
        let (status, _, text) = call_at(&state, uri, list.clone(), Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        answers.push(text);
    }
    assert_eq!(answers[0], answers[1]);

    let huge = "x".repeat(browser::MAX_BODY_BYTES + 1);
    let (status, _, text) = call_at(&state, GITHUB, huge, Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["jsonrpc"],
        "2.0"
    );

    let empty = Arc::new(AppState::new(None, Metering::start("/t".into(), vec![])));
    let (status, _, text) = call_at(&empty, GITHUB, list, Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(text.contains("jsonrpc"), "{text}");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_a_policy_forbids_is_neither_listed_nor_called() {
    let (url, seen) = mcp_server(done).await;
    let state = node_at(&url, |doc| {
        doc["policies"] = json!([{
            "id": "pol_mcprules01", "organization_id": "org_default01", "name": "mcp",
            "source": "forbid (principal, action == Lgw::Action::\"call_tool\", resource) when { resource.name == \"create_issue\" };\nforbid (principal, action == Lgw::Action::\"read_resource\", resource) when { resource.uri == \"file:///docs/a b\" };",
        }]);
    })
    .await;
    let (_, hello) = ask(
        &state,
        &message("initialize", json!({"protocolVersion": "2025-06-18"})),
    )
    .await;
    assert_eq!(hello["result"]["serverInfo"]["name"], "github");
    let (_, listed) = ask(&state, &message("tools/list", json!({}))).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "search_issues");

    let refused = |name: &str| {
        message(
            "tools/call",
            json!({"name": name, "arguments": {"title": "x"}}),
        )
    };
    let (status, forbidden) = ask(&state, &refused("create_issue")).await;
    assert_eq!(status, StatusCode::OK);
    let (_, unknown) = ask(&state, &refused("invented")).await;
    assert_eq!(forbidden, unknown);
    assert_eq!(unknown["error"]["code"], -32602);
    // Another writing of the forbidden address, through an approved template.
    let read = message("resources/read", json!({"uri": "file:///docs/%61%20b"}));
    assert_eq!(ask(&state, &read).await.1["error"]["code"], -32002);
    assert!(seen.lock().unwrap().is_empty());

    let (status, _, _) = call_at(
        &state,
        GITHUB,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_call_carries_the_credential_of_the_server_and_nothing_of_the_client() {
    let (logs, _guard) = capture_logs();
    let (url, seen) = mcp_server(done).await;
    let state = node_at(&url, |_| {}).await;
    let meta = json!({"io.modelcontextprotocol/protocolVersion": NEW,
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "claude-code", "version": "1"}});
    let body = message(
        "tools/call",
        json!({"name": "search_issues",
        "arguments": {"query": "very private"}, "_meta": meta}),
    );
    let headers = [
        ("mcp-protocol-version", NEW),
        ("mcp-method", "tools/call"),
        ("mcp-name", "search_issues"),
        ("cookie", "a=b"),
        ("x-of-the-client", "1"),
    ];
    let (status, _, text) = call_at(&state, GITHUB, body.to_string(), Some(KEY), &headers).await;
    assert_eq!(status, StatusCode::OK);
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["result"]["content"][0]["text"], "found");
    assert_eq!(answer["result"]["resultType"], "complete");

    let got = seen.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let runtime = state.current().unwrap();
    let secrets = runtime.snapshot.document.secrets.as_ref().unwrap();
    let secrets = secrets.open(&node_key()).unwrap().content;
    let credential = secrets.mcp_credential("mcp_github00001").unwrap();
    assert_eq!(
        got[0].headers["authorization"],
        format!("Bearer {credential}")
    );
    assert!(!got[0].headers.contains_key("cookie"));
    assert!(!got[0].headers.contains_key("x-of-the-client"));
    let sent = got[0].body.to_string();
    assert!(!sent.contains("claude-code"), "{sent}");

    // An invented name can be any text.
    let invented = message("tools/call", json!({"name": "secret name"}));
    ask(&state, &invented).await;
    let text = logs.text();
    let line = text.lines().find(|l| l.contains("MCP call")).unwrap();
    assert!(
        line.contains("search_issues") && line.contains("success"),
        "{line}"
    );
    assert!(text.contains("unknown_item"), "{text}");
    for hidden in ["very private", "secret name", "found\"", credential, KEY] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
}

#[tokio::test]
async fn a_call_the_gateway_stops_is_readable_by_the_model() {
    let (url, seen) = mcp_server(done).await;
    // The node cannot open the credentials: it never calls without.
    let snapshot = snapshot_with("http://127.0.0.1:9", |doc| {
        doc["mcp_servers"][0]["url"] = json!(format!("{url}/mcp"));
        doc["policies"] = json!([]);
    })
    .await;
    let other = NodeKey::from_token("lgw_node_of-somebody-else");
    let runtime = Runtime::new(snapshot, Some(&other)).unwrap();
    let metering = Metering::start("/t".into(), vec![]);
    let state = Arc::new(AppState::new(Some(runtime), metering));
    let (status, answer) = ask(&state, &search("x")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(stopped(&answer).contains("does not answer"));
    // The egress rules of the organization do not allow the address.
    let state = node_at(&url, |doc| {
        doc["installation"]["egress_allowlist"] =
            json!([{"cidr_or_host": "127.0.0.1/32", "organization_ids": ["org_another001"]}]);
    })
    .await;
    assert!(stopped(&ask(&state, &search("x")).await.1).contains("does not answer"));
    let read = message("resources/read", json!({"uri": "file:///docs/README.md"}));
    let (status, answer) = ask(&state, &read).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["error"]["code"], 50201);
    assert_eq!(answer["error"]["data"]["code"], "server_unavailable");
    assert!(seen.lock().unwrap().is_empty());
    // The server refuses the credential.
    let (url, _) = mcp_server(|_| StatusCode::UNAUTHORIZED.into_response()).await;
    let state = node_at(&url, |_| {}).await;
    assert!(stopped(&ask(&state, &search("x")).await.1).contains("credential"));
}

/// A server that sends two notifications of progress and then, unless `forever`, the result.
fn slow(forever: bool) -> impl Fn(&Got) -> Response + Clone + Send + Sync + 'static {
    move |got: &Got| {
        let token = &got.body["params"]["_meta"]["progressToken"];
        let mut text = String::new();
        for n in 1..=2 {
            let params = json!({"progressToken": token, "progress": n});
            let message =
                json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": params});
            text.push_str(&format!("data: {message}\n\n"));
        }
        let start = futures::stream::iter([Ok::<_, std::io::Error>(text)]);
        let kind = [(header::CONTENT_TYPE, "text/event-stream")];
        if forever {
            let alive = Alive::new();
            let end = futures::stream::poll_fn(move |_| {
                let _alive = &alive;
                std::task::Poll::Pending
            });
            return (
                kind,
                Body::from_stream(futures::StreamExt::chain(start, end)),
            )
                .into_response();
        }
        let answer = json!({"jsonrpc": "2.0", "id": got.body["id"], "result": {"content": []}});
        let end = futures::stream::iter([Ok(format!("data: {answer}\n\n"))]);
        (
            kind,
            Body::from_stream(futures::StreamExt::chain(start, end)),
        )
            .into_response()
    }
}

/// Calls the fake server is still working at, in this thread.
struct Alive;

thread_local! {
    static WORKING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Alive {
    fn new() -> Self {
        WORKING.set(WORKING.get() + 1);
        Self
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        WORKING.set(WORKING.get() - 1);
    }
}

fn search_with_progress() -> Value {
    let mut body = search("x");
    body["params"]["_meta"] = json!({"progressToken": "mine"});
    body
}

#[tokio::test]
async fn progress_reaches_the_client_as_it_comes() {
    let (url, _) = mcp_server(slow(false)).await;
    let state = node_at(&url, |_| {}).await;
    let body = search_with_progress().to_string();
    let (status, headers, text) = call_at(&state, GITHUB, body, Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(headers.contains_key(REQUEST_ID_HEADER));
    let messages: Vec<Value> = text
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(messages.len(), 3, "{text}");
    for (i, m) in messages[..2].iter().enumerate() {
        assert_eq!(
            m["params"],
            json!({"progressToken": "mine", "progress": i + 1})
        );
    }
    assert_eq!(messages[2]["id"], 1);
    assert_eq!(messages[2]["result"], json!({"content": []}));
    // A client that did not ask gets one JSON body from the same server.
    let (_, headers, _) = call_at(&state, GITHUB, search("x").to_string(), Some(KEY), &[]).await;
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
}

/// The client closes its connection while the server works: the node closes its own.
#[tokio::test]
async fn a_client_that_leaves_cancels_the_call() {
    let (url, _) = mcp_server(slow(true)).await;
    let (state, sink) = recording_node(&url, |_| {}).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let node = app(state.clone());
    tokio::spawn(async move { axum::serve(listener, node).await.unwrap() });
    let until = async |wanted: usize| {
        for _ in 0..300 {
            if WORKING.get() == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never {wanted} calls at work");
    };
    for (body, streamed) in [(search("x"), false), (search_with_progress(), true)] {
        let body = body.to_string();
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        let head = format!(
            "POST {GITHUB} HTTP/1.1\r\nhost: node\r\nauthorization: Bearer {KEY}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        client.write_all((head + &body).as_bytes()).await.unwrap();
        until(1).await;
        if streamed {
            let mut buffer = [0; 64];
            client.read_exact(&mut buffer).await.unwrap();
        }
        assert_eq!(WORKING.get(), 1);
        drop(client);
        until(0).await;
    }
    for call in calls(&sink, 2).await {
        assert_eq!(call["outcome"], json!({"status": "client_aborted"}));
    }
}

#[tokio::test]
async fn a_new_snapshot_closes_the_sessions_of_a_changed_server() {
    let (url, seen) = mcp_server(|got| match got.body["method"].as_str().unwrap() {
        "initialize" => {
            let hello = json!({"protocolVersion": "2025-11-25", "capabilities": {}});
            let mut response = result(got, hello);
            let session = axum::http::HeaderValue::from_static("s1");
            response.headers_mut().insert("mcp-session-id", session);
            response
        }
        "tools/call" => done(got),
        _ => StatusCode::ACCEPTED.into_response(),
    })
    .await;
    let old = |doc: &mut Value| doc["mcp_servers"][0]["protocol"] = json!("2025-11-25");
    let state = node_at(&url, old).await;
    let greetings = || {
        let seen = seen.lock().unwrap();
        seen.iter()
            .filter(|g| g.body["method"] == "initialize")
            .count()
    };
    for _ in 0..2 {
        let (_, answer) = ask(&state, &search("x")).await;
        assert_eq!(answer["result"]["content"][0]["text"], "found", "{answer}");
    }
    assert_eq!(greetings(), 1);
    // The same server in a new snapshot keeps the session; another address does not.
    for (address, wanted) in [("/mcp", 1), ("/mcp?team=b", 2)] {
        let snapshot = snapshot_with("http://127.0.0.1:9", |doc| {
            old(doc);
            doc["mcp_servers"][0]["url"] = json!(format!("{url}{address}"));
            doc["policies"] = json!([]);
        })
        .await;
        state.replace(Runtime::new(snapshot, Some(&node_key())).unwrap());
        ask(&state, &search("x")).await;
        assert_eq!(greetings(), wanted, "{address}");
    }
}

#[tokio::test]
async fn a_rule_on_requests_stops_the_call_before_the_server() {
    let (url, seen) = mcp_server(done).await;
    let edit = |on_premises: bool| {
        move |doc: &mut Value| {
            doc["mcp_servers"][0]["on_premises"] = json!(on_premises);
            doc["limits"] = json!([{"level": "key", "id": "key_example0001", "organization_id": "org_default01",
                "rate_limits": [{"metric": "mcp_calls", "limit": 3, "window_seconds": 3600}]}]);
            rules(
                doc,
                &[
                    ("vista", word("aurora"), "request", "flag"),
                    ("ferma", word("borea"), "request", "block"),
                    ("in-casa", word("cometa"), "request", "local"),
                ],
            );
        }
    };
    let (state, sink) = recording_node(&url, edit(false)).await;
    let (status, answer) = ask(&state, &search("borea")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(stopped(&answer).contains("org/ferma"));
    let (_, answer) = ask(&state, &search("cometa")).await;
    let text = stopped(&answer);
    assert!(
        text.contains("org/in-casa") && text.contains("on premises"),
        "{text}"
    );
    // Another writing of the same address.
    let read = message("resources/read", json!({"uri": "file:///docs/b%6Frea"}));
    let (_, answer) = ask(&state, &read).await;
    assert_eq!(answer["error"]["code"], 40001);
    assert_eq!(answer["error"]["data"]["code"], "guardrail_blocked");
    assert!(seen.lock().unwrap().is_empty());
    // Over the size read on the thread of the request.
    let large = search(&format!("{} borea", "x".repeat(70_000)));
    assert!(stopped(&ask(&state, &large).await.1).contains("org/ferma"));
    assert!(seen.lock().unwrap().is_empty());
    // What was stopped did not count: three calls are left.
    for _ in 0..3 {
        let (_, answer) = ask(&state, &search("aurora")).await;
        assert_eq!(answer["result"]["content"][0]["text"], "found", "{answer}");
    }
    assert!(stopped(&ask(&state, &search("aurora")).await.1).contains("seconds"));

    let calls = calls(&sink, 8).await;
    for (i, rule, action) in [
        (0, "ferma", "block"),
        (1, "in-casa", "local"),
        (2, "ferma", "block"),
    ] {
        assert_eq!(
            calls[i]["outcome"],
            json!({"status": "denied", "code": "guardrail_blocked"})
        );
        assert_eq!(
            calls[i]["guardrails"],
            json!({"matches": [{"level": "organization", "rule": rule, "action": action, "on": "request", "matches": 1}]})
        );
        assert!(calls[i].get("server_protocol").is_none());
    }
    // The template, never the address.
    assert_eq!(calls[2]["item"], "file:///docs/{page}");
    assert!(!calls[2].to_string().contains("rea\""));
    assert_eq!(calls[4]["outcome"], json!({"status": "success"}));
    assert_eq!(calls[4]["guardrails"]["matches"][0]["action"], "flag");

    // The same server, on premises.
    let state = node_at(&url, edit(true)).await;
    let (_, answer) = ask(&state, &search("cometa")).await;
    assert_eq!(answer["result"]["content"][0]["text"], "found");
}

#[tokio::test]
async fn a_tool_a_rule_forbids_is_as_if_it_were_not_there() {
    let (url, seen) = mcp_server(done).await;
    let deny = json!({"type": "tools", "deny": ["mcp__github__create_*"]});
    let names = async |state: &Arc<AppState>| {
        let (_, listed) = ask(state, &message("tools/list", json!({}))).await;
        let tools = listed["result"]["tools"].as_array().unwrap().clone();
        let names = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string());
        names.collect::<Vec<_>>()
    };
    let create = |name: &str| {
        let arguments = json!({"title": "x"});
        message("tools/call", json!({"name": name, "arguments": arguments}))
    };
    // A rule on responses is for what the model calls: here the gateway runs the call.
    for (on, action) in [("response", "block"), ("request", "local")] {
        let (state, sink) = recording_node(&url, |doc| {
            rules(doc, &[("niente", deny.clone(), on, action)])
        })
        .await;
        assert_eq!(names(&state).await, ["search_issues"]);
        let (_, forbidden) = ask(&state, &create("create_issue")).await;
        let (_, unknown) = ask(&state, &create("invented")).await;
        assert_eq!(forbidden, unknown);
        assert_eq!(unknown["error"]["code"], -32602);
        let calls = calls(&sink, 2).await;
        assert_eq!(calls[0]["item"], "create_issue");
        assert_eq!(calls[0]["outcome"]["code"], "guardrail_blocked");
        assert_eq!(calls[0]["guardrails"]["matches"][0]["rule"], "niente");
        assert_eq!(calls[1]["outcome"]["code"], "unknown_item");
        assert!(calls[1].get("item").is_none());
        assert_eq!(calls[1]["request_bytes"], 13);
    }
    assert!(seen.lock().unwrap().is_empty());
    let (state, sink) = recording_node(&url, |doc| {
        rules(doc, &[("vista", deny.clone(), "response", "flag")]);
    })
    .await;
    assert_eq!(names(&state).await.len(), 2);
    ask(&state, &create("create_issue")).await;
    let calls = calls(&sink, 1).await;
    assert_eq!(calls[0]["guardrails"]["matches"][0]["rule"], "vista");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_rule_on_responses_stops_everything_the_server_gives() {
    let secret = |got: &Got| {
        let id = &got.body["id"];
        let query = got.body["params"]["arguments"]["query"].as_str();
        let error = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -5, "message": "borea"}});
        match query {
            Some("error") => Json(error).into_response(),
            Some("image") => {
                let image = json!({"type": "image", "data": "aGk=", "mimeType": "image/png"});
                result(
                    got,
                    json!({"content": [image], "structuredContent": {"n": "aurora"}}),
                )
            }
            _ => result(
                got,
                json!({"content": [{"type": "text", "text": "la borea"}]}),
            ),
        }
    };
    let edit = |doc: &mut Value| {
        rules(
            doc,
            &[
                ("vista", word("aurora"), "response", "flag"),
                ("ferma", word("borea"), "response", "block"),
            ],
        );
    };
    let (url, seen) = mcp_server(secret).await;
    let (state, sink) = recording_node(&url, edit).await;
    for query in ["result", "error"] {
        let (_, answer) = ask(&state, &search(query)).await;
        let text = stopped(&answer);
        assert!(
            text.contains("org/ferma") && text.contains("carried out"),
            "{text}"
        );
        assert!(!answer.to_string().contains("borea"));
    }
    let (_, answer) = ask(&state, &search("image")).await;
    assert_eq!(answer["result"]["content"][0]["data"], "aGk=");
    assert_eq!(seen.lock().unwrap().len(), 3);
    let calls = calls(&sink, 3).await;
    assert_eq!(calls[0]["outcome"]["code"], "guardrail_blocked");
    assert_eq!(calls[0]["server_protocol"], NEW);
    assert!(calls[0]["response_bytes"].as_u64().unwrap() > 20);
    assert!(calls[1].get("response_bytes").is_none());
    assert_eq!(calls[2]["outcome"]["status"], "success");
    assert_eq!(calls[2]["guardrails"]["unread"], json!(["image"]));
    assert_eq!(calls[2]["guardrails"]["matches"][0]["rule"], "vista");
}

/// A rule finds something in the news of a call: it ends there, on both sides.
#[tokio::test]
async fn a_rule_on_responses_reads_the_progress_too() {
    let (url, _) = mcp_server(slow(true)).await;
    // The second notification, and never the token the client chose.
    let (state, sink) = recording_node(&url, |doc| {
        rules(
            doc,
            &[
                ("ferma", word("^2$"), "response", "block"),
                ("token", word("mine"), "response", "block"),
            ],
        );
    })
    .await;
    let body = search_with_progress().to_string();
    let (_, _, text) = call_at(&state, GITHUB, body, Some(KEY), &[]).await;
    let messages: Vec<Value> = text
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(messages.len(), 2, "{text}");
    assert_eq!(messages[0]["params"]["progress"], 1);
    assert!(stopped(&messages[1]).contains("org/ferma"));
    let calls = calls(&sink, 1).await;
    assert_eq!(calls[0]["outcome"]["code"], "guardrail_blocked");
    for _ in 0..300 {
        if WORKING.get() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the server still works");
}

#[tokio::test]
async fn every_call_leaves_one_event_without_its_content() {
    let answers = |got: &Got| {
        let query = got.body["params"]["arguments"]["query"]
            .as_str()
            .unwrap_or("");
        let id = &got.body["id"];
        match query {
            "very private" => done(got),
            "tool error" => result(got, json!({"content": [], "isError": true})),
            "error" => {
                let error = json!({"code": -5, "message": "very private"});
                Json(json!({"jsonrpc": "2.0", "id": id, "error": error})).into_response()
            }
            "broken" => result(got, json!({"resultType": "other"})),
            _ => StatusCode::BAD_GATEWAY.into_response(),
        }
    };
    let (url, _) = mcp_server(answers).await;
    let (state, sink) = recording_node(&url, |doc| {
        doc["policies"] = json!([{
            "id": "pol_mcprules01", "organization_id": "org_default01", "name": "mcp",
            "source": "forbid (principal, action == Lgw::Action::\"call_tool\", resource) when { resource.name == \"create_issue\" };",
        }]);
    })
    .await;
    // None of these is a call.
    ask(&state, &message("tools/list", json!({}))).await;
    let bad = json!({"name": "search_issues", "arguments": []});
    ask(&state, &message("tools/call", bad)).await;

    ask(&state, &search("very private")).await;
    for query in ["tool error", "error", "broken", "down"] {
        ask(&state, &search(query)).await;
    }
    ask(
        &state,
        &message("tools/call", json!({"name": "create_issue"})),
    )
    .await;
    let calls = calls(&sink, 6).await;
    let mut first = calls[0].clone();
    for (member, wanted) in [("request_id", "req_"), ("timing", "{\"duration_ms\":")] {
        let value = first.as_object_mut().unwrap().remove(member).unwrap();
        let value = value.as_str().map_or(value.to_string(), str::to_string);
        assert!(value.starts_with(wanted), "{value}");
    }
    let version = state.current().unwrap().snapshot.version();
    assert_eq!(
        first,
        json!({
            "config_version": version,
            "tenant": {"organization_id": "org_default01", "project_id": "prj_default01", "api_key_id": "key_example0001"},
            "server": {"id": "mcp_github00001", "name": "github", "local": false},
            "operation": "call_tool",
            "item": "search_issues",
            "client_protocol": "2025-03-26",
            "server_protocol": NEW,
            "outcome": {"status": "success"},
            "request_bytes": 24,
            "response_bytes": 44,
        })
    );
    let outcomes: Vec<&Value> = calls[1..].iter().map(|c| &c["outcome"]).collect();
    assert_eq!(
        outcomes,
        [
            &json!({"status": "tool_error"}),
            &json!({"status": "error", "code": "server_error"}),
            &json!({"status": "error", "code": "server_invalid_response"}),
            &json!({"status": "error", "code": "server_unavailable"}),
            &json!({"status": "denied", "code": "policy", "policy_ids": ["pol_mcprules01"]}),
        ]
    );
    assert!(!json!(calls).to_string().contains("very private"));
}
