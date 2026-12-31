//! The calls of a node to servers of the two generations: what leaves, which sessions stay,
//! and what is never sent twice.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use common::*;
use lgw_mcp::{Answer, Call, Delivery, Protocol, Stop, answer};
use lgw_mcp_client::call::{MAX_SESSIONS, SESSION_IDLE};
use lgw_mcp_client::transport::Upstream;
use lgw_mcp_client::{Called, Caller};
use serde_json::{Value, json};

const LEGACY: &str = "2025-06-18";

/// The entry of the snapshot for a fake server.
fn registered(protocol: Option<&str>) -> lgw_mcp::Server {
    let mut server = json!({
        "id": "mcp_1", "organization_id": "org_1", "name": "fake", "url": "http://unused",
        "on_premises": true, "timeout_ms": 5000, "all_projects": true,
        "tools": [{"name": "echo", "inputSchema": {"type": "object"}}],
    });
    if let Some(protocol) = protocol {
        server["protocol"] = protocol.into();
    }
    serde_json::from_value(server).unwrap()
}

/// A call to `echo` as an older client makes it.
fn call(server: &lgw_mcp::Server, meta: Value) -> Call {
    let body = json!({"jsonrpc": "2.0", "id": "c", "method": "tools/call",
        "params": {"name": "echo", "arguments": {"a": 1}, "_meta": meta}});
    let body = body.to_string();
    match answer(server, &mut |_, _| true, &|_| None, "0", body.as_bytes()) {
        Answer::Call(call) => *call,
        other => panic!("{other:?}"),
    }
}

fn upstream(server: &Server, credential: &str) -> Upstream {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .unwrap();
    Upstream::new(client, &server.url, None, Some(credential)).unwrap()
}

struct Node {
    caller: Caller,
    registered: lgw_mcp::Server,
    upstream: Upstream,
}

impl Node {
    fn new(server: &Server, protocol: Option<&str>) -> Self {
        Self {
            caller: Caller::default(),
            registered: registered(protocol),
            upstream: upstream(server, "not-a-secret"),
        }
    }

    async fn call(&self, key: &str) -> Called {
        let call = call(&self.registered, json!({}));
        self.caller
            .call(&self.registered, key, &self.upstream, &call, &mut |_| ())
            .await
    }

    async fn stop(&self) -> Stop {
        self.call("key_1").await.outcome.unwrap_err()
    }
}

fn text_of(called: &Called) -> &str {
    match &called.outcome {
        Ok(Delivery::Complete { result, .. }) => result["content"][0]["text"].as_str().unwrap(),
        other => panic!("{other:?}"),
    }
}

fn echo(seen: &Seen) -> Response {
    result(seen, json!({"content": [{"type": "text", "text": "done"}]}))
}

/// An older server with sessions: `s1`, `s2`... in the order they open.
fn legacy(seen: &Seen, opened: &AtomicUsize, tool: impl Fn(&Seen) -> Response) -> Response {
    match seen.rpc() {
        "initialize" => {
            let hello = json!({"protocolVersion": LEGACY, "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake", "version": "1"}});
            let id = opened.fetch_add(1, Ordering::SeqCst) + 1;
            let mut response = result(seen, hello);
            let id = format!("s{id}").parse().unwrap();
            response.headers_mut().insert("mcp-session-id", id);
            response
        }
        _ if seen.header("mcp-session-id").is_empty() => {
            // As the servers of the TypeScript SDK do.
            let error = json!({"code": -32000, "message": "Server not initialized"});
            json_answer(400, json!({"jsonrpc": "2.0", "id": null, "error": error}))
        }
        "tools/call" => tool(seen),
        _ => json_answer(202, Value::Null),
    }
}

async fn legacy_server(tool: impl Fn(&Seen) -> Response + Send + Sync + 'static) -> Server {
    let opened = AtomicUsize::new(0);
    Server::start(move |seen| legacy(seen, &opened, &tool)).await
}

/// Method (or the HTTP one, for `DELETE`) and session of each request received.
fn story(server: &Server) -> Vec<(String, String)> {
    let one = |s: Seen| {
        let name = match s.method {
            Method::POST => s.rpc().to_string(),
            ref method => method.to_string(),
        };
        (name, s.header("mcp-session-id").to_string())
    };
    server.seen().into_iter().map(one).collect()
}

fn calls(server: &Server) -> usize {
    let story = story(server);
    story.iter().filter(|(m, _)| m == "tools/call").count()
}

fn sessions(server: &Server, method: &str) -> Vec<String> {
    let story = story(server).into_iter();
    story.filter(|(m, _)| m == method).map(|(_, s)| s).collect()
}

/// Waits for what the node does on its own, after the answer.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened: {what}");
}

/// An answer that never ends.
fn silence() -> Response {
    let body = Body::from_stream(futures::stream::pending::<Result<Vec<u8>, std::io::Error>>());
    ([("content-type", "text/event-stream")], body).into_response()
}

#[tokio::test]
async fn a_server_of_the_new_protocol_gets_one_request() {
    let server = Server::start(echo).await;
    let node = Node::new(&server, Some("2026-07-28"));
    let called = node.call("key_1").await;
    assert_eq!(text_of(&called), "done");
    assert_eq!(called.protocol, Some(Protocol::V2026_07_28));
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].header("authorization"), "Bearer not-a-secret");
    assert_eq!(seen[0].header("mcp-name"), "echo");
    assert_eq!(seen[0].header("mcp-session-id"), "");
    let agent = seen[0].header("user-agent");
    assert!(agent.starts_with("llm-enterprise-gateway/"), "{agent}");
    assert_eq!(seen[0].body["params"]["arguments"], json!({"a": 1}));
}

#[tokio::test]
async fn an_older_server_has_one_session_for_each_key() {
    let server = legacy_server(echo).await;
    let node = Node::new(&server, Some(LEGACY));
    for key in ["key_1", "key_1", "key_2"] {
        let called = node.call(key).await;
        assert_eq!(text_of(&called), "done");
        assert_eq!(called.protocol, Protocol::parse(LEGACY));
    }
    let wanted = [
        ("initialize", ""),
        ("notifications/initialized", "s1"),
        ("tools/call", "s1"),
        ("tools/call", "s1"),
        ("initialize", ""),
        ("notifications/initialized", "s2"),
        ("tools/call", "s2"),
    ];
    let wanted = wanted.map(|(m, s)| (m.to_string(), s.to_string()));
    assert_eq!(story(&server), wanted);
    let seen = server.seen();
    assert_eq!(seen[2].header("mcp-protocol-version"), LEGACY);
    assert_ne!(seen[2].body["id"], seen[3].body["id"]);
    // Before it stops, the node closes them.
    node.caller.close().await;
    let mut closed = sessions(&server, "DELETE");
    closed.sort();
    assert_eq!(closed, ["s1", "s2"]);
}

#[tokio::test]
async fn an_expired_session_is_opened_again_once() {
    let expired = |seen: &Seen| {
        let error = json!({"code": -32001, "message": "Session not found"});
        let body = json!({"jsonrpc": "2.0", "id": null, "error": error});
        match seen.header("mcp-session-id") {
            "s2" => echo(seen),
            _ => json_answer(404, body),
        }
    };
    let server = legacy_server(expired).await;
    let node = Node::new(&server, Some(LEGACY));
    assert_eq!(text_of(&node.call("key_1").await), "done");
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s2"]);

    // A server that never knows its sessions gets two calls, not more.
    let server = legacy_server(|_| json_answer(404, Value::Null)).await;
    let node = Node::new(&server, Some(LEGACY));
    assert_eq!(node.stop().await, Stop::ServerInvalidResponse);
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s2"]);
}

#[tokio::test]
async fn a_server_that_refuses_the_protocol_is_asked_which_one_it_speaks() {
    // The catalog says new, or nothing: the server is an older one.
    for catalog in [Some("2026-07-28"), None] {
        let server = legacy_server(echo).await;
        let node = Node::new(&server, catalog);
        for _ in 0..2 {
            let called = node.call("key_1").await;
            assert_eq!(text_of(&called), "done");
            assert_eq!(called.protocol, Protocol::parse(LEGACY));
        }
        let story: Vec<_> = story(&server).into_iter().map(|(m, _)| m).collect();
        let mut wanted = vec![
            "server/discover",
            "initialize",
            "notifications/initialized",
            "tools/call",
            // The second call knows.
            "tools/call",
        ];
        if catalog.is_some() {
            wanted.insert(0, "tools/call");
        }
        assert_eq!(story, wanted);
    }

    // The catalog says older: the server is a new one, which does not know `initialize`.
    let server = Server::start(|seen| match seen.rpc() {
        "server/discover" => result(seen, json!({"supportedVersions": ["2026-07-28"]})),
        "initialize" => error(seen, 404, -32601, Value::Null),
        _ => echo(seen),
    })
    .await;
    let node = Node::new(&server, Some(LEGACY));
    for _ in 0..2 {
        let called = node.call("key_1").await;
        assert_eq!(text_of(&called), "done");
        assert_eq!(called.protocol, Some(Protocol::V2026_07_28));
    }
    let story: Vec<_> = story(&server).into_iter().map(|(m, _)| m).collect();
    let wanted = ["initialize", "server/discover", "tools/call", "tools/call"];
    assert_eq!(story, wanted);
}

#[tokio::test]
async fn a_call_that_may_have_been_executed_is_never_repeated() {
    type Case = (fn(&Seen) -> Response, Stop);
    let cases: [Case; 9] = [
        (
            |_| json_answer(500, json!({"x": 1})),
            Stop::ServerUnavailable,
        ),
        (|_| json_answer(503, Value::Null), Stop::ServerUnavailable),
        (|_| json_answer(401, Value::Null), Stop::ServerUnauthorized),
        (|_| json_answer(403, Value::Null), Stop::ServerUnauthorized),
        (
            |_| (axum::http::StatusCode::FOUND, [("location", "/x")]).into_response(),
            Stop::ServerInvalidResponse,
        ),
        (|_| "words".into_response(), Stop::ServerInvalidResponse),
        (|_| events(&[]), Stop::ServerInvalidResponse),
        (
            |seen| error(seen, 400, -32020, Value::Null),
            Stop::ServerInvalidResponse,
        ),
        (
            |seen| result(seen, json!({"content": ["x".repeat(5 << 20)]})),
            Stop::ResponseTooLarge,
        ),
    ];
    for (i, (tool, stop)) in cases.into_iter().enumerate() {
        for protocol in ["2026-07-28", LEGACY] {
            let server = match protocol {
                LEGACY => legacy_server(tool).await,
                _ => Server::start(tool).await,
            };
            let node = Node::new(&server, Some(protocol));
            assert_eq!(node.stop().await, stop, "case {i}, {protocol}");
            assert_eq!(calls(&server), 1, "case {i}, {protocol}");
        }
    }

    // Nobody listens there.
    let server = Server::start(echo).await;
    let mut node = Node::new(&server, Some("2026-07-28"));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let free = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    node.upstream = Upstream::new(reqwest::Client::new(), &free, None, None).unwrap();
    assert_eq!(node.stop().await, Stop::ServerUnavailable);
}

#[tokio::test]
async fn the_error_of_the_server_comes_back_with_its_code() {
    for protocol in ["2026-07-28", LEGACY] {
        let tool = |seen: &Seen| error(seen, 200, -32602, json!({"x": 1}));
        let server = match protocol {
            LEGACY => legacy_server(tool).await,
            _ => Server::start(tool).await,
        };
        let called = Node::new(&server, Some(protocol)).call("key_1").await;
        let message = "words of the server".to_string();
        let wanted = Delivery::Error {
            code: -32602,
            message,
        };
        assert_eq!(called.outcome, Ok(wanted));
    }
}

#[tokio::test]
async fn an_older_server_knows_when_nobody_waits_any_more() {
    let server = legacy_server(|_| silence()).await;
    let mut node = Node::new(&server, Some(LEGACY));
    let cancelled = |n: usize| {
        let seen = server.seen().into_iter();
        let seen: Vec<_> = seen
            .filter(|s| s.rpc() == "notifications/cancelled")
            .map(|s| s.body["params"]["requestId"].clone())
            .collect();
        seen.len() == n && {
            let ids: Vec<_> = server.seen().into_iter().collect();
            let ids = ids.iter().filter(|s| s.rpc() == "tools/call");
            ids.map(|s| s.body["id"].clone()).collect::<Vec<_>>() == seen
        }
    };
    // The time of the server is over.
    node.registered.timeout_ms = 200;
    assert_eq!(node.stop().await, Stop::Timeout);
    eventually("the cancellation after the time", || cancelled(1)).await;
    // The client left.
    node.registered.timeout_ms = 5000;
    let left = tokio::time::timeout(Duration::from_millis(200), node.call("key_1")).await;
    assert!(left.is_err());
    eventually("the cancellation after the client", || cancelled(2)).await;
    // The session is still the same.
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s1"]);
}

#[tokio::test]
async fn only_the_progress_of_the_call_reaches_the_client() {
    let tool = |seen: &Seen| {
        let token = &seen.body["params"]["_meta"]["progressToken"];
        let progress = |token: &Value, n: u32| {
            json!({"jsonrpc": "2.0", "method": "notifications/progress",
                "params": {"progressToken": token, "progress": n}})
        };
        events(&[
            progress(token, 1),
            progress(&json!("of another"), 7),
            json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"data": "x"}}),
            json!({"jsonrpc": "2.0", "id": 9, "method": "sampling/createMessage", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 10, "method": "ping"}),
            progress(token, 2),
            json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": {"content": []}}),
            progress(token, 3),
        ])
    };
    let server = legacy_server(tool).await;
    let node = Node::new(&server, Some(LEGACY));
    let call = call(&node.registered, json!({"progressToken": "mine"}));
    let mut got = Vec::new();
    let called = node
        .caller
        .call(&node.registered, "k", &node.upstream, &call, &mut |n| {
            got.push(n["params"].clone())
        })
        .await;
    assert!(called.outcome.is_ok());
    let wanted = [1, 2].map(|n| json!({"progressToken": "mine", "progress": n}));
    assert_eq!(got, wanted);
    let answered: Vec<_> = server
        .seen()
        .into_iter()
        .filter(|s| s.rpc() == "")
        .collect();
    assert_eq!(answered.len(), 2);
    assert_eq!(answered[0].body["error"]["code"], -32601);
    assert_eq!(answered[1].body["result"], json!({}));
}

#[tokio::test]
async fn a_changed_server_loses_its_sessions() {
    let server = legacy_server(echo).await;
    let mut node = Node::new(&server, Some(LEGACY));
    node.call("key_1").await;
    let same = node.upstream.clone();
    node.caller
        .follow(|id| (id == "mcp_1").then(|| same.clone()));
    node.call("key_1").await;
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s1"]);

    // A new credential.
    let other = upstream(&server, "another");
    node.caller.follow(|_| Some(other.clone()));
    eventually("the end of s1", || sessions(&server, "DELETE") == ["s1"]).await;
    let last = server.seen().pop().unwrap();
    assert_eq!(last.header("authorization"), "Bearer not-a-secret");
    // Even before the node notices the new snapshot, the old session is not used.
    node.call("key_1").await;
    node.upstream = other;
    node.call("key_1").await;
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s1", "s2", "s3"]);
    eventually("the end of s2", || sessions(&server, "DELETE").len() == 2).await;
    // The server is not there any more.
    node.caller.follow(|_| None);
    eventually("the end of s3", || sessions(&server, "DELETE").len() == 3).await;
}

#[tokio::test]
async fn sessions_end_when_nobody_uses_them() {
    let server = legacy_server(echo).await;
    let node = Node::new(&server, Some(LEGACY));
    node.call("key_1").await;
    tokio::time::pause();
    tokio::time::advance(SESSION_IDLE - Duration::from_secs(5)).await;
    tokio::time::resume();
    node.call("key_2").await;
    node.caller.close_idle();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10)).await;
    tokio::time::resume();
    node.caller.close_idle();
    eventually("the end of s1", || sessions(&server, "DELETE") == ["s1"]).await;
    node.call("key_2").await;
    assert_eq!(sessions(&server, "tools/call"), ["s1", "s2", "s2"]);
}

#[tokio::test]
async fn the_least_used_session_leaves_its_place() {
    let server = legacy_server(echo).await;
    let node = Node::new(&server, Some(LEGACY));
    for i in 0..MAX_SESSIONS {
        node.call(&format!("key_{i}")).await;
    }
    // The first is used again: the second is now the least used.
    node.call("key_0").await;
    assert!(sessions(&server, "DELETE").is_empty());
    node.call("one more").await;
    eventually("the end of s2", || sessions(&server, "DELETE") == ["s2"]).await;
}
