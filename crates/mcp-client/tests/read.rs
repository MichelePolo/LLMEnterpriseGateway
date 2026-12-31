//! The reading of a catalog against servers of the two generations, and against those that
//! follow neither.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use lgw_egress::AllowRule;
use lgw_mcp::Protocol;
use lgw_mcp_client::read::{ErrorCode, MAX_ELEMENTS};
use lgw_mcp_client::{Outcome, ReadRequest};
use serde_json::{Value, json};

/// One request the server received.
#[derive(Debug, Clone)]
struct Seen {
    method: Method,
    headers: HeaderMap,
    body: Value,
}

impl Seen {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
    fn rpc(&self) -> &str {
        self.body["method"].as_str().unwrap_or("")
    }
}

type Answer = Arc<dyn Fn(&Seen) -> Response + Send + Sync>;

struct Server {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    async fn start(answer: impl Fn(&Seen) -> Response + Send + Sync + 'static) -> Self {
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let state = (seen.clone(), Arc::new(answer) as Answer);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp?team=a", listener.local_addr().unwrap());
        let handler = |State((seen, answer)): State<(Arc<Mutex<Vec<Seen>>>, Answer)>,
                       method: Method,
                       headers: HeaderMap,
                       body: Bytes| async move {
            let one = Seen {
                method,
                headers,
                body: serde_json::from_slice(&body).unwrap_or_default(),
            };
            let response = answer(&one);
            seen.lock().unwrap().push(one);
            response
        };
        let app = Router::new().fallback(handler).with_state(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, seen }
    }

    fn request(&self) -> ReadRequest {
        ReadRequest {
            organization_id: "org_0000000001".into(),
            server_id: "mcp_0000000001".into(),
            url: self.url.clone(),
            credential: Some("not-a-secret".into()),
            credential_header: None,
            egress_allowlist: vec![AllowRule {
                cidr_or_host: "127.0.0.1/32".into(),
                ports: vec![],
            }],
        }
    }

    async fn read(&self) -> Outcome {
        self.request().run().await
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn json_answer(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    (status, axum::Json(body)).into_response()
}

fn result(seen: &Seen, result: Value) -> Response {
    json_answer(
        200,
        json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": result}),
    )
}

fn error(seen: &Seen, status: u16, code: i64, data: Value) -> Response {
    let error = json!({"code": code, "message": "words of the server", "data": data});
    json_answer(
        status,
        json!({"jsonrpc": "2.0", "id": seen.body["id"], "error": error}),
    )
}

fn events(messages: &[Value]) -> Response {
    let mut body = String::from("id: 1\ndata:\n\n");
    for m in messages {
        body.push_str(&format!("event: message\ndata: {m}\n\n"));
    }
    ([("content-type", "text/event-stream; charset=utf-8")], body).into_response()
}

fn tool(name: &str) -> Value {
    json!({"name": name, "inputSchema": {"type": "object"}, "_meta": {"x": 1}, "icons": []})
}

fn names(list: &[serde_json::Map<String, Value>]) -> Vec<&str> {
    list.iter().map(|e| e["name"].as_str().unwrap()).collect()
}

fn failure(outcome: &Outcome) -> (ErrorCode, String) {
    assert!(!outcome.ok && outcome.check().is_ok(), "{outcome:?}");
    let error = outcome.error.clone().unwrap();
    (error.code, error.message.unwrap())
}

#[tokio::test]
async fn a_server_of_the_new_protocol_gives_every_page() {
    let server = Server::start(|r| match (r.rpc(), r.body["params"]["cursor"].as_str()) {
        ("server/discover", _) => result(
            r,
            json!({"resultType": "complete", "supportedVersions": ["2026-07-28"],
                "capabilities": {"tools": {}, "resources": {}}, "instructions": "Usa search.",
                "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "Fake", "version": "x".repeat(300)}}}),
        ),
        ("tools/list", None) => result(r, json!({"tools": [tool("a")], "nextCursor": "p2"})),
        ("tools/list", Some("p2")) => {
            result(r, json!({"tools": [tool("b"), "junk"], "nextCursor": ""}))
        }
        ("resources/list", _) => {
            result(r, json!({"resources": [{"uri": "file:///a", "name": "a", "size": 3}]}))
        }
        _ => error(r, 404, -32601, Value::Null),
    })
    .await;
    let out = server.read().await;
    assert!(out.ok && out.check().is_ok(), "{out:?}");
    assert_eq!(out.protocol, Some(Protocol::V2026_07_28));
    assert_eq!((out.session, out.truncated), (Some(false), Some(false)));
    assert_eq!(out.instructions.as_deref(), Some("Usa search."));
    let info = out.server_info.unwrap();
    assert_eq!(info.name.as_deref(), Some("Fake"));
    assert_eq!(info.version.unwrap().len(), 200);
    assert_eq!(names(&out.tools), ["a", "b"]);
    assert_eq!(
        out.tools[0].keys().collect::<Vec<_>>(),
        ["name", "inputSchema"]
    );
    assert_eq!(names(&out.resources), ["a"]);
    assert!(out.resource_templates.is_empty() && out.prompts.is_empty());
    assert!(out.latency_ms.is_some());

    let seen = server.seen();
    let methods: Vec<&str> = seen.iter().map(Seen::rpc).collect();
    let lists = [
        "tools/list",
        "tools/list",
        "resources/list",
        "resources/templates/list",
    ];
    assert_eq!(methods[0], "server/discover");
    assert_eq!(methods[1..], lists, "prompts are not offered, so not asked");
    for r in &seen {
        assert_eq!(r.header("mcp-protocol-version"), "2026-07-28");
        assert_eq!(r.header("mcp-method"), r.rpc());
        assert_eq!(r.header("authorization"), "Bearer not-a-secret");
        assert_eq!(r.header("accept"), "application/json, text/event-stream");
        assert!(
            r.header("user-agent")
                .starts_with("llm-enterprise-gateway/")
        );
        let meta = &r.body["params"]["_meta"];
        assert_eq!(
            meta["io.modelcontextprotocol/protocolVersion"],
            "2026-07-28"
        );
        assert_eq!(
            meta["io.modelcontextprotocol/clientCapabilities"],
            json!({})
        );
    }
}

#[tokio::test]
async fn an_older_server_is_read_in_its_session_which_is_then_closed() {
    let server = Server::start(|r| {
        let session = r.header("mcp-session-id") == "s-1";
        match r.rpc() {
            "initialize" => {
                let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "Vecchio", "version": "1"}});
                ([("mcp-session-id", "s-1")], result(r, hello)).into_response()
            }
            "notifications/initialized" if session => StatusCode::ACCEPTED.into_response(),
            // Before the answer: a notification, a `ping` and something it may not ask.
            "tools/list" if session => events(&[
                json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}}),
                json!({"jsonrpc": "2.0", "id": "p", "method": "ping"}),
                json!({"jsonrpc": "2.0", "id": 1, "method": "sampling/createMessage", "params": {}}),
                json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": [tool("a")]}}),
            ]),
            "" if session => StatusCode::ACCEPTED.into_response(),
            _ => json_answer(400, json!({"error": "Missing session"})),
        }
    })
    .await;
    let mut request = server.request();
    request.credential_header = Some("X-Api-Key".into());
    let out = request.run().await;
    assert!(out.ok, "{out:?}");
    assert_eq!(out.protocol, Some(Protocol::V2025_06_18));
    assert_eq!(out.session, Some(true));
    assert_eq!(names(&out.tools), ["a"]);

    let seen = server.seen();
    let initialize = seen.iter().find(|r| r.rpc() == "initialize").unwrap();
    assert_eq!(initialize.body["params"]["protocolVersion"], "2025-11-25");
    let list = seen.iter().find(|r| r.rpc() == "tools/list").unwrap();
    assert_eq!(list.header("mcp-protocol-version"), "2025-06-18");
    assert!(list.body["params"].get("_meta").is_none());
    let answers: Vec<&Value> = seen
        .iter()
        .filter(|r| r.method == Method::POST && r.rpc().is_empty())
        .map(|r| &r.body)
        .collect();
    assert_eq!(answers[0]["id"], "p");
    assert_eq!(answers[0]["result"], json!({}));
    assert_eq!(answers[1]["error"]["code"], -32601);
    assert_eq!(answers.len(), 2);
    let last = seen.last().unwrap();
    assert_eq!(
        (&last.method, last.header("mcp-session-id")),
        (&Method::DELETE, "s-1")
    );
    for r in &seen {
        assert_eq!(r.header("x-api-key"), "not-a-secret");
        assert_eq!(r.header("authorization"), "");
    }
}

/// How an older server may answer `server/discover`, and one that names its versions.
#[tokio::test]
async fn the_older_protocol_is_found_whatever_the_server_says_of_the_new_one() {
    type Discover = fn(&Seen) -> Response;
    let answers: [Discover; 7] = [
        |r| error(r, 200, -32601, Value::Null),
        |r| error(r, 400, -32000, Value::Null),
        |r| error(r, 400, -32022, json!({"supported": ["2025-11-25"]})),
        |r| result(r, json!({"supportedVersions": ["2025-11-25"]})),
        |_| StatusCode::NOT_FOUND.into_response(),
        |_| StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        |_| "<html>".into_response(),
    ];
    for (i, discover) in answers.into_iter().enumerate() {
        let server = Server::start(move |r| match r.rpc() {
            "server/discover" => discover(r),
            "initialize" => result(
                r,
                json!({"protocolVersion": "2025-11-25", "capabilities": {}}),
            ),
            _ => StatusCode::ACCEPTED.into_response(),
        })
        .await;
        let out = server.read().await;
        assert!(out.ok, "{i}: {out:?}");
        assert_eq!(out.protocol, Some(Protocol::V2025_11_25), "{i}");
        assert_eq!((out.session, out.server_info), (Some(false), None), "{i}");
    }
}

#[tokio::test]
async fn failures_have_a_code_and_never_the_words_of_the_server() {
    type Case = (fn(&Seen) -> Response, ErrorCode, &'static str, usize);
    let cases: [Case; 7] = [
        // A refused credential is not a sign of an older server.
        (
            |_| StatusCode::UNAUTHORIZED.into_response(),
            ErrorCode::Unauthorized,
            "refused the credential",
            1,
        ),
        (
            |_| StatusCode::NOT_FOUND.into_response(),
            ErrorCode::NotFound,
            "no MCP server",
            2,
        ),
        (
            |_| (StatusCode::FOUND, [("location", "http://169.254.169.254/")]).into_response(),
            ErrorCode::UnexpectedResponse,
            "redirect",
            2,
        ),
        (
            |r| error(r, 400, -32022, json!({"supported": ["2027-01-01"]})),
            ErrorCode::UnexpectedResponse,
            "no protocol version in common",
            1,
        ),
        (
            |r| error(r, 400, -32020, Value::Null),
            ErrorCode::UnexpectedResponse,
            "error -32020 to server/discover",
            1,
        ),
        (
            |r| result(r, json!({"protocolVersion": "2024-11-05"})),
            ErrorCode::UnexpectedResponse,
            "does not speak",
            2,
        ),
        (
            |r| match r.rpc() {
                "server/discover" => result(
                    r,
                    json!({"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}}),
                ),
                _ => events(&[json!({"jsonrpc": "2.0", "method": "notifications/progress"})]),
            },
            ErrorCode::UnexpectedResponse,
            "no answer",
            2,
        ),
    ];
    for (answer, code, words, calls) in cases {
        let server = Server::start(answer).await;
        let (found, message) = failure(&server.read().await);
        assert_eq!(found, code, "{message}");
        assert!(message.contains(words), "{message}");
        assert!(!message.contains("words of the server"), "{message}");
        assert_eq!(server.seen().len(), calls, "{message}");
    }

    let server = Server::start(|_| StatusCode::UNAUTHORIZED.into_response()).await;
    let mut request = server.request();
    request.credential = None;
    let (_, message) = failure(&request.run().await);
    assert_eq!(message, "The server asks for a credential.");
    request.egress_allowlist.clear();
    assert_eq!(failure(&request.run().await).0, ErrorCode::EgressDenied);
    request.url = "http://nessuno.invalid/mcp".into();
    assert_eq!(failure(&request.run().await).0, ErrorCode::DnsError);
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    request = server.request();
    request.url = format!("http://{}/mcp", free.local_addr().unwrap());
    drop(free);
    assert_eq!(failure(&request.run().await).0, ErrorCode::Unreachable);
}

#[tokio::test]
async fn a_reading_stops_at_its_limits_and_says_so() {
    let discover =
        json!({"supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}, "prompts": {}}});
    // A server that never ends its list.
    let hello = discover.clone();
    let endless = Server::start(move |r| match r.rpc() {
        "server/discover" => result(r, hello.clone()),
        _ => {
            let page: Vec<Value> = (0..300).map(|i| tool(&format!("t{i}"))).collect();
            result(r, json!({"tools": page, "nextCursor": "again"}))
        }
    })
    .await;
    let out = endless.read().await;
    assert!(out.ok && out.check().is_ok(), "{:?}", out.error);
    assert_eq!((out.truncated, out.tools.len()), (Some(true), MAX_ELEMENTS));

    // Definitions over 4 MiB in all.
    let hello = discover.clone();
    let heavy = Server::start(move |r| match r.rpc() {
        "server/discover" => result(r, hello.clone()),
        _ => {
            let mut one = tool("grande");
            one["description"] = "x".repeat(1 << 20).into();
            result(r, json!({"tools": vec![one; 5]}))
        }
    })
    .await;
    let out = heavy.read().await;
    assert_eq!((out.truncated, out.tools.len()), (Some(true), 3));
    assert!(serde_json::to_vec(&out).unwrap().len() < 5 << 20);

    // One answer too large to read.
    let huge = Server::start(move |r| match r.rpc() {
        "server/discover" => result(r, discover.clone()),
        _ => result(r, json!({"tools": [], "x": "x".repeat(9 << 20)})),
    })
    .await;
    let (code, message) = failure(&huge.read().await);
    assert_eq!(code, ErrorCode::UnexpectedResponse);
    assert!(message.contains("8 MiB"), "{message}");
}

#[test]
fn an_outcome_outside_the_contract_is_found() {
    let example = include_str!("../../../spec/fixtures/distribution/0.1/mcp-read-outcome.json");
    let good: Outcome = serde_json::from_str(example).unwrap();
    assert_eq!(good.check(), Ok(()));
    assert_eq!(
        serde_json::to_value(&good).unwrap(),
        serde_json::from_str::<Value>(example).unwrap()
    );
    let broken = |change: fn(&mut Outcome)| {
        let mut o = good.clone();
        change(&mut o);
        o.check().unwrap_err()
    };
    assert_eq!(broken(|o| o.protocol = None), "/protocol");
    assert_eq!(broken(|o| o.ok = false), "/protocol");
    assert_eq!(
        broken(|o| o.error = Outcome::failed(ErrorCode::Timeout, "x").error),
        "/error"
    );
    assert_eq!(
        broken(|o| o.instructions = Some("x".repeat(65_537))),
        "/instructions"
    );
    assert_eq!(
        broken(|o| o.server_info.as_mut().unwrap().name = Some("x".repeat(201))),
        "/server_info/name"
    );
    assert_eq!(
        broken(|o| o.tools = vec![Default::default(); MAX_ELEMENTS + 1]),
        ""
    );
}
