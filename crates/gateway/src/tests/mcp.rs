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
    let url = format!("{url}/mcp");
    let (state, _) = node_with("http://127.0.0.1:9", |doc| {
        doc["mcp_servers"][0]["url"] = json!(url);
        doc["policies"] = json!([]);
        edit(doc);
    })
    .await;
    state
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
    assert!(text.contains("unknown or not allowed"), "{text}");
    for hidden in ["very private", "secret name", "found\"", credential, KEY] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
}

#[tokio::test]
async fn a_call_the_gateway_stops_is_readable_by_the_model() {
    let stopped = |answer: &Value| {
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("[gateway] "), "{text}");
        text.to_string()
    };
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
    let state = node_at(&url, |_| {}).await;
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
