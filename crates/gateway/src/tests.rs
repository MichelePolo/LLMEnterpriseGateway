//! End-to-end tests of the node against fake providers: an OpenAI-compatible server
//! standing in for Ollama and a fake Bifrost passthrough route.

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use lgw_config::Snapshot;
use lgw_spi::{CloudEvent, EventSink, SinkError};
use tower::ServiceExt;

use super::*;

mod guardrails;
mod mcp;

const KEY: &str = "lgw_test_key_value";

/// Key of the fixture's first node, which opens the fixture's `secrets` (ADR-0032).
fn node_key() -> lgw_config::secrets::NodeKey {
    lgw_config::secrets::NodeKey::from_token("lgw_node_fixture-not-a-secret-0001")
}

/// The fixture's self-hosted provider has a credential and a static header: every request
/// to the fake Ollama must carry both.
async fn ollama_credentials(req: Request<Body>, next: axum::middleware::Next) -> Response {
    let h = req.headers();
    assert_eq!(h["authorization"], "Bearer fixture-vllm-token-not-a-secret");
    assert_eq!(h["x-tenant"], "fixture");
    next.run(req).await
}

/// Bifrost with direct keys on (ADR-0032): the fixture's Anthropic credential arrives as a
/// direct key and the response says so; without one Bifrost names a stored key.
async fn bifrost_direct_keys(req: Request<Body>, next: axum::middleware::Next) -> Response {
    let direct = req.headers().get("x-bf-direct-key").is_some();
    if direct {
        assert_eq!(req.headers()["x-api-key"], "sk-ant-fixture-not-a-secret");
    }
    let mut resp = next.run(req).await;
    let used = if direct {
        "header-provided"
    } else {
        "stored-openai"
    };
    resp.headers_mut().insert(
        "x-bifrost-routing-info-key",
        axum::http::HeaderValue::from_static(used),
    );
    resp
}

#[derive(Default)]
struct MemorySink(Mutex<Vec<CloudEvent>>);

#[async_trait]
impl EventSink for MemorySink {
    fn name(&self) -> &str {
        "memory"
    }
    async fn deliver(&self, batch: &[CloudEvent]) -> Result<(), SinkError> {
        self.0.lock().unwrap().extend_from_slice(batch);
        Ok(())
    }
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Fake providers take any size: the node's own limit is what the tests look at.
    let app = app.layer(DefaultBodyLimit::disable());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// Embeddings of the fake Ollama. The request of contract case 12 gets the response of the
/// case; any other gets vectors of `0.25 * (index + 1)`. `all-minilm` stands for another
/// vector space: its 9.0 must never reach a client of a `nomic-embed-text` route. Asked
/// for 3 dimensions, it returns 4, as a model that ignores `dimensions` would.
async fn fake_embeddings(Json(body): Json<Value>) -> Response {
    assert_eq!(body["encoding_format"], "base64");
    let case: Value = serde_json::from_str(include_str!(
        "../../../spec/fixtures/canonical/0.2/12-embeddings/embeddings.provider-request.json"
    ))
    .unwrap();
    if body == case {
        return (
            [(header::CONTENT_TYPE, "application/json")],
            include_str!(
                "../../../spec/fixtures/canonical/0.2/12-embeddings/embeddings.provider-response.json"
            ),
        )
            .into_response();
    }
    let n = body["input"].as_array().unwrap().len();
    let model = body["model"].as_str().unwrap();
    let asked = body["dimensions"].as_u64().unwrap_or(4) as usize;
    let (value, len) = match (model, asked) {
        ("all-minilm", _) => (9.0, asked),
        (_, 3) => (0.25, 4),
        _ => (0.25, asked),
    };
    let data: Vec<Value> = (0..n)
        .map(|i| {
            let v = vec![value * (i as f32 + 1.0); len];
            json!({"object": "embedding", "index": i, "embedding": lgw_dialect_embeddings::encode_vector(&v)})
        })
        .collect();
    Json(json!({"object": "list", "data": data, "model": model,
        "usage": {"prompt_tokens": 3 * n, "total_tokens": 3 * n}}))
    .into_response()
}

/// The logprobs of the fake Ollama's one token.
fn fake_logprobs() -> Value {
    json!({"content": [{"token": "Ciao", "logprob": -0.01, "bytes": [67, 105, 97, 111],
        "top_logprobs": [{"token": "Ciao", "logprob": -0.01, "bytes": [67, 105, 97, 111]}]}]})
}

async fn fake_ollama() -> String {
    serve(Router::new().route("/v1/embeddings", post(fake_embeddings)).route(
        "/v1/chat/completions",
        post(|Json(body): Json<Value>| async move {
            assert_eq!(body["model"], "nimble:latest");
            // With tools the model calls one, and says `stop` as Ollama does.
            let tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
            if tools && body["stream"] == true {
                let sse = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Leggo.\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"Read\",\"arguments\":\"{\\\"file_path\\\": \"}}]}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.rs\\\"}\"}}]},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40,\"completion_tokens\":9,\"total_tokens\":49}}\n\ndata: [DONE]\n\n";
                return ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response();
            }
            if tools {
                return Json(json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": null,
                    "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "Read", "arguments": "{\"file_path\": \"a.rs\"}"}}]},
                    "finish_reason": "stop"}], "usage": {"prompt_tokens": 40, "completion_tokens": 9, "total_tokens": 49}})).into_response();
            }
            // Structured output from a Messages client (canonical-mappings.md#output-strutturato).
            if let Some(f) = body.get("response_format") {
                assert_eq!(f["type"], "json_schema", "{body}");
                assert_eq!(f["json_schema"]["name"], "output", "{body}");
                assert_eq!(f["json_schema"]["strict"], true, "{body}");
                assert_eq!(f["json_schema"]["schema"]["required"][0], "city", "{body}");
                return Json(json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": "{\"city\":\"Roma\",\"temp_c\":21}"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 7, "completion_tokens": 8, "total_tokens": 15}})).into_response();
            }
            // Forwarded fields (ADR-0058): the logprobs come back where they were asked.
            if body["logprobs"] == true {
                assert_eq!(body["top_logprobs"], 2, "{body}");
                let usage = json!({"prompt_tokens": 7, "completion_tokens": 1, "total_tokens": 8});
                if body["stream"] == true {
                    let sse = format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": "Ciao"},
                            "logprobs": fake_logprobs(), "finish_reason": "stop"}]}),
                        json!({"choices": [], "usage": usage}),
                    );
                    return ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response();
                }
                return Json(json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": "Ciao"},
                    "logprobs": fake_logprobs(), "finish_reason": "stop"}], "usage": usage})).into_response();
            }
            if body["stream"] == true {
                let sse = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning\":\"hm\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Ciao\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\ndata: [DONE]\n\n";
                ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
            } else {
                Json(json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": "Ciao"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}})).into_response()
            }
        }),
    ).layer(axum::middleware::from_fn(ollama_credentials)))
    .await
}

/// Anthropic stream as the passthrough route returns it (with a ping and an unknown event
/// type, which a faithful relay must pass on untouched).
const ANTHROPIC_SSE: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":20,\"cache_read_input_tokens\":100,\"output_tokens\":1}}}\n\n\
event: ping\ndata: {\"type\": \"ping\"}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Ciao\"}}\n\n\
event: future_event\ndata: {\"type\":\"future_event\",\"x\":1}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

/// What the fake passthrough route saw for the last streaming request.
static SEEN: Mutex<Option<(HeaderMap, String)>> = Mutex::new(None);

/// Chunks of [`huge_event`] the fake provider produced, as the node read them.
static HUGE_PRODUCED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// An Anthropic stream whose second event never ends: 400 chunks of 64 KiB of text in one
/// `data` line (25 MiB), produced only as fast as they are read.
fn huge_event() -> Response {
    let start = futures::stream::once(async {
        Ok::<_, std::convert::Infallible>(bytes::Bytes::from(
            ANTHROPIC_SSE
                .split("event: ping")
                .next()
                .unwrap()
                .to_string()
                + "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"",
        ))
    });
    let text = futures::StreamExt::map(futures::stream::iter(0..400), |_| {
        HUGE_PRODUCED.fetch_add(1, Ordering::SeqCst);
        Ok(bytes::Bytes::from(vec![b'x'; 64 * 1024]))
    });
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(futures::StreamExt::chain(start, text)),
    )
        .into_response()
}

async fn fake_bifrost() -> String {
    serve(
        Router::new()
            .route(
                "/anthropic_passthrough/v1/messages",
                post(|headers: HeaderMap, raw: String| async move {
                    let body: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(body["model"], "claude-haiku-4-5");
                    let content = body["messages"][0]["content"].as_str();
                    if body["stream"] == true && content == Some("huge event") {
                        return huge_event().into_response();
                    }
                    if body["stream"] == true {
                        // Only one other test streams through this route: no race on SEEN.
                        *SEEN.lock().unwrap() = Some((headers, raw));
                    }
                    match content {
                        Some("overloaded") => (StatusCode::from_u16(529).unwrap(), [("retry-after", "3")], Json(json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}))).into_response(),
                        Some("bad credentials") => (StatusCode::UNAUTHORIZED, Json(json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}))).into_response(),
                        _ if body["stream"] == true => ([(header::CONTENT_TYPE, "text/event-stream"), (header::HeaderName::from_static("anthropic-organization-id"), "org-secret")], ANTHROPIC_SSE).into_response(),
                        _ => Json(json!({"id": "msg_1", "type": "message", "role": "assistant", "content": [{"type": "text", "text": "Da Claude"}], "stop_reason": "end_turn", "usage": {"input_tokens": 11, "output_tokens": 4}})).into_response(),
                    }
                }),
            )
            .route("/anthropic_passthrough/v1/messages/count_tokens", post(|| async { Json(json!({"input_tokens": 42})) }))
            .route(
                "/openai_passthrough/v1/responses",
                post(|raw: String| async move {
                    let body: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(body["model"], "gpt-5.4-nano");
                    // The client's items reach OpenAI unchanged.
                    assert_eq!(body["input"][1]["encrypted_content"], "gAAAAABo...");
                    assert_eq!(body["tools"][0]["type"], "custom");
                    assert_eq!(body["store"], false);
                    if body["stream"] == true {
                        ([(header::CONTENT_TYPE, "text/event-stream")], RESPONSES_SSE).into_response()
                    } else {
                        Json(json!({"id": "resp_1", "object": "response", "status": "completed", "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Da GPT"}]}], "usage": {"input_tokens": 30, "input_tokens_details": {"cached_tokens": 10}, "output_tokens": 6, "output_tokens_details": {"reasoning_tokens": 2}}})).into_response()
                    }
                }),
            )
            .layer(axum::middleware::from_fn(bifrost_direct_keys)),
    )
    .await
}

async fn node(ollama_url: &str) -> (Arc<AppState>, Arc<MemorySink>) {
    node_with(ollama_url, |_| {}).await
}

/// A node whose snapshot `edit` changes first.
async fn node_with(
    ollama_url: &str,
    edit: impl FnOnce(&mut Value),
) -> (Arc<AppState>, Arc<MemorySink>) {
    let snapshot = snapshot_with(ollama_url, edit).await;
    let sink = Arc::new(MemorySink::default());
    let metering = Metering::start("/gateway/test".into(), vec![sink.clone()]);
    (
        Arc::new(AppState::new(
            Some(Runtime::new(snapshot, Some(&node_key())).unwrap()),
            metering,
        )),
        sink,
    )
}

/// The example snapshot pointed at the fake providers, changed by `edit`.
async fn snapshot_with(ollama_url: &str, edit: impl FnOnce(&mut Value)) -> Snapshot {
    let raw = include_str!("../../../spec/fixtures/snapshot/0.13/example.json")
        .replace(
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            &lgw_config::hash_api_key(KEY),
        )
        .replace("http://127.0.0.1:11434", ollama_url)
        .replace("http://127.0.0.1:8090", &fake_bifrost().await);
    // An OpenAI deployment for the Responses dialect, which the example snapshot lacks.
    let mut doc: Value = serde_json::from_str(&raw).unwrap();
    // The fake providers listen on loopback, on ports chosen at random: the egress rules
    // allow loopback on every port, and every call to them goes through the rules.
    doc["installation"]["egress_allowlist"] =
        json!([{"cidr_or_host": "127.0.0.1/32", "organization_ids": ["org_default01"]}]);
    let mut provider = doc["providers"][0].clone();
    provider["id"] = json!("prv_openai0001");
    provider["family"] = json!("openai");
    // Without a credential: Bifrost uses its own key.
    provider.as_object_mut().unwrap().remove("has_credential");
    doc["providers"].as_array_mut().unwrap().push(provider);
    let mut deployment = doc["deployments"][0].clone();
    deployment["id"] = json!("dep_gpt54nano");
    deployment["provider_id"] = json!("prv_openai0001");
    deployment["upstream_model"] = json!("gpt-5.4-nano");
    doc["deployments"].as_array_mut().unwrap().push(deployment);
    let mut model = doc["models"][0].clone();
    model["name"] = json!("codex-fast");
    model["route"]["targets"][0]["deployment_id"] = json!("dep_gpt54nano");
    doc["models"].as_array_mut().unwrap().push(model);
    // The tests of the content rules bring their own.
    doc.as_object_mut().unwrap().remove("guardrails");
    edit(&mut doc);
    Snapshot::from_json(doc.to_string().as_bytes()).unwrap()
}

async fn call(
    state: &Arc<AppState>,
    body: Value,
    key: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    call_at(state, "/v1/chat/completions", body.to_string(), key, &[]).await
}

async fn call_at(
    state: &Arc<AppState>,
    uri: &str,
    body: String,
    key: Option<&str>,
    extra: &[(&str, &str)],
) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::post(uri).header("content-type", "application/json");
    for (k, v) in extra {
        req = req.header(*k, *v);
    }
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let resp = app(state.clone())
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    (
        parts.status,
        parts.headers,
        String::from_utf8(bytes.to_vec()).unwrap(),
    )
}

async fn events(sink: &MemorySink, n: usize) -> Vec<CloudEvent> {
    for _ in 0..100 {
        if sink.0.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sink.0.lock().unwrap().clone()
}

fn chat(model: &str, stream: bool) -> Value {
    json!({"model": model, "stream": stream, "stream_options": {"include_usage": true}, "messages": [{"role": "user", "content": "Ciao"}]})
}

#[tokio::test]
async fn readiness_needs_a_snapshot() {
    let state = Arc::new(AppState::new(None, Metering::start("/t".into(), vec![])));
    let status = |uri: &'static str| {
        let s = state.clone();
        async move {
            app(s)
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(status("/healthz").await, StatusCode::OK);
    assert_eq!(status("/readyz").await, StatusCode::SERVICE_UNAVAILABLE);
}

/// Log lines written on this thread while the guard returned by `capture_logs` lives.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Logs>> = const { std::cell::RefCell::new(None) };
}

/// Writes into the capture of the thread that logs, if it has one; otherwise nowhere.
struct ThreadWriter;

impl std::io::Write for ThreadWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        CAPTURE.with(|c| {
            if let Some(logs) = &*c.borrow() {
                logs.0.lock().unwrap().extend_from_slice(buf);
            }
        });
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct CaptureGuard;

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURE.with(|c| *c.borrow_mut() = None);
    }
}

/// One global subscriber for the whole test binary, set once. A subscriber set per thread
/// with `set_default` misses events: a test on another thread that reaches a callsite
/// first, with no subscriber, makes tracing cache "nobody listens" for it. The tests run
/// on the current-thread runtime, so the requests log on the thread of the test.
fn capture_logs() -> (Logs, CaptureGuard) {
    static GLOBAL: std::sync::Once = std::sync::Once::new();
    GLOBAL.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(|| ThreadWriter)
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("one global subscriber");
    });
    let logs = Logs::default();
    CAPTURE.with(|c| *c.borrow_mut() = Some(logs.clone()));
    (logs, CaptureGuard)
}

#[tokio::test]
async fn readiness_probes_are_not_logged_as_failed_requests() {
    let (logs, _guard) = capture_logs();
    // Without a snapshot the node answers 503 to the probe, as when it retires, and to a
    // request: only the request is a failure worth a line.
    let state = Arc::new(AppState::new(None, Metering::start("/t".into(), vec![])));
    for uri in ["/readyz", "/v1/models"] {
        let resp = app(state.clone())
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE, "{uri}");
    }
    let text = logs.text();
    assert!(
        text.lines()
            .any(|l| l.contains("uri=/v1/models") && l.contains("response failed")),
        "{text}"
    );
    assert!(!text.contains("uri=/readyz"), "{text}");
}

#[tokio::test]
async fn an_unknown_path_is_named_in_one_log_line() {
    let (logs, _guard) = capture_logs();
    let state = Arc::new(AppState::new(None, Metering::start("/t".into(), vec![])));
    let long = format!("/{}", "a".repeat(5000));
    for uri in ["/api/tags?key=lgw_secret", long.as_str()] {
        let resp = app(state.clone())
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_IMPLEMENTED, "{uri}");
    }
    let text = logs.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].contains("WARN") && lines[0].contains(r#"method=GET path="/api/tags""#),
        "{text}"
    );
    assert!(!text.contains("lgw_secret"), "{text}");
    assert!(lines[1].len() < 500, "{text}");
}

#[tokio::test]
async fn readiness_ends_with_the_retirement() {
    let (state, _) = node(&fake_ollama().await).await;
    let status = |uri: &'static str| {
        let s = state.clone();
        async move {
            app(s)
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(status("/readyz").await, StatusCode::OK);
    state.retiring.store(true, Ordering::Relaxed);
    assert_eq!(status("/readyz").await, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(status("/healthz").await, StatusCode::OK);
    // Still serving during the notice.
    assert_eq!(
        call(&state, chat("local-chat", false), Some(KEY)).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn keys_are_required() {
    let (state, _) = node(&fake_ollama().await).await;
    assert_eq!(
        call(&state, chat("local-chat", false), None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&state, chat("local-chat", false), Some("lgw_wrong"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn completion_through_ollama_records_usage() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["choices"][0]["message"]["content"], "Ciao");
    assert_eq!(v["model"], "local-chat");
    let request_id = headers[REQUEST_ID_HEADER].to_str().unwrap().to_string();
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].subject.as_deref(), Some(request_id.as_str()));
    assert_eq!(ev[0].data["usage"]["input_tokens"], 7);
    assert_eq!(ev[0].data["deployment"]["provider_family"], "ollama");
    assert_eq!(ev[0].data["outcome"]["status"], "success");
}

/// A node that cannot open `secrets` (not a recipient) still serves the snapshot: the
/// providers with a credential answer `provider_not_configured` without being called, the
/// others work (ADR-0032).
#[tokio::test]
async fn a_node_that_cannot_read_the_credentials_never_calls_without_them() {
    let snapshot = snapshot_with(&fake_ollama().await, |_| {}).await;
    let other = lgw_config::secrets::NodeKey::from_token("lgw_node_not-a-recipient");
    for key in [None, Some(&other)] {
        let metering = Metering::start("/gateway/test".into(), vec![]);
        let state = Arc::new(AppState::new(
            Some(Runtime::new(snapshot.clone(), key).unwrap()),
            metering,
        ));
        // The fake Ollama would fail the request without its credential: it is not called.
        let (status, _, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert!(
            body.contains("cannot read the credential of provider prv_ollama0001"),
            "{body}"
        );
        // A provider without a credential still answers.
        let (status, _, body) = call_at(
            &state,
            "/v1/responses",
            codex_body("codex-fast", false),
            Some(KEY),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

#[tokio::test]
async fn streaming_through_ollama() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call(&state, chat("local-chat", true), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(body.contains("\"content\":\"Ciao\""), "{body}");
    assert!(body.contains("\"prompt_tokens\":7"), "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    // Ollama's `reasoning` reaches a Chat client as `reasoning_content` (ADR-0062).
    assert!(body.contains("\"reasoning_content\":\"hm\""), "{body}");
    assert!(!body.contains("\"reasoning\":"), "{body}");
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["stream"], true);
    assert_eq!(ev[0].data["outcome"]["stop_reason"], "end_turn");
    assert!(ev[0].data["timing"]["time_to_first_token_ms"].is_u64());
}

#[tokio::test]
async fn falls_back_to_anthropic_when_ollama_is_down() {
    let (state, sink) = node("http://127.0.0.1:9").await;
    let (status, _, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"));
    let ev = events(&sink, 1).await;
    let attempts = ev[0].data["attempts"].as_array().unwrap().clone();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["error_category"], "provider_error");
    assert_eq!(ev[0].data["deployment"]["provider_family"], "anthropic");
}

/// A destination the egress rules refuse is not called, and the route moves on as after a
/// failed connection (ADR-0038). A snapshot without the rules (before 0.9) is not checked.
#[tokio::test]
async fn the_egress_rules_move_the_request_to_the_next_target() {
    let ollama = fake_ollama().await;
    let (state, sink) = node_with(&ollama, |doc| {
        doc["installation"]["egress_allowlist"] = json!([]);
    })
    .await;
    let (status, _, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"), "{body}");
    let ev = events(&sink, 1).await;
    let attempts = ev[0].data["attempts"].as_array().unwrap().clone();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["deployment_id"], "dep_ollamanimble");
    assert_eq!(attempts[0]["error_category"], "provider_error");

    let (state, _) = node_with(&ollama, |doc| {
        doc["installation"]
            .as_object_mut()
            .unwrap()
            .remove("egress_allowlist");
    })
    .await;
    let (status, _, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Ciao"), "unchecked, Ollama answers: {body}");
}

#[tokio::test]
async fn deployment_header_follows_the_organization_setting() {
    let ollama = fake_ollama().await;
    // Off by default: nothing tells the client which deployment answered.
    let (state, _) = node(&ollama).await;
    let (status, headers, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!headers.contains_key(DEPLOYMENT_HEADER));

    // On: every dialect names the deployment, streaming or not.
    let disclose =
        |doc: &mut Value| doc["organizations"][0]["disclose_deployment_header"] = json!(true);
    let (state, _) = node_with(&ollama, disclose).await;
    let (_, headers, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_ollamanimble");
    let (_, headers, _) = call(&state, chat("local-chat", true), Some(KEY)).await;
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_ollamanimble");
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages?beta=true",
        claude_code_body("Ciao", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_claudehaiku");
    // Messages translated for another family names its deployment too.
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        local_body(true, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_ollamanimble");
    let (status, headers, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("codex-fast", true),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_gpt54nano");

    // After a fallback it is the deployment that answered, not the first of the route.
    let (down, _) = node_with("http://127.0.0.1:9", disclose).await;
    let (status, headers, body) = call(&down, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[DEPLOYMENT_HEADER], "dep_claudehaiku");
}

#[tokio::test]
async fn request_errors_follow_the_openai_shape() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, body) = call(&state, chat("nope", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.contains("model_not_found"));

    let mut n2 = chat("local-chat", true);
    n2["n"] = json!(2);
    let (status, _, body) = call(&state, n2, Some(KEY)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "unsupported_feature");
    assert_eq!(v["error"]["param"], "n");
}

#[tokio::test]
async fn models_list_both_dialects() {
    let (state, _) = node(&fake_ollama().await).await;
    let resp = app(state)
        .oneshot(
            Request::get("/v1/models")
                .header("x-api-key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let v: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["data"].as_array().unwrap().len(), 3);
    assert_eq!(v["first_id"], "claude-fast");
}

// --- Messages (Claude Code), faithful mode -------------------------------------------

const CLAUDE_CODE: &[(&str, &str)] = &[
    ("anthropic-version", "2023-06-01"),
    (
        "anthropic-beta",
        "interleaved-thinking-2025-05-14,context-management-2025-06-27",
    ),
    ("x-claude-code-session-id", "s1"),
];

/// A Claude Code style body: block system, an input whose key order must survive, and a
/// field the canonical model does not know.
fn claude_code_body(content: &str, stream: bool) -> String {
    format!(
        r#"{{"model":"claude-fast","max_tokens":64,"stream":{stream},"system":[{{"type":"text","text":"Sei Claude Code.","cache_control":{{"type":"ephemeral"}}}}],"context_management":{{"edits":[]}},"messages":[{{"role":"user","content":"{content}"}},{{"role":"assistant","content":[{{"type":"tool_use","id":"t1","name":"edit","input":{{"z":1,"a":2}}}}]}},{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}]}}"#
    )
}

fn seen() -> (HeaderMap, String) {
    SEEN.lock()
        .unwrap()
        .clone()
        .expect("the provider was called")
}

#[tokio::test]
async fn messages_are_forwarded_faithfully() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages?beta=true",
        claude_code_body("Ciao", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"));
    assert!(headers.contains_key(REQUEST_ID_HEADER));
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["dialect"], "messages");
    assert_eq!(ev[0].data["usage"]["input_tokens"], 11);
}

/// A faithful stream whose event never ends: the node stops reading it at 16 MiB, ends
/// the stream with an error in the dialect and records the error.
#[tokio::test]
async fn a_faithful_stream_event_over_the_limit_stops_the_stream() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("huge event", true),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.starts_with("event: message_start"), "{}", &body[..200]);
    let tail = &body[body.len().saturating_sub(400)..];
    assert!(tail.contains("event: error"), "{tail}");
    assert!(
        body.len() < lgw_adapter_common::MAX_EVENT_BYTES + (1 << 20),
        "{}",
        body.len()
    );
    // 16 MiB is 256 chunks: the node stopped well before the 400 on offer.
    let produced = HUGE_PRODUCED.load(Ordering::SeqCst);
    assert!(produced < 360, "{produced} chunks produced");
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["outcome"]["status"], "error", "{}", ev[0].data);
}

/// Two slots on one host each call their own Bifrost (ADR-0043), whatever address the
/// snapshot gives every node.
#[tokio::test]
async fn the_node_calls_its_own_bifrost_over_the_snapshots() {
    let ollama = fake_ollama().await;
    let snapshot = snapshot_with(&ollama, |doc| {
        doc["sidecars"]["bifrost"]["base_url"] = json!("http://127.0.0.1:9");
    })
    .await;
    let metering = || Metering::start("/gateway/test".into(), vec![]);
    let dead = Runtime::new(snapshot.clone(), Some(&node_key())).unwrap();
    assert_eq!(dead.bifrost_url(), Some("http://127.0.0.1:9"));
    let state = Arc::new(AppState::new(Some(dead), metering()));
    let body = claude_code_body("Ciao", false);
    let (status, _, _) =
        call_at(&state, "/v1/messages", body.clone(), Some(KEY), CLAUDE_CODE).await;
    assert_ne!(status, StatusCode::OK, "the snapshot's Bifrost is down");

    let own = fake_bifrost().await;
    let runtime = Runtime::new(snapshot, Some(&node_key()))
        .unwrap()
        .with_bifrost_url(Some(&own));
    assert_eq!(runtime.bifrost_url(), Some(own.as_str()));
    let state = Arc::new(AppState::new(Some(runtime), metering()));
    let (status, _, body) = call_at(&state, "/v1/messages", body, Some(KEY), CLAUDE_CODE).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"));
}

#[test]
fn a_snapshot_without_bifrost_stays_without() {
    let raw = include_str!("../../../spec/fixtures/snapshot/0.13/example.json");
    let mut doc: Value = serde_json::from_str(raw).unwrap();
    doc["sidecars"] = json!({});
    doc["providers"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["adapter"] != "bifrost");
    let keep: Vec<String> = doc["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    doc["deployments"]
        .as_array_mut()
        .unwrap()
        .retain(|d| keep.iter().any(|k| d["provider_id"] == k.as_str()));
    let deployments: Vec<String> = doc["deployments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_string())
        .collect();
    for m in doc["models"].as_array_mut().unwrap() {
        m["route"]["targets"]
            .as_array_mut()
            .unwrap()
            .retain(|t| deployments.iter().any(|d| t["deployment_id"] == d.as_str()));
    }
    doc["models"]
        .as_array_mut()
        .unwrap()
        .retain(|m| !m["route"]["targets"].as_array().unwrap().is_empty());
    doc["prices"] = json!([]);
    let snapshot = Snapshot::from_json(doc.to_string().as_bytes()).unwrap();
    let runtime = Runtime::new(snapshot, Some(&node_key()))
        .unwrap()
        .with_bifrost_url(Some("http://127.0.0.1:47191"));
    assert_eq!(runtime.bifrost_url(), None);
}

#[tokio::test]
async fn messages_stream_is_relayed_byte_for_byte() {
    let (state, sink) = node(&fake_ollama().await).await;
    // The constraints are the gateway's: they never reach the provider.
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("Ciao", true),
        Some(KEY),
        &claude_code_with("mode=native"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(
        !headers.contains_key("anthropic-organization-id"),
        "upstream headers never reach the client"
    );
    assert_eq!(body, ANTHROPIC_SSE);

    let (up_headers, up_body) = seen();
    assert_eq!(up_headers["anthropic-version"], "2023-06-01");
    assert_eq!(
        up_headers["anthropic-beta"],
        "interleaved-thinking-2025-05-14,context-management-2025-06-27"
    );
    assert!(!up_headers.contains_key("x-claude-code-session-id"));
    assert!(!up_headers.contains_key(CONSTRAINTS));
    assert!(
        !up_headers.contains_key("authorization"),
        "the client's gateway key is not forwarded"
    );
    assert!(
        up_body.contains(r#""input":{"z":1,"a":2}"#),
        "nested JSON keeps its bytes: {up_body}"
    );
    assert!(up_body.contains(r#""context_management":{"edits":[]}"#));

    let ev = events(&sink, 1).await;
    let d = &ev[0].data;
    assert_eq!(d["outcome"]["status"], "success");
    assert_eq!(d["outcome"]["stop_reason"], "end_turn");
    assert_eq!(d["usage"]["input_tokens"], 20);
    assert_eq!(d["usage"]["cache_read_tokens"], 100);
    assert_eq!(d["usage"]["output_tokens"], 5);
}

/// A Claude Code request for `local-chat`, whose first deployment is Ollama.
fn local_body(stream: bool, tools: bool) -> String {
    let mut body: Value = serde_json::from_str(
        &claude_code_body("Ciao", stream).replace("claude-fast", "local-chat"),
    )
    .unwrap();
    if tools {
        body["tools"] = json!([{"name": "Read", "description": "Reads a file",
            "input_schema": {"type": "object", "properties": {"file_path": {"type": "string"}}}}]);
    }
    body.to_string()
}

/// The events of an SSE body: name and data.
fn sse_events(body: &str) -> Vec<(String, Value)> {
    body.split("\n\n")
        .filter_map(|ev| {
            let name = ev.lines().find_map(|l| l.strip_prefix("event: "))?;
            let data = ev.lines().find_map(|l| l.strip_prefix("data: "))?;
            Some((name.to_string(), serde_json::from_str(data).unwrap()))
        })
        .collect()
}

#[tokio::test]
async fn messages_to_another_family_are_translated() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        local_body(false, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[TRANSLATED_HEADER], "true");
    let v: Value = serde_json::from_str(&body).unwrap();
    let request_id = headers[REQUEST_ID_HEADER].to_str().unwrap();
    assert_eq!(
        v,
        json!({"id": format!("msg_{}", request_id.trim_start_matches("req_")),
            "type": "message", "role": "assistant", "model": "local-chat",
            "content": [{"type": "text", "text": "Ciao"}],
            "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 7, "cache_creation_input_tokens": 0,
                "cache_read_input_tokens": 0, "output_tokens": 3}})
    );
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["dialect"], "messages");
    assert_eq!(ev[0].data["translated"], true);
    assert_eq!(ev[0].data["deployment"]["provider_family"], "ollama");
    assert_eq!(ev[0].data["usage"]["input_tokens"], 7);
}

#[tokio::test]
async fn translated_messages_stream_as_messages() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        local_body(true, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    let events_out = sse_events(&body);
    let names: Vec<&str> = events_out.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ],
        "{body}"
    );
    assert_eq!(
        events_out[2].1["delta"],
        json!({"type": "text_delta", "text": "Ciao"})
    );
    assert!(
        !body.contains("hm"),
        "reasoning of another family is not shown: {body}"
    );
    assert_eq!(
        events_out[4].1["usage"],
        json!({"input_tokens": 7, "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 0, "output_tokens": 3})
    );
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["stream"], true);
    assert_eq!(ev[0].data["outcome"]["stop_reason"], "end_turn");
}

#[tokio::test]
async fn translated_tool_calls_reach_claude_code_as_tool_use() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        local_body(false, true),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["content"],
        json!([{"type": "tool_use", "id": "call_1", "name": "Read", "input": {"file_path": "a.rs"}}])
    );
    assert_eq!(v["stop_reason"], "tool_use");

    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        local_body(true, true),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let out = sse_events(&body);
    let tool: Vec<&Value> = out
        .iter()
        .filter(|(_, d)| d["index"] == 1)
        .map(|(_, d)| d)
        .collect();
    assert_eq!(
        tool[0]["content_block"],
        json!({"type": "tool_use", "id": "call_1", "name": "Read", "input": {}}),
        "{body}"
    );
    // The arguments arrive once, whole, after the text block.
    assert_eq!(tool.len(), 3, "{body}");
    assert_eq!(
        tool[1]["delta"],
        json!({"type": "input_json_delta", "partial_json": r#"{"file_path":"a.rs"}"#})
    );
    let delta = out.iter().find(|(n, _)| n == "message_delta").unwrap();
    assert_eq!(delta.1["delta"]["stop_reason"], "tool_use");
}

#[tokio::test]
async fn messages_fall_back_from_a_translated_deployment_to_a_faithful_one() {
    let (state, sink) = node("http://127.0.0.1:9").await;
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        local_body(false, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"), "{body}");
    let ev = events(&sink, 1).await;
    let attempts = ev[0].data["attempts"].as_array().unwrap().clone();
    assert_eq!(attempts.len(), 2);
    assert_eq!(ev[0].data["deployment"]["provider_family"], "anthropic");
    // The faithful attempt answered: the failed translation does not mark the event.
    assert!(ev[0].data.get("translated").is_none());
}

#[tokio::test]
async fn messages_structured_output_reaches_another_family() {
    // `output_config.format` used to vanish in translation, without a word: now it becomes
    // the provider's structured output (canonical-mappings.md#output-strutturato).
    let (state, _) = node(&fake_ollama().await).await;
    let schema = json!({"type": "object", "properties": {"city": {"type": "string"}, "temp_c": {"type": "number"}},
        "required": ["city", "temp_c"], "additionalProperties": false});
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        json!({"model": "local-chat", "max_tokens": 100,
            "messages": [{"role": "user", "content": "Meteo a Roma in JSON"}],
            "output_config": {"format": {"type": "json_schema", "schema": schema}}})
        .to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["content"][0]["text"], "{\"city\":\"Roma\",\"temp_c\":21}");
    assert_eq!(headers["x-gateway-translated"], "true");
    assert_eq!(headers["request-id"], headers[REQUEST_ID_HEADER]);

    // A format Anthropic does not define is refused, with the gateway's code.
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        json!({"model": "local-chat", "max_tokens": 100,
            "messages": [{"role": "user", "content": "Ciao"}],
            "output_config": {"format": {"type": "regex", "pattern": "a+"}}})
        .to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["type"], "invalid_request_error");
    assert_eq!(v["error"]["code"], "unsupported_feature");
    assert_eq!(headers["request-id"], headers[REQUEST_ID_HEADER]);
}

#[tokio::test]
async fn messages_errors_keep_anthropic_semantics() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("overloaded", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status.as_u16(), 529, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["type"], "error");
    assert_eq!(v["error"]["type"], "overloaded_error");
    // The gateway's code, as in the OpenAI dialects, and the Anthropic-style request id.
    assert_eq!(v["error"]["code"], "provider_overloaded");
    assert_eq!(headers["request-id"], headers[REQUEST_ID_HEADER]);
    assert_eq!(
        v["request_id"],
        headers[REQUEST_ID_HEADER].to_str().unwrap()
    );
    assert_eq!(headers["retry-after"], "3");
    assert_eq!(headers["x-should-retry"], "true");

    // The gateway's own Anthropic credentials refused: not the client's fault.
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("bad credentials", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(!body.contains("x-api-key"));

    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("Ciao", false),
        None,
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("authentication_error"));
}

#[tokio::test]
async fn count_tokens_is_estimated_for_another_family() {
    let (state, _) = node(&fake_ollama().await).await;
    let body = local_body(false, false);
    let chars = body.len();
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages/count_tokens",
        body,
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers["x-gateway-token-count"], "estimated");
    assert_eq!(body, format!(r#"{{"input_tokens":{}}}"#, chars.div_ceil(4)));
}

#[tokio::test]
async fn count_tokens_is_forwarded() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, body) = call_at(
        &state,
        "/v1/messages/count_tokens",
        claude_code_body("Ciao", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, r#"{"input_tokens":42}"#);
}

const RESPONSES_SSE: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\"}}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"Ci\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":50,\"output_tokens\":3}}}\n\n";

/// A Codex-shaped request: encrypted reasoning sent back, a `custom` tool, `store: false`.
fn codex_body(model: &str, stream: bool) -> String {
    json!({
        "model": model, "instructions": "You are Codex.", "store": false, "stream": stream,
        "include": ["reasoning.encrypted_content"], "reasoning": {"effort": "low", "summary": "auto"},
        "prompt_cache_key": "thread_1",
        "tools": [{"type": "custom", "name": "apply_patch", "format": {"type": "grammar", "syntax": "lark", "definition": "start: x"}}],
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Ciao"}]},
            {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAAAABo..."}
        ]
    })
    .to_string()
}

#[tokio::test]
async fn responses_are_forwarded_faithfully() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("codex-fast", false),
        Some(KEY),
        &[("session_id", "s1")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!headers.contains_key(TRANSLATED_HEADER));
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["id"], "resp_1");
    let d = &events(&sink, 1).await[0].data;
    assert!(d.get("translated").is_none());
    assert_eq!(d["deployment"]["provider_family"], "openai");
    assert_eq!(d["usage"]["input_tokens"], 20);
    assert_eq!(d["usage"]["cache_read_tokens"], 10);
    assert_eq!(d["usage"]["reasoning_tokens"], 2);
}

#[tokio::test]
async fn responses_stream_is_relayed_byte_for_byte() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("codex-fast", true),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert_eq!(body, RESPONSES_SSE);
    let d = &events(&sink, 1).await[0].data;
    assert_eq!(d["outcome"]["status"], "success");
    assert_eq!(d["outcome"]["stop_reason"], "end_turn");
    assert_eq!(d["usage"]["input_tokens"], 50);
}

#[tokio::test]
async fn responses_to_another_family_are_translated() {
    // local-chat goes to Ollama, which does not speak Responses: the answer is rendered as
    // Responses. codex_body declares apply_patch, so the fake model calls a tool.
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("local-chat", false),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[TRANSLATED_HEADER], "true");
    let rid = headers[REQUEST_ID_HEADER]
        .to_str()
        .unwrap()
        .trim_start_matches("req_")
        .to_string();
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["id"], format!("resp_{rid}"));
    assert_eq!(v["object"], "response");
    assert_eq!(v["status"], "completed");
    assert_eq!(v["model"], "local-chat");
    assert_eq!(
        v["output"],
        json!([{"type": "function_call", "id": format!("fc_{rid}_0"), "call_id": "call_1",
            "name": "Read", "arguments": "{\"file_path\": \"a.rs\"}", "status": "completed"}])
    );
    assert_eq!(v["usage"]["total_tokens"], 49);
    let d = &events(&sink, 1).await[0].data;
    assert_eq!(d["dialect"], "responses");
    assert_eq!(d["translated"], true);
    assert_eq!(d["deployment"]["id"], "dep_ollamanimble");
}

#[tokio::test]
async fn translated_responses_stream_as_responses() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("local-chat", true),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers[TRANSLATED_HEADER], "true");
    let events = sse_events(&body);
    let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names[..2], ["response.created", "response.in_progress"]);
    assert_eq!(names.last(), Some(&"response.completed"));
    for (i, (_, data)) in events.iter().enumerate() {
        assert_eq!(data["sequence_number"], i as u64, "{body}");
    }
    // Codex reads each item from output_item.done: the text, then the complete call.
    let done: Vec<&Value> = events
        .iter()
        .filter(|(n, _)| n == "response.output_item.done")
        .map(|(_, d)| &d["item"])
        .collect();
    assert_eq!(done.len(), 2, "{body}");
    assert_eq!(done[0]["content"][0]["text"], "Leggo.");
    assert_eq!(done[1]["type"], "function_call");
    assert_eq!(done[1]["arguments"], "{\"file_path\": \"a.rs\"}");
    let completed = &events.last().unwrap().1["response"];
    assert_eq!(completed["output"], json!(done));
    assert_eq!(completed["usage"]["input_tokens"], 40);
}

#[tokio::test]
async fn provider_state_shared_by_tenants_is_refused() {
    let (state, sink) = node(&fake_ollama().await).await;
    let with = |field: &str, value: Value| {
        let mut b: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
        b[field] = value;
        b.to_string()
    };
    for body in [
        with("previous_response_id", json!("resp_of_someone_else")),
        with("store", json!(true)),
        with("background", json!(true)),
        with("conversation", json!("conv_1")),
    ] {
        let (status, _, text) = call_at(&state, "/v1/responses", body, Some(KEY), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
        assert!(text.contains("unsupported_feature"), "{text}");
    }
    let mut file: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    file["input"][0]["content"] = json!([{"type": "input_file", "file_id": "file_x"}]);
    let (status, _, _) = call_at(&state, "/v1/responses", file.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Nested references, whatever their JSON type, are refused too.
    let mut tool: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    tool["tools"] = json!([{"type": "code_interpreter", "container": {"type": "auto", "file_ids": ["file_x"]}}]);
    let (status, _, _) = call_at(&state, "/v1/responses", tool.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut b: Value = serde_json::from_str(&claude_code_body("Ciao", false)).unwrap();
    b["container"] = json!("container_x");
    let (status, _, text) = call_at(
        &state,
        "/v1/messages",
        b.to_string(),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    // Exemptions follow position, not content: a top-level "type" exempts nothing.
    let mut sneaky: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    sneaky["type"] = json!("tool_use");
    sneaky["input"][0]["content"] = json!([{"type": "input_file", "file_id": "file_x"}]);
    let (status, _, _) = call_at(&state, "/v1/responses", sneaky.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut nested: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    nested["input"][0]["parameters"] = json!({"file_id": "file_x"});
    let (status, _, _) = call_at(&state, "/v1/responses", nested.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A duplicate key could be read differently by the provider: refused before any check.
    let dup = codex_body("codex-fast", false).replacen('{', r#"{"store":true,"#, 1);
    let (status, _, text) = call_at(&state, "/v1/responses", dup, Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert_eq!(events(&sink, 10).await.len(), 10);
}

#[tokio::test]
async fn responses_are_never_stored_by_the_provider() {
    let (state, _) = node(&fake_ollama().await).await;
    let mut b: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    b.as_object_mut().unwrap().remove("store");
    let (status, _, text) = call_at(&state, "/v1/responses", b.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    // null is not a way around it: store is always forced to false.
    b["store"] = Value::Null;
    let (status, _, text) = call_at(&state, "/v1/responses", b.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::OK, "{text}");
}

#[tokio::test]
async fn client_schemas_may_use_resource_names() {
    // A function of the client may well have a parameter called file_id.
    let (state, _) = node(&fake_ollama().await).await;
    let b = claude_code_body("Ciao", false).replacen(
        r#""messages":"#,
        r#""tools":[{"name":"open","input_schema":{"type":"object","properties":{"file_id":{"type":"string"}}}}],"messages":"#,
        1,
    )
    .replace(r#"{"z":1,"a":2}"#, r#"{"file_id":"mine"}"#);
    let (status, _, text) = call_at(&state, "/v1/messages", b, Some(KEY), CLAUDE_CODE).await;
    assert_eq!(status, StatusCode::OK, "{text}");
}

#[tokio::test]
async fn limits_refuse_with_429() {
    let ollama = fake_ollama().await;
    let (state, sink) = node_with(&ollama, |doc| {
        doc["limits"][1]["rate_limits"] =
            json!([{"metric": "requests", "limit": 1, "window_seconds": 3600}]);
    })
    .await;
    let (status, _, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, headers, body) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(headers.contains_key(header::RETRY_AFTER));
    assert!(
        !headers.contains_key(RECEIPT),
        "an admission refusal has no receipt"
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "rate_limit_exceeded", "{body}");
    // The refused request has its usage event too, with the 429.
    let evs = events(&sink, 2).await;
    assert_eq!(
        evs[1].data["outcome"]["http_status"], 429,
        "{:?}",
        evs[1].data
    );

    // A spent budget answers in the Messages dialect as Anthropic does.
    let (state, _) = node_with(&ollama, |doc| {
        doc["limits"][0]["budget"]["amount"] = json!("0");
    })
    .await;
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        json!({"model": "local-chat", "max_tokens": 10, "messages": [{"role": "user", "content": "Ciao"}]}).to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["type"], "rate_limit_error", "{body}");
    assert_eq!(v["error"]["code"], "insufficient_quota", "{body}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Budget mensile"),
        "{body}"
    );
}

#[tokio::test]
async fn payloads_follow_the_logging_policy() {
    let ollama = fake_ollama().await;
    let snapshot = snapshot_with(&ollama, |doc| {
        doc["keys"][0]["logging"] =
            json!({"mode": "full", "sample_percent": 0, "retention_days": 7, "redaction": true});
    })
    .await;
    let payload_sink = Arc::new(MemorySink::default());
    let metering = Metering::start(
        "/gateway/test".into(),
        vec![Arc::new(MemorySink::default())],
    )
    .with_payloads(capture::Payloads::start(
        "/gateway/test".into(),
        payload_sink.clone(),
    ));
    let state = Arc::new(AppState::new(
        Some(Runtime::new(snapshot, Some(&node_key())).unwrap()),
        metering,
    ));

    let body = json!({"model": "local-chat", "messages": [{"role": "user", "content": "Scrivi a mario@example.it"}]});
    let (status, _, out) = call(&state, body, Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let (status, _, _) = call(&state, chat("local-chat", true), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call_at(
        &state,
        "/v1/messages",
        json!({"model": "claude-fast", "max_tokens": 10, "stream": true, "messages": [{"role": "user", "content": "Ciao"}]}).to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call_at(
        &state,
        "/v1/responses",
        codex_body("local-chat", true),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let got = events(&payload_sink, 4).await;
    assert_eq!(got.len(), 4);
    let first = &got[0].data;
    assert_eq!(got[0].kind, "lgw.payload.captured");
    assert_eq!(
        first["request"]["content"]["messages"][0]["content"],
        "Scrivi a [REDACTED:email]"
    );
    assert_eq!(first["redactions"]["email"], 1);
    assert_eq!(first["response"]["encoding"], "json");
    assert_eq!(
        first["response"]["content"]["choices"][0]["message"]["content"],
        "Ciao"
    );
    // Streams are saved reassembled, as the dialect answers without streaming.
    let streamed = &got[1].data["response"];
    assert_eq!(streamed["encoding"], "json", "{streamed}");
    assert_eq!(streamed["reassembled"], true);
    assert_eq!(streamed["content"]["object"], "chat.completion");
    assert_eq!(
        streamed["content"]["choices"][0]["message"]["content"],
        "Ciao"
    );
    assert_eq!(streamed["content"]["choices"][0]["finish_reason"], "stop");
    let faithful = &got[2].data;
    assert_eq!(faithful["dialect"], "messages");
    let message = &faithful["response"]["content"];
    assert_eq!(faithful["response"]["reassembled"], true);
    assert_eq!(message["type"], "message");
    assert_eq!(
        message["content"],
        json!([{"type": "text", "text": "Ciao"}])
    );
    assert_eq!(message["stop_reason"], "end_turn");
    assert_eq!(message["usage"]["input_tokens"], 20);
    assert_eq!(message["usage"]["output_tokens"], 5);
    assert_eq!(
        faithful["response"]["size_bytes"],
        ANTHROPIC_SSE.len(),
        "the size is the stream's"
    );
    let responses = &got[3].data["response"];
    assert_eq!(responses["reassembled"], true, "{responses}");
    assert_eq!(responses["content"]["status"], "completed");
    assert_eq!(
        responses["content"]["output"][0]["content"][0]["text"],
        "Leggo."
    );
    assert_eq!(responses["content"]["output"][1]["type"], "function_call");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/payload.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for e in &got {
        let doc = serde_json::to_value(e).unwrap();
        let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    // The example key records metadata only: no payload.
    let plain = snapshot_with(&ollama, |_| {}).await;
    let payload_sink = Arc::new(MemorySink::default());
    let metering = Metering::start(
        "/gateway/test".into(),
        vec![Arc::new(MemorySink::default())],
    )
    .with_payloads(capture::Payloads::start(
        "/gateway/test".into(),
        payload_sink.clone(),
    ));
    let state = Arc::new(AppState::new(
        Some(Runtime::new(plain, Some(&node_key())).unwrap()),
        metering,
    ));
    let (status, _, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(payload_sink.0.lock().unwrap().is_empty());
}

/// Only in-house destinations for the default project, and no streaming on Chat
/// Completions (policy `pol_onlylocal01`).
fn only_local(doc: &mut Value) {
    doc["policies"][0]["source"] = json!(
        "forbid (principal in Lgw::Project::\"prj_default01\", action == Lgw::Action::\"infer\", resource) unless { resource.local };\nforbid (principal, action, resource) when { context.stream && context.dialect == \"chat_completions\" };"
    );
}

#[tokio::test]
async fn access_policies_filter_targets_and_refuse_with_403() {
    let ollama = fake_ollama().await;
    let (state, sink) = node_with(&ollama, only_local).await;

    // A remote model: every target is forbidden.
    let (status, _, out) = call(&state, chat("claude-fast", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{out}");
    assert!(out.contains("pol_onlylocal01"), "{out}");
    // The same through the Messages dialect and count_tokens.
    let messages = json!({"model": "claude-fast", "max_tokens": 10, "messages": [{"role": "user", "content": "Ciao"}]}).to_string();
    let (status, _, _) = call_at(&state, "/v1/messages", messages.clone(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call_at(
        &state,
        "/v1/messages/count_tokens",
        messages,
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A local model passes; streaming on Chat Completions is forbidden by the second rule.
    let (status, _, out) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let (status, _, _) = call(&state, chat("local-chat", true), Some(KEY)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let got = events(&sink, 4).await;
    assert_eq!(got.len(), 4, "count_tokens makes no usage event");
    let denied = &got[0].data["outcome"];
    assert_eq!(denied["http_status"], 403);
    assert_eq!(denied["error_category"], "permission");
    assert_eq!(denied["policy_ids"], json!(["pol_onlylocal01"]));
    assert!(got[2].data["outcome"].get("policy_ids").is_none());
    assert_eq!(
        got[3].data["outcome"]["policy_ids"],
        json!(["pol_onlylocal01"])
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for e in &got {
        let doc = serde_json::to_value(e).unwrap();
        let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    // A mixed route keeps only its local target: when Ollama is down, the request does
    // not fall back to Anthropic.
    let (state, sink) = node_with("http://127.0.0.1:9", only_local).await;
    let (status, _, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_ne!(status, StatusCode::OK);
    let got = events(&sink, 1).await;
    let attempts = got[0].data["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0]["deployment_id"], "dep_ollamanimble");

    // The same Ollama model is not local any more when it runs outside, or when the
    // provider is not in house (ADR-0039): every target of the route is forbidden.
    fn set(doc: &mut Value, list: &str, id: &str, field: &str, value: bool) {
        let items = doc[list].as_array_mut().unwrap();
        let item = items.iter_mut().find(|i| i["id"] == id).unwrap();
        item[field] = json!(value);
    }
    let outside: [fn(&mut Value); 2] = [
        |doc| {
            set(
                doc,
                "deployments",
                "dep_ollamanimble",
                "remote_execution",
                true,
            )
        },
        |doc| set(doc, "providers", "prv_ollama0001", "on_premises", false),
    ];
    for edit in outside {
        let (state, _) = node_with(&ollama, |doc| {
            only_local(doc);
            edit(doc);
        })
        .await;
        let (status, _, out) = call(&state, chat("local-chat", false), Some(KEY)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{out}");
    }

    // A snapshot whose policies do not compile is refused.
    let bad = snapshot_with(&ollama, |doc| {
        doc["policies"][0]["source"] = json!("permit (principal, action, resource);");
    })
    .await;
    assert!(Runtime::new(bad, Some(&node_key())).is_err());
}

/// Embedding deployments: `nomic-embed-text` on the fake Ollama and on a server that is
/// down, `all-minilm` on the fake Ollama. `embed-local` serves nomic first;
/// `embed-failover` starts on the server that is down and has all-minilm, with a higher
/// weight, before the working nomic. `local-chat` gets the working nomic first.
fn with_embeddings(doc: &mut Value) {
    let mut down = doc["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "prv_ollama0001")
        .unwrap()
        .clone();
    down["id"] = json!("prv_ollamadown");
    down["base_url"] = json!("http://127.0.0.1:9");
    down.as_object_mut().unwrap().remove("has_credential");
    doc["providers"].as_array_mut().unwrap().push(down);
    for (id, provider, model) in [
        ("dep_ollamanomic", "prv_ollama0001", "nomic-embed-text"),
        ("dep_nomicdown01", "prv_ollamadown", "nomic-embed-text"),
        ("dep_ollamaminilm", "prv_ollama0001", "all-minilm"),
    ] {
        doc["deployments"].as_array_mut().unwrap().push(json!({
            "id": id, "organization_id": "org_default01", "provider_id": provider,
            "upstream_model": model, "capabilities": {"embeddings": true},
        }));
    }
    let route = |targets: Value| {
        json!({"strategy": "priority", "targets": targets,
            "fallback_on": ["connect_error", "server_error"], "max_attempts": 3})
    };
    for (name, targets) in [
        (
            "embed-local",
            json!([
                {"deployment_id": "dep_ollamanomic", "priority": 0, "weight": 1},
                {"deployment_id": "dep_ollamaminilm", "priority": 1, "weight": 1},
            ]),
        ),
        (
            "embed-failover",
            json!([
                {"deployment_id": "dep_ollamanomic", "priority": 2, "weight": 1},
                {"deployment_id": "dep_ollamaminilm", "priority": 1, "weight": 5},
                {"deployment_id": "dep_nomicdown01", "priority": 0, "weight": 1},
            ]),
        ),
    ] {
        doc["models"].as_array_mut().unwrap().push(json!({
            "name": name, "organization_id": "org_default01", "route": route(targets),
        }));
    }
    let local = doc["models"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|m| m["name"] == "local-chat")
        .unwrap();
    local["route"]["targets"].as_array_mut().unwrap().insert(
        0,
        json!({"deployment_id": "dep_ollamanomic", "priority": 0, "weight": 9}),
    );
}

fn case12(file: &str) -> Value {
    let p = format!(
        "{}/../../spec/fixtures/canonical/0.2/12-embeddings/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

async fn embed(state: &Arc<AppState>, body: Value) -> (StatusCode, HeaderMap, Value) {
    let (status, headers, out) =
        call_at(state, "/v1/embeddings", body.to_string(), Some(KEY), &[]).await;
    let v = serde_json::from_str(&out).unwrap_or_else(|_| panic!("{out}"));
    (status, headers, v)
}

#[tokio::test]
async fn embeddings_through_ollama_follow_the_contract() {
    let (state, sink) = node_with(&fake_ollama().await, with_embeddings).await;
    let (status, headers, out) = embed(&state, case12("embeddings.request.json")).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(out, case12("embeddings.response.json"));

    let ev = events(&sink, 1).await;
    let expected = case12("expected-usage-event.json")["data"].clone();
    for field in [
        "model",
        "dialect",
        "stream",
        "usage",
        "deployment",
        "attempts",
    ] {
        assert_eq!(ev[0].data[field], expected[field], "{field}");
    }
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(&ev[0]).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&doc));

    // Without encoding_format the client gets numbers; one string is one input.
    let (status, _, out) = embed(&state, json!({"model": "embed-local", "input": "ciao"})).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["data"][0]["embedding"], json!([0.25, 0.25, 0.25, 0.25]));
    assert_eq!(out["usage"], json!({"prompt_tokens": 3, "total_tokens": 3}));
}

#[tokio::test]
async fn embedding_fallback_stays_in_one_vector_space() {
    let (state, sink) = node_with(&fake_ollama().await, with_embeddings).await;
    let (status, _, out) = embed(
        &state,
        json!({"model": "embed-failover", "input": ["uno", "due"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["data"][1]["embedding"], json!([0.5, 0.5, 0.5, 0.5]));
    let ev = events(&sink, 1).await;
    assert_eq!(
        ev[0].data["attempts"],
        json!([
            {"deployment_id": "dep_nomicdown01", "status": "error", "error_category": "provider_error", "local": true},
            {"deployment_id": "dep_ollamanomic", "status": "success", "local": true},
        ])
    );
}

#[tokio::test]
async fn chat_and_embeddings_keep_to_their_deployments() {
    let (state, sink) = node_with(&fake_ollama().await, with_embeddings).await;
    // local-chat has the embedding deployment first: chat skips it.
    let (status, _, out) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    // ...and embeddings use only it.
    let (status, _, out) = embed(&state, json!({"model": "local-chat", "input": "x"})).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    // A model without embedding deployments.
    let (status, _, out) = embed(&state, json!({"model": "claude-fast", "input": "x"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let expected: Value = serde_json::from_str(
        &case12("embeddings.error.no-embedding-deployment.json")
            .to_string()
            .replace("chat-fast", "claude-fast"),
    )
    .unwrap();
    assert_eq!(out, expected);

    let ev = events(&sink, 3).await;
    assert_eq!(
        ev[0].data["attempts"][0]["deployment_id"],
        "dep_ollamanimble"
    );
    assert_eq!(ev[0].data["dialect"], "chat_completions");
    assert_eq!(
        ev[1].data["attempts"][0]["deployment_id"],
        "dep_ollamanomic"
    );
    assert_eq!(
        ev[2].data["outcome"]["error_category"],
        "unsupported_feature"
    );
}

#[tokio::test]
async fn vectors_of_another_length_are_refused_without_fallback() {
    let (state, sink) = node_with(&fake_ollama().await, with_embeddings).await;
    let (status, _, out) = embed(
        &state,
        json!({"model": "embed-local", "input": "x", "dimensions": 3}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(out["error"]["code"], "unsupported_feature");
    assert_eq!(out["error"]["param"], "dimensions");
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["attempts"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn embedding_payloads_keep_no_vectors() {
    let snapshot = snapshot_with(&fake_ollama().await, |doc| {
        with_embeddings(doc);
        doc["keys"][0]["logging"] =
            json!({"mode": "full", "sample_percent": 0, "retention_days": 7, "redaction": false});
    })
    .await;
    let payload_sink = Arc::new(MemorySink::default());
    let metering = Metering::start(
        "/gateway/test".into(),
        vec![Arc::new(MemorySink::default())],
    )
    .with_payloads(capture::Payloads::start(
        "/gateway/test".into(),
        payload_sink.clone(),
    ));
    let state = Arc::new(AppState::new(
        Some(Runtime::new(snapshot, Some(&node_key())).unwrap()),
        metering,
    ));
    let request = case12("embeddings.request.json");
    let (status, _, sent) = call_at(
        &state,
        "/v1/embeddings",
        request.to_string(),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let got = events(&payload_sink, 1).await;
    let data = &got[0].data;
    assert_eq!(data["dialect"], "embeddings");
    assert_eq!(data["request"]["content"], request);
    assert_eq!(
        data["response"],
        json!({
            "encoding": "json",
            "content": {
                "object": "list",
                "data": [
                    {"object": "embedding", "index": 0, "dimensions": 4},
                    {"object": "embedding", "index": 1, "dimensions": 4},
                ],
                "model": "embed-local",
                "usage": {"prompt_tokens": 17, "total_tokens": 17},
            },
            "size_bytes": sent.len(),
            "truncated": false,
            "omitted": ["vectors"],
        })
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/payload.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(&got[0]).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&doc));
}

#[tokio::test]
async fn access_policies_see_the_embeddings_dialect() {
    let (state, _) = node_with(&fake_ollama().await, |doc| {
        with_embeddings(doc);
        doc["policies"][0]["source"] = json!(
            "forbid (principal, action, resource) when { context.dialect == \"embeddings\" && !context.tools && !context.images };"
        );
    })
    .await;
    let (status, _, out) = embed(&state, json!({"model": "embed-local", "input": "x"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{out}");
    let (status, _, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
}

// --- Console chat (ADR-0036) ---------------------------------------------------------

/// Origin and issuer of the 0.8 example snapshot.
const CONSOLE: &str = "http://localhost:5173";

/// A chat token signed with the fixture key of the reference implementation (derived from
/// a public string: not a secret), valid now unless `edit` changes the claims.
fn chat_token(edit: impl FnOnce(&mut lgw_config::chat_token::Claims)) -> String {
    use sha2::Digest;
    let seed: [u8; 32] = sha2::Sha256::digest(b"lgw-chat-token-fixture-not-a-secret-0001").into();
    let now = unix_now_i64();
    let mut claims = lgw_config::chat_token::Claims {
        iss: CONSOLE.into(),
        aud: lgw_config::chat_token::AUDIENCE.into(),
        sub: "usr_michele0001".into(),
        org: "org_default01".into(),
        prj: "prj_default01".into(),
        iat: now,
        exp: now + 900,
        jti: "ctk_test00001".into(),
    };
    edit(&mut claims);
    lgw_config::chat_token::sign(
        &claims,
        "csk_fixture0001",
        &ed25519_dalek::SigningKey::from_bytes(&seed),
    )
}

async fn get_with(
    state: &Arc<AppState>,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::get(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app(state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    (
        parts.status,
        parts.headers,
        String::from_utf8(bytes.to_vec()).unwrap(),
    )
}

#[tokio::test]
async fn models_carry_the_capabilities_of_the_route() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, body) = get_with(&state, "/v1/models", &[("x-api-key", KEY)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let model = |name: &str| {
        v["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == name)
            .unwrap()["gateway"]
            .clone()
    };
    // One Anthropic target: everything it has.
    assert_eq!(
        model("claude-fast"),
        json!({"chat": true, "embeddings": false, "vision": true, "documents": true,
            "reasoning": true, "tools": true, "max_output_tokens": 64000})
    );
    // Ollama first, Anthropic as fallback: only what both have, and no output limit
    // because Ollama declares none.
    assert_eq!(
        model("local-chat"),
        json!({"chat": true, "embeddings": false, "vision": false, "documents": false,
            "reasoning": true, "tools": true})
    );
    let validator = jsonschema::validator_for(&model_gateway_info_schema()).unwrap();
    for m in v["data"].as_array().unwrap() {
        assert!(validator.is_valid(&m["gateway"]), "{m}");
    }
}

/// `ModelGatewayInfo` of spec/openapi/inference.yaml, kept here as JSON: the test fails if
/// the node sends a field the contract does not name or misses a required one.
fn model_gateway_info_schema() -> Value {
    json!({
        "type": "object",
        "required": ["chat", "embeddings", "vision", "documents", "reasoning", "tools"],
        "properties": {
            "chat": {"type": "boolean"}, "embeddings": {"type": "boolean"},
            "vision": {"type": "boolean"}, "documents": {"type": "boolean"},
            "reasoning": {"type": "boolean"}, "tools": {"type": "boolean"},
            "context_window": {"type": "integer", "minimum": 1},
            "max_output_tokens": {"type": "integer", "minimum": 1}
        },
        "additionalProperties": false
    })
}

#[tokio::test]
async fn a_chat_token_works_where_the_chat_needs_it_and_nowhere_else() {
    let (state, sink) = node(&fake_ollama().await).await;
    let token = chat_token(|_| {});
    let bearer = format!("Bearer {token}");

    let (status, _, body) = get_with(&state, "/v1/models", &[("authorization", &bearer)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["data"].as_array().unwrap().len(),
        3,
        "every model of the project"
    );

    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        local_body(false, false),
        Some(&token),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["tenant"]["user_id"], "usr_michele0001");
    assert_eq!(ev[0].data["tenant"]["api_key_id"], "cht_michele0001");
    assert_eq!(ev[0].data["tenant"]["project_id"], "prj_default01");

    // Not on the other endpoints, and not as x-api-key: the same 401 as a wrong key.
    for uri in ["/v1/messages/count_tokens", "/v1/chat/completions"] {
        let (status, _, body) = call_at(
            &state,
            uri,
            local_body(false, false),
            Some(&token),
            CLAUDE_CODE,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}: {body}");
    }
    let (status, _, _) = get_with(&state, "/v1/models", &[("x-api-key", &token)]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = get_with(
        &state,
        "/v1/models/local-chat",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn refused_chat_tokens_look_like_a_wrong_key() {
    let (state, _) = node(&fake_ollama().await).await;
    let (_, _, wrong_key) = get_with(
        &state,
        "/v1/models",
        &[("authorization", "Bearer lgw_not_a_key")],
    )
    .await;
    let expired = chat_token(|c| {
        c.iat -= 2000;
        c.exp -= 2000;
    });
    let other_org = chat_token(|c| {
        c.org = "org_nochat001".into();
        c.prj = "prj_nochat001".into();
    });
    let foreign_project = chat_token(|c| c.prj = "prj_nochat001".into());
    for token in [expired, other_org, foreign_project] {
        let (status, _, body) = get_with(
            &state,
            "/v1/models",
            &[("authorization", &format!("Bearer {token}"))],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, wrong_key);
    }
}

#[tokio::test]
async fn cors_answers_only_the_console_and_only_for_the_chat() {
    let (state, _) = node(&fake_ollama().await).await;
    let preflight = |origin: &'static str, uri: &'static str| {
        let state = state.clone();
        async move {
            let resp = app(state)
                .oneshot(
                    Request::options(uri)
                        .header("origin", origin)
                        .header("access-control-request-method", "POST")
                        .header(
                            "access-control-request-headers",
                            "authorization, content-type",
                        )
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            (resp.status(), resp.headers().clone())
        }
    };
    let (status, h) = preflight(CONSOLE, "/v1/messages").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(h["access-control-allow-origin"], CONSOLE);
    assert_eq!(h["access-control-allow-methods"], "GET, POST");
    assert_eq!(h["access-control-max-age"], "600");
    let allowed = h["access-control-allow-headers"].to_str().unwrap();
    assert!(allowed.contains("authorization"), "{allowed}");
    assert!(allowed.contains(CONSTRAINTS), "{allowed}");
    assert!(!h.contains_key("access-control-allow-credentials"));

    let (_, h) = preflight("https://evil.example", "/v1/messages").await;
    assert!(!h.contains_key("access-control-allow-origin"));
    let (_, h) = preflight(CONSOLE, "/v1/chat/completions").await;
    assert!(!h.contains_key("access-control-allow-origin"));

    let (status, h, _) = get_with(
        &state,
        "/v1/models",
        &[("origin", CONSOLE), ("x-api-key", KEY)],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["access-control-allow-origin"], CONSOLE);
    let exposed = h["access-control-expose-headers"].to_str().unwrap();
    assert!(exposed.contains("x-gateway-request-id"), "{exposed}");
    assert!(exposed.contains(RECEIPT), "{exposed}");
    assert_eq!(h["vary"], "origin");
    // Errors too, or the console could not read why it was refused.
    let (status, h, _) = get_with(&state, "/v1/models", &[("origin", CONSOLE)]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(h["access-control-allow-origin"], CONSOLE);

    // Without the chat settings, no CORS at all.
    let (state, _) = node_with(&fake_ollama().await, |doc| {
        doc["installation"].as_object_mut().unwrap().remove("chat");
    })
    .await;
    let (_, h, _) = get_with(
        &state,
        "/v1/models",
        &[("origin", CONSOLE), ("x-api-key", KEY)],
    )
    .await;
    assert!(!h.contains_key("access-control-allow-origin"));
}

#[tokio::test]
async fn bodies_over_32_mib_get_413_in_the_dialect() {
    let (state, _) = node(&fake_ollama().await).await;
    let huge = format!(
        "{{\"model\": \"local-chat\", \"padding\": \"{}\"}}",
        "a".repeat(browser::MAX_BODY_BYTES)
    );
    let (status, headers, body) =
        call_at(&state, "/v1/messages", huge.clone(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(headers.contains_key(REQUEST_ID_HEADER));
    assert_eq!(headers["request-id"], headers[REQUEST_ID_HEADER]);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["type"], "error");
    assert_eq!(v["error"]["type"], "request_too_large");

    let (status, headers, body) =
        call_at(&state, "/v1/chat/completions", huge, Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // `request-id` belongs to the Anthropic dialect only.
    assert!(!headers.contains_key("request-id"));
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "request_too_large");
    assert_eq!(v["error"]["type"], "invalid_request_error");

    // Above Axum's old 2 MB default and under the limit: it reaches the handler.
    let mut big: Value = serde_json::from_str(&local_body(false, false)).unwrap();
    big["messages"][0]["content"] = json!("a".repeat(20 * 1024 * 1024));
    let (status, _, body) = call_at(
        &state,
        "/v1/messages",
        big.to_string(),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", &body[..body.len().min(300)]);
}

// Request constraints (ADR-0054, docs/spec/inference-api.md#vincoli-della-richiesta).

const CONSTRAINTS: &str = "x-gateway-constraints";

/// Claude Code's headers plus the constraints.
fn claude_code_with(constraints: &'static str) -> Vec<(&'static str, &'static str)> {
    CLAUDE_CODE
        .iter()
        .copied()
        .chain([(CONSTRAINTS, constraints)])
        .collect()
}

async fn chat_with(
    state: &Arc<AppState>,
    body: Value,
    constraints: &str,
) -> (StatusCode, HeaderMap, String) {
    call_at(
        state,
        "/v1/chat/completions",
        body.to_string(),
        Some(KEY),
        &[(CONSTRAINTS, constraints)],
    )
    .await
}

fn attempted(ev: &CloudEvent) -> Vec<String> {
    ev.data["attempts"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| t["deployment_id"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// `local` keeps the request in house: with Ollama down there is no fallback to Anthropic.
#[tokio::test]
async fn the_local_constraint_never_falls_back_out_of_the_house() {
    let (state, sink) = node("http://127.0.0.1:9").await;
    let (status, _, body) = chat_with(&state, chat("local-chat", false), "local").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let ev = events(&sink, 1).await;
    assert_eq!(attempted(&ev[0]), ["dep_ollamanimble"]);
}

/// `families` removes the other families, and `fallback=?0` leaves one attempt.
#[tokio::test]
async fn families_and_fallback_shape_the_plan() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, body) =
        chat_with(&state, chat("local-chat", false), "families=(anthropic)").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"), "{body}");

    let (down, sink) = node("http://127.0.0.1:9").await;
    let (status, _, body) = chat_with(&down, chat("local-chat", false), "fallback=?0").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let ev = events(&sink, 1).await;
    assert_eq!(attempted(&ev[0]), ["dep_ollamanimble"]);
}

/// Constraints that remove every destination answer 400 `constraints_unsatisfiable` in
/// every dialect, without calling a provider and without naming the deployments.
#[tokio::test]
async fn unsatisfiable_constraints_answer_400_in_every_dialect() {
    let (state, sink) = node_with(&fake_ollama().await, with_embeddings).await;
    let (status, _, body) = chat_with(&state, chat("claude-fast", false), "local").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "constraints_unsatisfiable");
    assert_eq!(v["error"]["type"], "invalid_request_error");
    assert_eq!(v["error"]["param"], CONSTRAINTS);
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("local ne toglie 1"), "{message}");
    assert!(
        !message.contains("dep_"),
        "deployments stay hidden: {message}"
    );
    let ev = events(&sink, 1).await;
    assert!(attempted(&ev[0]).is_empty());
    assert_eq!(ev[0].data["outcome"]["status"], "error");

    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("Ciao", false),
        Some(KEY),
        &claude_code_with("local"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["type"], "invalid_request_error");
    assert_eq!(v["error"]["code"], "constraints_unsatisfiable");
    assert_eq!(headers["x-should-retry"], "false");

    for (uri, body) in [
        ("/v1/responses", codex_body("codex-fast", false)),
        ("/v1/messages/count_tokens", claude_code_body("Ciao", false)),
        (
            "/v1/embeddings",
            json!({"model": "embed-local", "input": "Ciao"}).to_string(),
        ),
    ] {
        let (status, _, out) = call_at(
            &state,
            uri,
            body,
            Some(KEY),
            &[(CONSTRAINTS, "families=(xai)")],
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["error"]["code"], "constraints_unsatisfiable", "{uri}");
    }
}

/// A header that cannot be read answers 400 `constraints_invalid` with the reason, after
/// the body errors and before routing: no usage event.
#[tokio::test]
async fn unreadable_constraints_answer_constraints_invalid() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, _, body) = chat_with(&state, chat("local-chat", false), "local, local=?0").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "constraints_invalid");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("duplicate_key"), "{message}");

    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("Ciao", false),
        Some(KEY),
        &claude_code_with("mode=fast"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], "constraints_invalid");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown_mode")
    );
    assert_eq!(headers["x-should-retry"], "false");

    let (status, _, body) = call_at(
        &state,
        "/v1/chat/completions",
        "{".into(),
        Some(KEY),
        &[(CONSTRAINTS, "")],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        !body.contains("constraints_invalid"),
        "the body comes first: {body}"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(sink.0.lock().unwrap().is_empty(), "refused before the plan");
}

/// `mode=native` keeps the destinations that speak the client's dialect: Messages reach
/// Anthropic unchanged and never Ollama; Chat Completions reach Ollama and never Anthropic.
#[tokio::test]
async fn native_mode_keeps_the_destinations_of_the_clients_dialect() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, headers, body) = call_at(
        &state,
        "/v1/messages",
        local_body(false, false),
        Some(KEY),
        &claude_code_with("mode=native"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Da Claude"), "{body}");
    assert!(!headers.contains_key(TRANSLATED_HEADER));

    let (down, sink) = node("http://127.0.0.1:9").await;
    let (status, _, body) = chat_with(&down, chat("local-chat", false), "mode=native").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    let ev = events(&sink, 1).await;
    assert_eq!(attempted(&ev[0]), ["dep_ollamanimble"]);
}

/// `mode=strict` removes the destinations where the request would get a warning:
/// Anthropic drops `seed`, Ollama takes it.
#[tokio::test]
async fn strict_mode_removes_the_destinations_that_would_warn() {
    let mut body = chat("local-chat", false);
    body["seed"] = json!(7);
    let (state, _) = node(&fake_ollama().await).await;
    let (status, _, out) =
        chat_with(&state, body.clone(), "families=(anthropic), mode=strict").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "constraints_unsatisfiable");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("families ne toglie 1"), "{message}");
    assert!(message.contains("strict ne toglie 1"), "{message}");
    assert!(
        message.contains("parameter_dropped:generation.seed"),
        "{message}"
    );

    let (status, _, out) = chat_with(&state, body.clone(), "mode=strict").await;
    assert_eq!(status, StatusCode::OK, "{out}");

    // Without strict Anthropic would answer with the warning; with it, no fallback.
    let (down, sink) = node("http://127.0.0.1:9").await;
    let (status, _, out) = chat_with(&down, body, "mode=strict").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{out}");
    let ev = events(&sink, 1).await;
    assert_eq!(attempted(&ev[0]), ["dep_ollamanimble"]);
}

// The receipt (ADR-0054, docs/spec/inference-api.md#ricevuta).

const RECEIPT: &str = "x-gateway-receipt";

/// The receipt as key and value, as written.
fn receipt(h: &HeaderMap) -> std::collections::BTreeMap<String, String> {
    let value = h
        .get(RECEIPT)
        .unwrap_or_else(|| panic!("no receipt in {h:?}"))
        .to_str()
        .unwrap();
    value
        .split(", ")
        .map(|member| {
            let (k, v) = member.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect()
}

fn config_version(state: &Arc<AppState>) -> String {
    state.current().unwrap().snapshot.version().to_string()
}

/// A successful answer says how many destinations saw the prompt, whether all were in
/// house and whether the answer is a translation; after a fallback, all of them count.
#[tokio::test]
async fn the_receipt_follows_the_attempts() {
    let (state, sink) = node(&fake_ollama().await).await;
    for stream in [false, true] {
        let (status, h, body) = call(&state, chat("local-chat", stream), Some(KEY)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let r = receipt(&h);
        assert_eq!(r["attempts"], "1");
        assert_eq!(r["local"], "?1");
        assert_eq!(r["translated"], "?0");
        assert_eq!(r["mode"], "compatible");
        assert_eq!(r["warnings"], "()");
        assert_eq!(r["config"], config_version(&state));
        assert!(!r.contains_key("deployment"), "not disclosed");
    }
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["attempts"][0]["local"], true);
    assert!(ev[0].data.get("constraints").is_none());

    // Ollama down: Anthropic answers, outside the house and in another dialect.
    let disclose =
        |doc: &mut Value| doc["organizations"][0]["disclose_deployment_header"] = json!(true);
    let (down, sink) = node_with("http://127.0.0.1:9", disclose).await;
    let (status, h, body) = call(&down, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let r = receipt(&h);
    assert_eq!(r["attempts"], "2");
    assert_eq!(r["local"], "?0");
    assert_eq!(r["translated"], "?1");
    assert_eq!(r["deployment"], "\"dep_claudehaiku\"");
    let ev = events(&sink, 1).await;
    let local: Vec<&Value> = ev[0].data["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["local"])
        .collect();
    assert_eq!(local, [&json!(true), &json!(false)]);
}

/// Messages forwarded unchanged are not a translation; Messages served by Ollama are, in
/// house. Responses and embeddings carry the receipt too.
#[tokio::test]
async fn every_dialect_carries_the_receipt() {
    let (state, _) = node_with(&fake_ollama().await, with_embeddings).await;
    let (status, h, body) = call_at(
        &state,
        "/v1/messages",
        claude_code_body("Ciao", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let r = receipt(&h);
    assert_eq!(
        (r["local"].as_str(), r["translated"].as_str()),
        ("?0", "?0")
    );

    let (status, h, body) = call_at(
        &state,
        "/v1/messages",
        local_body(true, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let r = receipt(&h);
    assert_eq!(
        (r["local"].as_str(), r["translated"].as_str()),
        ("?1", "?1")
    );

    let (status, h, body) = call_at(
        &state,
        "/v1/responses",
        codex_body("codex-fast", false),
        Some(KEY),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(receipt(&h)["translated"], "?0");

    let (status, h, _) = embed(&state, json!({"model": "embed-local", "input": "Ciao"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt(&h)["local"], "?1");

    // count_tokens: an estimate reaches no provider, a forwarded count does.
    let (_, h, _) = call_at(
        &state,
        "/v1/messages/count_tokens",
        local_body(false, false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(
        (
            receipt(&h)["attempts"].as_str(),
            receipt(&h)["local"].as_str()
        ),
        ("0", "?1")
    );
    let (_, h, _) = call_at(
        &state,
        "/v1/messages/count_tokens",
        claude_code_body("Ciao", false),
        Some(KEY),
        CLAUDE_CODE,
    )
    .await;
    assert_eq!(receipt(&h)["attempts"], "1");
}

/// The warnings born on the request are in the receipt as `code:field`, and in the usage
/// event with the constraints; the event stays valid against its schema.
#[tokio::test]
async fn the_receipt_and_the_event_carry_the_warnings() {
    let (state, sink) = node(&fake_ollama().await).await;
    let mut body = chat("claude-fast", false);
    body["seed"] = json!(7);
    let (status, h, out) = chat_with(&state, body, "fallback").await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let r = receipt(&h);
    assert_eq!(r["warnings"], r#"("parameter_dropped:generation.seed")"#);
    assert_eq!(r["translated"], "?1");

    let ev = events(&sink, 1).await;
    let data = &ev[0].data;
    assert_eq!(
        data["constraints"],
        json!({"local": false, "fallback": true, "mode": "compatible"})
    );
    assert_eq!(
        data["warnings"],
        json!([{"code": "parameter_dropped", "field": "generation.seed"}])
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(&ev[0]).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// A warning per turn of a long conversation is one pair: the field loses its indices, so
/// the receipt stays short whatever the request carries (docs/security.md).
#[tokio::test]
async fn warnings_are_counted_once_without_indices() {
    let (state, sink) = node(&fake_ollama().await).await;
    let mut body: Value = serde_json::from_str(&codex_body("local-chat", false)).unwrap();
    let input = body["input"].as_array_mut().unwrap();
    for i in 0..500 {
        input.push(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Ancora"}]}));
        input.push(json!({"type": "reasoning", "id": format!("rs_x{i}"), "summary": [], "encrypted_content": "gAAAAABo..."}));
    }
    input.push(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Fine"}]}));
    let tools = body["tools"].as_array_mut().unwrap();
    for _ in 0..200 {
        tools.push(json!({"type": "web_search"}));
    }
    let (status, h, out) = call_at(&state, "/v1/responses", body.to_string(), Some(KEY), &[]).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let raw = h[RECEIPT].to_str().unwrap();
    assert!(raw.len() < 512, "{raw}");
    assert!(!raw.contains("warnings_omitted"), "{raw}");
    let r = receipt(&h);
    assert_eq!(
        r["warnings"],
        r#"("feature_approximated:tools[]" "hosted_tool_removed:tools[]" "opaque_reasoning_dropped:messages[].content[]")"#
    );

    let ev = events(&sink, 1).await;
    assert_eq!(
        ev[0].data["warnings"],
        json!([
            {"code": "feature_approximated", "field": "tools[]"},
            {"code": "hosted_tool_removed", "field": "tools[]"},
            {"code": "opaque_reasoning_dropped", "field": "messages[].content[]"}
        ])
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(&ev[0]).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// The errors after the plan carry the receipt, those before do not.
#[tokio::test]
async fn errors_carry_the_receipt_only_after_the_plan() {
    let (state, _) = node(&fake_ollama().await).await;
    let (status, h, _) = chat_with(&state, chat("claude-fast", false), "local").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let r = receipt(&h);
    assert_eq!((r["attempts"].as_str(), r["local"].as_str()), ("0", "?1"));
    assert_eq!(r["mode"], "compatible");

    let (status, h, _) = chat_with(&state, chat("local-chat", false), "mode=fast").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        !h.contains_key(RECEIPT),
        "the constraints header comes first"
    );
    let (status, h, _) = call(&state, json!({"model": 1}), Some(KEY)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!h.contains_key(RECEIPT), "the body comes first");

    // A provider failure after the plan: one attempt, in house, refused.
    let (down, _) = node("http://127.0.0.1:9").await;
    let (status, h, _) = chat_with(&down, chat("local-chat", false), "local, mode=strict").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let r = receipt(&h);
    assert_eq!((r["attempts"].as_str(), r["local"].as_str()), ("1", "?1"));
    assert_eq!(r["mode"], "strict");
}

const DRY_RUN: &str = "x-gateway-dry-run";

/// The plan of a dry run, valid against `spec/schemas/plan/0.1`.
fn plan(status: StatusCode, out: &str) -> Value {
    assert_eq!(status, StatusCode::OK, "{out}");
    let v: Value = serde_json::from_str(out).unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/plan/0.1/plan.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&v).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?} in {v}");
    v
}

/// The default organization names its deployments in the receipt and in the plan.
fn disclosed(doc: &mut Value) {
    doc["organizations"][0]["disclose_deployment_header"] = json!(true);
}

async fn dry_run(
    state: &Arc<AppState>,
    uri: &str,
    body: String,
    constraints: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut extra = vec![(DRY_RUN, "?1")];
    extra.extend(constraints.map(|c| (CONSTRAINTS, c)));
    call_at(state, uri, body, Some(KEY), &extra).await
}

/// Every dialect answers a dry run with the same plan document, and nothing is called:
/// Ollama is down, yet the answer is the plan, with no usage event.
#[tokio::test]
async fn a_dry_run_answers_with_the_plan_in_every_dialect() {
    let (state, sink) = node("http://127.0.0.1:9").await;
    let messages = json!({"model": "local-chat", "max_tokens": 10, "messages": [{"role": "user", "content": "Ciao"}]}).to_string();
    for (uri, body, dialect, translated) in [
        (
            "/v1/chat/completions",
            chat("local-chat", false).to_string(),
            "chat_completions",
            [false, true],
        ),
        (
            "/v1/chat/completions",
            chat("local-chat", true).to_string(),
            "chat_completions",
            [false, true],
        ),
        ("/v1/messages", messages.clone(), "messages", [true, false]),
        (
            "/v1/messages/count_tokens",
            messages,
            "messages",
            [true, false],
        ),
        (
            "/v1/responses",
            codex_body("local-chat", true),
            "responses",
            [true, true],
        ),
    ] {
        let (status, h, out) = dry_run(&state, uri, body, None).await;
        let p = plan(status, &out);
        assert_eq!(p["dialect"], dialect, "{uri}");
        assert_eq!(p["model"], "local-chat");
        assert_eq!(p["strategy"], "priority");
        assert_eq!(p["max_attempts"], 2);
        assert_eq!(p["mode"], "compatible");
        assert!(p.get("constraints").is_none(), "no constraints header");
        assert_eq!(p["error"], Value::Null);
        assert_eq!(p["config_version"].to_string(), config_version(&state));
        assert_eq!(p["request_id"], h[REQUEST_ID_HEADER].to_str().unwrap());
        let d = p["destinations"].as_array().unwrap();
        assert_eq!(d.len(), 2, "{uri}");
        for (i, dest) in d.iter().enumerate() {
            assert_eq!(dest["position"], i + 1);
            assert_eq!(dest["attempt"], i + 1);
            assert_eq!(dest["translated"], translated[i], "{uri} {i}");
            assert!(
                dest.get("deployment_id").is_none(),
                "the organization does not disclose its deployments"
            );
        }
        assert_eq!(
            (d[0]["local"].clone(), d[1]["local"].clone()),
            (json!(true), json!(false))
        );
        let r = receipt(&h);
        assert_eq!(r["attempts"], "0", "{uri}");
        assert!(!r.contains_key("deployment"));
    }
    // Codex's reasoning and custom tool lose something towards Ollama.
    let (_, _, out) = dry_run(
        &state,
        "/v1/responses",
        codex_body("local-chat", false),
        None,
    )
    .await;
    let p: Value = serde_json::from_str(&out).unwrap();
    assert!(
        !p["destinations"][0]["warnings"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{p}"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        sink.0.lock().unwrap().is_empty(),
        "a dry run makes no usage event"
    );
    // `?0` is a real request: Ollama is down and Anthropic answers.
    let (status, h, out) = call_at(
        &state,
        "/v1/chat/completions",
        chat("local-chat", false).to_string(),
        Some(KEY),
        &[(DRY_RUN, "?0")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(receipt(&h)["attempts"], "2");
}

/// Each destination left out says which step took it away.
#[tokio::test]
async fn the_plan_says_why_each_destination_is_out() {
    let (state, _) = node_with("http://127.0.0.1:9", disclosed).await;
    let uri = "/v1/chat/completions";
    let body = chat("local-chat", false).to_string();

    let (status, h, out) = dry_run(&state, uri, body.clone(), Some("local")).await;
    let p = plan(status, &out);
    assert_eq!(
        p["constraints"],
        json!({"local": true, "fallback": true, "mode": "compatible"})
    );
    let d = &p["destinations"];
    assert_eq!(d[0]["deployment_id"], "dep_ollamanimble");
    assert_eq!(d[0]["provider_family"], "ollama");
    assert_eq!(
        (d[0]["planned"].clone(), d[0]["attempt"].clone()),
        (json!(true), json!(1))
    );
    assert_eq!(d[0]["warnings"], json!([]));
    assert_eq!(d[1]["deployment_id"], "dep_claudehaiku");
    assert_eq!(d[1]["provider_family"], "anthropic");
    assert_eq!(d[1]["planned"], false);
    assert_eq!(d[1]["removed_by"], json!({"reason": "local"}));
    assert!(d[1].get("attempt").is_none());
    let r = receipt(&h);
    assert_eq!((r["attempts"].as_str(), r["local"].as_str()), ("0", "?1"));

    let (status, _, out) = dry_run(&state, uri, body.clone(), Some("fallback=?0")).await;
    let p = plan(status, &out);
    assert_eq!(
        p["destinations"][1]["removed_by"],
        json!({"reason": "fallback"})
    );

    // strict: Anthropic would drop the seed.
    let mut seeded = chat("local-chat", false);
    seeded["seed"] = json!(7);
    let (status, _, out) = dry_run(&state, uri, seeded.to_string(), Some("mode=strict")).await;
    let p = plan(status, &out);
    assert_eq!(p["mode"], "strict");
    assert_eq!(p["destinations"][0]["attempt"], 1);
    assert_eq!(
        p["destinations"][1]["removed_by"],
        json!({"reason": "strict", "warnings": [{"code": "parameter_dropped", "field": "generation.seed"}]})
    );
    // In compatible mode the same warning is on the planned destination.
    let (status, _, out) = dry_run(&state, uri, seeded.to_string(), None).await;
    let p = plan(status, &out);
    assert_eq!(
        p["destinations"][1]["warnings"],
        json!([{"code": "parameter_dropped", "field": "generation.seed"}])
    );
    assert_eq!(p["destinations"][1]["translated"], true);

    // Nothing left: the plan carries the error the real request would get, as a 200.
    let (status, _, out) = dry_run(
        &state,
        uri,
        seeded.to_string(),
        Some("families=(anthropic), mode=strict"),
    )
    .await;
    let p = plan(status, &out);
    assert_eq!(p["error"]["code"], "constraints_unsatisfiable");
    let reasons: Vec<&Value> = p["destinations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["removed_by"]["reason"])
        .collect();
    assert_eq!(reasons, [&json!("families"), &json!("strict")]);
    let (status, _, real) = chat_with(&state, seeded, "families=(anthropic), mode=strict").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let real: Value = serde_json::from_str(&real).unwrap();
    assert_eq!(p["error"]["message"], real["error"]["message"]);

    // One attempt allowed: the second destination is beyond max_attempts.
    let (state, _) = node_with("http://127.0.0.1:9", |doc| {
        disclosed(doc);
        let local = doc["models"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|m| m["name"] == "local-chat")
            .unwrap();
        local["route"]["max_attempts"] = json!(1);
    })
    .await;
    let (status, _, out) = dry_run(&state, uri, body, None).await;
    let p = plan(status, &out);
    assert_eq!(
        p["destinations"][1]["removed_by"],
        json!({"reason": "max_attempts"})
    );
}

/// Policies, capabilities and vector spaces show up in the plan too.
#[tokio::test]
async fn the_plan_names_policies_capabilities_and_vector_spaces() {
    let (state, sink) = node_with("http://127.0.0.1:9", |doc| {
        only_local(doc);
        with_embeddings(doc);
        disclosed(doc);
    })
    .await;
    let (status, _, out) = dry_run(
        &state,
        "/v1/chat/completions",
        chat("claude-fast", false).to_string(),
        None,
    )
    .await;
    let p = plan(status, &out);
    assert_eq!(p["error"]["code"], "permission_denied");
    assert_eq!(
        p["destinations"][0]["removed_by"],
        json!({"reason": "policy", "policy_ids": ["pol_onlylocal01"]})
    );

    // local-chat starts with an embedding deployment, and Anthropic is not local.
    let (status, _, out) = dry_run(
        &state,
        "/v1/chat/completions",
        chat("local-chat", false).to_string(),
        None,
    )
    .await;
    let p = plan(status, &out);
    let d = &p["destinations"];
    assert_eq!(d[0]["deployment_id"], "dep_ollamanomic");
    assert_eq!(
        d[0]["removed_by"],
        json!({"reason": "capability", "capabilities": ["chat"]})
    );
    assert_eq!(d[1]["attempt"], 1);
    assert_eq!(
        d[2]["removed_by"],
        json!({"reason": "policy", "policy_ids": ["pol_onlylocal01"]})
    );

    // all-minilm lives in another vector space than nomic, the first of the route.
    let embed = json!({"model": "embed-local", "input": "Ciao"}).to_string();
    let (status, h, out) = dry_run(&state, "/v1/embeddings", embed, None).await;
    let p = plan(status, &out);
    assert_eq!(p["dialect"], "embeddings");
    let d = &p["destinations"];
    assert_eq!(d[0]["deployment_id"], "dep_ollamanomic");
    assert_eq!(d[0]["attempt"], 1);
    assert_eq!(d[1]["deployment_id"], "dep_ollamaminilm");
    assert_eq!(d[1]["removed_by"], json!({"reason": "vector_space"}));
    assert_eq!(receipt(&h)["attempts"], "0");

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(sink.0.lock().unwrap().is_empty());
}

/// A deployment that loses tools in streaming (snapshot 0.10, ADR-0056) leaves the route
/// of a streaming request with tools, and only of that one.
#[tokio::test]
async fn tools_in_a_stream_need_streaming_tools() {
    let (state, _sink) = node_with("http://127.0.0.1:9", |doc| {
        disclosed(doc);
        doc["deployments"][1]["capabilities"]["streaming_tools"] = json!(false);
    })
    .await;
    let with_tools = |stream: bool| {
        let mut body = chat("local-chat", stream);
        body["tools"] = json!([{"type": "function", "function": {"name": "record_number",
            "parameters": {"type": "object", "properties": {"n": {"type": "integer"}}}}}]);
        body.to_string()
    };
    let (status, _, out) = dry_run(&state, "/v1/chat/completions", with_tools(true), None).await;
    let d = &plan(status, &out)["destinations"];
    assert_eq!(d[0]["deployment_id"], "dep_ollamanimble");
    assert_eq!(
        d[0]["removed_by"],
        json!({"reason": "capability", "capabilities": ["streaming_tools"]})
    );
    assert_eq!(d[1]["attempt"], 1);

    for body in [with_tools(false), chat("local-chat", true).to_string()] {
        let (status, _, out) = dry_run(&state, "/v1/chat/completions", body, None).await;
        let d = &plan(status, &out)["destinations"];
        assert_eq!(d[0]["deployment_id"], "dep_ollamanimble");
        assert_eq!(d[0]["attempt"], 1, "{out}");
    }
}

/// The errors before the plan are those of the real request.
#[tokio::test]
async fn a_dry_run_is_refused_like_the_real_request() {
    let (state, sink) = node("http://127.0.0.1:9").await;
    let (status, _, out) = call_at(
        &state,
        "/v1/chat/completions",
        chat("local-chat", false).to_string(),
        Some(KEY),
        &[(DRY_RUN, "true")],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(out.contains(DRY_RUN), "{out}");

    let mut n = chat("local-chat", false);
    n["n"] = json!(2);
    for (body, key) in [
        (chat("no-such-model", false), Some(KEY)),
        (chat("local-chat", false), None),
        (chat("local-chat", false), Some("lgw_wrong_key")),
        (json!({"model": 1}), Some(KEY)),
        (n, Some(KEY)),
    ] {
        let (real, real_h, real_out) =
            call_at(&state, "/v1/chat/completions", body.to_string(), key, &[]).await;
        let (dry, dry_h, dry_out) = call_at(
            &state,
            "/v1/chat/completions",
            body.to_string(),
            key,
            &[(DRY_RUN, "?1")],
        )
        .await;
        assert_ne!(real, StatusCode::OK, "{real_out}");
        assert_eq!(dry, real, "{body} {key:?}");
        let code = |out: &str| serde_json::from_str::<Value>(out).unwrap()["error"]["code"].clone();
        assert_eq!(code(&dry_out), code(&real_out));
        assert_eq!(
            dry_h.contains_key(RECEIPT),
            real_h.contains_key(RECEIPT),
            "{body}"
        );
    }
    // Only the real requests that got as far as the key made a usage event.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let real_events = sink.0.lock().unwrap().len();
    let (_, _, _) = call_at(
        &state,
        "/v1/chat/completions",
        chat("no-such-model", false).to_string(),
        Some(KEY),
        &[(DRY_RUN, "?1")],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(sink.0.lock().unwrap().len(), real_events);
}

/// A dry run with a plan counts in the rate limits, as the real request would; one with
/// no attempt, or on count_tokens, does not.
#[tokio::test]
async fn a_dry_run_counts_in_the_rate_limits() {
    let (state, _) = node_with("http://127.0.0.1:9", |doc| {
        doc["limits"][1]["rate_limits"] =
            json!([{"metric": "requests", "limit": 1, "window_seconds": 3600}]);
    })
    .await;
    let (status, _, out) = dry_run(
        &state,
        "/v1/chat/completions",
        chat("claude-fast", false).to_string(),
        Some("local"),
    )
    .await;
    assert_eq!(
        plan(status, &out)["error"]["code"],
        "constraints_unsatisfiable"
    );
    let messages = json!({"model": "local-chat", "max_tokens": 10, "messages": [{"role": "user", "content": "Ciao"}]}).to_string();
    let (status, _, out) = dry_run(&state, "/v1/messages/count_tokens", messages, None).await;
    plan(status, &out);

    let (status, _, out) = dry_run(
        &state,
        "/v1/chat/completions",
        chat("local-chat", false).to_string(),
        None,
    )
    .await;
    plan(status, &out);
    for dry in ["?0", "?1"] {
        let (status, h, out) = call_at(
            &state,
            "/v1/chat/completions",
            chat("local-chat", false).to_string(),
            Some(KEY),
            &[(DRY_RUN, dry)],
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{dry} {out}");
        assert!(h.contains_key(header::RETRY_AFTER));
        assert!(
            !h.contains_key(RECEIPT),
            "an admission refusal has no receipt"
        );
    }
}

/// A field the gateway does not understand is a warning wherever it is lost: always on
/// Chat Completions, only towards translated destinations on Messages and Responses.
#[tokio::test]
async fn unknown_fields_are_warnings_where_they_are_lost() {
    let (state, sink) = node_with(&fake_ollama().await, disclosed).await;
    let mut body = chat("local-chat", false);
    body["logit_bias"] = json!({});
    let (status, h, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        receipt(&h)["warnings"],
        r#"("parameter_dropped:logit_bias")"#
    );
    let ev = events(&sink, 1).await;
    assert_eq!(
        ev[0].data["warnings"],
        json!([{"code": "parameter_dropped", "field": "logit_bias"}])
    );

    // strict: Chat Completions has no faithful forwarding, so no destination is left.
    let (status, _, out) = chat_with(&state, body, "mode=strict").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "constraints_unsatisfiable");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("parameter_dropped:logit_bias"),
        "{message}"
    );

    // Messages: Anthropic receives the body as it is, Ollama loses the field.
    let messages =
        json!({"model": "local-chat", "max_tokens": 10, "context_management": {"edits": []},
        "messages": [{"role": "user", "content": "Ciao"}]})
        .to_string();
    let lost = json!([{"code": "parameter_dropped", "field": "context_management"}]);
    let (status, _, out) = dry_run(&state, "/v1/messages", messages.clone(), None).await;
    let d = plan(status, &out)["destinations"].clone();
    assert_eq!(d[0]["deployment_id"], "dep_ollamanimble");
    assert_eq!(d[0]["warnings"], lost);
    assert_eq!(d[1]["deployment_id"], "dep_claudehaiku");
    assert_eq!(d[1]["warnings"], json!([]));
    let (status, _, out) = dry_run(&state, "/v1/messages", messages, Some("mode=strict")).await;
    let d = plan(status, &out)["destinations"].clone();
    assert_eq!(
        d[0]["removed_by"],
        json!({"reason": "strict", "warnings": lost})
    );
    assert_eq!(d[1]["attempt"], 1);

    // Responses towards OpenAI in faithful mode: the field arrives, no warning.
    let mut codex: Value = serde_json::from_str(&codex_body("codex-fast", false)).unwrap();
    codex["service_hint"] = json!("x");
    let (status, _, out) = dry_run(
        &state,
        "/v1/responses",
        codex.to_string(),
        Some("mode=strict"),
    )
    .await;
    let d = plan(status, &out)["destinations"].clone();
    assert_eq!(d[0]["translated"], false);
    assert_eq!(d[0]["warnings"], json!([]));

    // Embeddings have no faithful forwarding either.
    let embed = json!({"model": "embed-local", "input": "Ciao", "truncate": true}).to_string();
    let (state, _) = node_with("http://127.0.0.1:9", with_embeddings).await;
    let (status, _, out) = dry_run(&state, "/v1/embeddings", embed, Some("mode=strict")).await;
    let p = plan(status, &out);
    assert_eq!(p["error"]["code"], "constraints_unsatisfiable");
    assert_eq!(
        p["destinations"][0]["removed_by"],
        json!({"reason": "strict", "warnings": [{"code": "parameter_dropped", "field": "truncate"}]})
    );
}

/// The forwarded fields of Chat Completions (docs/spec/inference-api.md#campi-inoltrati)
/// reach the destinations that take them, without a warning, and come back in the response
/// and in the stream; elsewhere they are warnings. The saved payload never keeps the
/// logprobs.
#[tokio::test]
async fn forwarded_fields_reach_the_destinations_that_take_them() {
    let ollama = fake_ollama().await;
    let snapshot = snapshot_with(&ollama, |doc| {
        disclosed(doc);
        doc["keys"][0]["logging"] =
            json!({"mode": "full", "sample_percent": 0, "retention_days": 7, "redaction": false});
    })
    .await;
    let payload_sink = Arc::new(MemorySink::default());
    let sink = Arc::new(MemorySink::default());
    let metering = Metering::start("/gateway/test".into(), vec![sink.clone()]).with_payloads(
        capture::Payloads::start("/gateway/test".into(), payload_sink.clone()),
    );
    let state = Arc::new(AppState::new(
        Some(Runtime::new(snapshot, Some(&node_key())).unwrap()),
        metering,
    ));
    let mut body = chat("local-chat", false);
    body["logprobs"] = json!(true);
    body["top_logprobs"] = json!(2);

    // Ollama has the capability `logprobs` in the example snapshot.
    let (status, h, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["choices"][0]["logprobs"], fake_logprobs());
    assert_eq!(receipt(&h)["warnings"], "()");
    let ev = events(&sink, 1).await;
    assert!(ev[0].data.get("warnings").is_none(), "{}", ev[0].data);

    body["stream"] = json!(true);
    let (status, _, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let chunks: Vec<Value> = out
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .filter_map(|d| serde_json::from_str(d).ok())
        .collect();
    let text = chunks
        .iter()
        .find(|c| c["choices"][0]["delta"]["content"] == "Ciao")
        .expect(&out);
    assert_eq!(text["choices"][0]["logprobs"], fake_logprobs());

    // Neither payload keeps them, and both say so.
    let saved = events(&payload_sink, 2).await;
    assert_eq!(saved.len(), 2);
    for p in &saved {
        let r = &p.data["response"];
        assert_eq!(r["omitted"], json!(["logprobs"]), "{r}");
        assert_eq!(r["encoding"], "json", "{r}");
        assert!(r["content"]["choices"][0].get("logprobs").is_none(), "{r}");
        assert_eq!(r["content"]["choices"][0]["message"]["content"], "Ciao");
        // The request is saved whole.
        assert_eq!(p.data["request"]["content"]["top_logprobs"], 2);
    }

    // strict: Ollama receives both fields and stays; Anthropic does not and goes.
    body["stream"] = json!(false);
    let dropped = json!([{"code": "parameter_dropped", "field": "logprobs"},
        {"code": "parameter_dropped", "field": "top_logprobs"}]);
    let (status, _, out) = dry_run(
        &state,
        "/v1/chat/completions",
        body.to_string(),
        Some("mode=strict"),
    )
    .await;
    let d = plan(status, &out)["destinations"].clone();
    assert_eq!(d[0]["deployment_id"], "dep_ollamanimble");
    assert_eq!(d[0]["warnings"], json!([]));
    assert_eq!(d[0]["attempt"], 1);
    assert_eq!(d[1]["deployment_id"], "dep_claudehaiku");
    assert_eq!(
        d[1]["removed_by"],
        json!({"reason": "strict", "warnings": dropped})
    );

    // Without the capability the body does not carry them: warnings, and no logprobs.
    let (state, _) = node_with(&ollama, |doc| {
        for dep in doc["deployments"].as_array_mut().unwrap() {
            dep["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("logprobs");
        }
    })
    .await;
    let (status, h, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        receipt(&h)["warnings"],
        r#"("parameter_dropped:logprobs" "parameter_dropped:top_logprobs")"#
    );
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(v["choices"][0].get("logprobs").is_none(), "{out}");

    // A wrong value is refused as for a known field.
    body["top_logprobs"] = json!(21);
    let (status, _, out) = call(&state, body, Some(KEY)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["code"], "invalid_request");
    assert_eq!(v["error"]["param"], "top_logprobs");
}

/// The client chooses the names of unknown fields: a thousand invented fields, and names
/// that are not plain identifiers, are 16 names and `*` in the receipt and in the event
/// (docs/security.md).
#[tokio::test]
async fn a_thousand_unknown_fields_are_sixteen_names_and_a_star() {
    let (state, sink) = node(&fake_ollama().await).await;
    let mut body = chat("local-chat", false);
    for i in 0..1000 {
        body[format!("f{i:04}")] = json!(1);
    }
    body["\"; drop=?1"] = json!(1);
    body["x".repeat(5000)] = json!(1);
    let (status, h, out) = call(&state, body, Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let raw = h[RECEIPT].to_str().unwrap();
    assert!(raw.len() < 600, "{raw}");
    assert!(!raw.contains("warnings_omitted"), "{raw}");
    assert!(!raw.contains("drop="), "{raw}");
    let r = receipt(&h);
    assert!(
        r["warnings"].starts_with(r#"("parameter_dropped:*" "parameter_dropped:f0000""#),
        "{raw}"
    );
    assert!(
        r["warnings"].ends_with(r#""parameter_dropped:f0015")"#),
        "{raw}"
    );

    let ev = events(&sink, 1).await;
    let warnings = ev[0].data["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 17);
    assert_eq!(
        warnings[0],
        json!({"code": "parameter_dropped", "field": "*"})
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(&ev[0]).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// A provider that counts the requests it receives: with `ok` it answers each with a short
/// chat completion, otherwise with a 503.
async fn counting(ok: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = seen.clone();
    let url = serve(Router::new().fallback(move || {
        let count = count.clone();
        async move {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if !ok {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            Json(json!({"id": "c1", "object": "chat.completion", "created": 1, "model": "m",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "Da casa"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}}))
            .into_response()
        }
    }))
    .await;
    (url, seen)
}

/// The exit criterion of phase 8.1 (docs/roadmap.md): on a mixed route, counted at the
/// providers, `local` and `strict` keep requests away from the remote one, and a dry run
/// reaches neither. Each case has its control, which shows the counters count.
#[tokio::test]
async fn constraints_keep_requests_away_from_the_remote_provider() {
    use std::sync::atomic::Ordering::SeqCst;
    // The remote provider is Anthropic, behind the Bifrost sidecar.
    let remote_at =
        |url: String| move |doc: &mut Value| doc["sidecars"]["bifrost"]["base_url"] = json!(url);

    // local: the local provider is down (the route falls back on connect errors), and the
    // remote one still receives nothing.
    let (remote_url, remote) = counting(false).await;
    let (state, _) = node_with("http://127.0.0.1:9", remote_at(remote_url)).await;
    let (status, h, _) = chat_with(&state, chat("local-chat", false), "local").await;
    assert_ne!(status, StatusCode::OK);
    let r = receipt(&h);
    assert_eq!((r["attempts"].as_str(), r["local"].as_str()), ("1", "?1"));
    assert_eq!(remote.load(SeqCst), 0);
    let (_, h, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(
        remote.load(SeqCst),
        1,
        "control: without local the request falls back"
    );
    assert_eq!(receipt(&h)["local"], "?0");

    // strict: the first deployment, Anthropic, would drop the seed, so the second answers.
    let (local_url, local) = counting(true).await;
    let (remote_url, remote) = counting(false).await;
    let remote_first = remote_at(remote_url);
    let (state, _) = node_with(&local_url, |doc| {
        remote_first(doc);
        let model = doc["models"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|m| m["name"] == "local-chat")
            .unwrap();
        for t in model["route"]["targets"].as_array_mut().unwrap() {
            t["priority"] = json!(if t["deployment_id"] == "dep_claudehaiku" {
                0
            } else {
                1
            });
        }
    })
    .await;
    let mut seeded = chat("local-chat", false);
    seeded["seed"] = json!(7);
    let (status, h, out) = chat_with(&state, seeded.clone(), "mode=strict").await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(receipt(&h)["attempts"], "1");
    assert_eq!((local.load(SeqCst), remote.load(SeqCst)), (1, 0));
    call(&state, seeded, Some(KEY)).await;
    assert_eq!(
        remote.load(SeqCst),
        1,
        "control: in compatible mode Anthropic comes first"
    );

    // A dry run in every dialect reaches neither provider.
    let (local_url, local) = counting(true).await;
    let (remote_url, remote) = counting(true).await;
    let (state, _) = node_with(&local_url, remote_at(remote_url)).await;
    let messages = json!({"model": "local-chat", "max_tokens": 10, "messages": [{"role": "user", "content": "Ciao"}]}).to_string();
    for (uri, body) in [
        (
            "/v1/chat/completions",
            chat("local-chat", false).to_string(),
        ),
        ("/v1/messages", messages.clone()),
        ("/v1/messages/count_tokens", messages),
        ("/v1/responses", codex_body("local-chat", false)),
    ] {
        let (status, _, out) = dry_run(&state, uri, body, None).await;
        assert_eq!(plan(status, &out)["destinations"][1]["attempt"], 2, "{uri}");
    }
    assert_eq!((local.load(SeqCst), remote.load(SeqCst)), (0, 0));
    let (status, _, _) = call(&state, chat("local-chat", false), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        local.load(SeqCst),
        1,
        "control: the real request reaches the provider"
    );
}

/// A provider for the capability tests: it answers every probe of the suite as a capable
/// model would, and finds the color of an image by comparing it with the suite's. Some
/// upstream models misbehave: `gpt-oss:120b-cloud` answers a stream with tools in text
/// only, `no-temperature` refuses the temperature, `slow` takes half a second, `no-usage`
/// never reports its usage, `garbage` answers 200 with a body that is not JSON and
/// `server-error` answers 500. Every body it receives is kept.
async fn fake_capable(seen: Arc<Mutex<Vec<Value>>>) -> String {
    serve(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| async move {
            seen.lock().unwrap().push(body.clone());
            let model = body["model"].as_str().unwrap_or_default().to_string();
            let usage = if model == "no-usage" {
                Value::Null
            } else {
                json!({"prompt_tokens": 100, "completion_tokens": 10, "total_tokens": 110})
            };
            match model.as_str() {
                "garbage" => {
                    return ([(header::CONTENT_TYPE, "application/json")], "{\"choices\": [")
                        .into_response();
                }
                "server-error" => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": {"message": "boom", "type": "server_error"}})),
                    )
                        .into_response();
                }
                _ => {}
            }
            if model == "no-temperature" && body.get("temperature").is_some() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": {"message": "temperature is not supported", "type": "invalid_request_error"}})),
                )
                    .into_response();
            }
            if model == "slow" {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
            if tools && body["stream"] == true {
                let sse = if model == "gpt-oss:120b-cloud" {
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"n = 7\"},\"finish_reason\":\"stop\"}]}\n\n".to_string()
                } else {
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"record_number\",\"arguments\":\"{\\\"n\\\":\"}}]}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"7}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n".to_string()
                };
                let sse = if usage.is_null() {
                    format!("{sse}data: [DONE]\n\n")
                } else {
                    format!("{sse}data: {{\"choices\":[],\"usage\":{usage}}}\n\ndata: [DONE]\n\n")
                };
                return ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response();
            }
            let message = if tools {
                json!({"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function",
                    "function": {"name": "record_number", "arguments": "{\"n\": 7}"}}]})
            } else if body.get("response_format").is_some() {
                json!({"role": "assistant", "content": "{\"color\":\"blue\"}"})
            } else if body.get("reasoning_effort").is_some() {
                json!({"role": "assistant", "content": "95", "reasoning": "From 9:40 to 11:15 is 95 minutes."})
            } else {
                let text = body.to_string();
                let suite = lgw_capability_tests::Suite::get();
                let color = suite
                    .colors
                    .iter()
                    .find(|(_, c)| text.contains(&c.png_base64))
                    .map_or("none", |(name, _)| name.as_str());
                json!({"role": "assistant", "content": format!("The image is {}.", color.to_uppercase())})
            };
            let finish = if tools { "tool_calls" } else { "stop" };
            let mut answer = json!({"id": "x", "choices": [{"index": 0, "message": message, "finish_reason": finish}]});
            if !usage.is_null() {
                answer["usage"] = usage;
            }
            Json(answer).into_response()
        }),
    ))
    .await
}

fn capability_job(deployment: &str, probes: &[&str], colors: &[&str]) -> capability_tests::Job {
    let expires = time::OffsetDateTime::now_utc() + time::Duration::minutes(15);
    let mut job = json!({
        "kind": "capability", "id": "ctest_0123456789abcdef",
        "organization_id": "org_default01", "project_id": "prj_default01",
        "user_id": "usr_admin0001", "deployment_id": deployment,
        "snapshot_version": 1, "suite_version": "0.1", "probes": probes,
        "expires_at": expires.format(&time::format_description::well_known::Rfc3339).unwrap()
    });
    if !colors.is_empty() {
        job["colors"] = json!(colors);
    }
    let job: capability_tests::Job = serde_json::from_value(job).unwrap();
    job.check().unwrap();
    job
}

/// Each probe of an outcome against the result schema of the suite, and the outcome
/// against `CapabilityTestOutcome`.
fn assert_valid_outcome(outcome: &Value) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/capability-tests/0.1/result.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for p in outcome["probes"].as_array().unwrap() {
        let errors: Vec<String> = validator.iter_errors(p).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?} in {p}");
    }
    let keys: Vec<&str> = outcome
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for k in &keys {
        assert!(
            [
                "suite_version",
                "gateway_version",
                "snapshot_version",
                "upstream_model",
                "probes"
            ]
            .contains(k),
            "{k}"
        );
    }
    assert_eq!(outcome["suite_version"], "0.1");
    assert!(outcome["snapshot_version"].as_u64().unwrap() >= 1);
}

fn probe<'a>(outcome: &'a Value, name: &str) -> &'a Value {
    outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("{name} in {outcome}"))
}

#[tokio::test]
async fn a_capable_deployment_passes_every_probe() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let (state, sink) = node(&url).await;
    let probes = [
        "tools",
        "streaming_tools",
        "structured_output",
        "vision",
        "reasoning",
    ];
    let job = capability_job("dep_ollamanimble", &probes, &["green", "yellow"]);
    let outcome = capability_tests::run(&state, &job).await.unwrap();
    let outcome = serde_json::to_value(&outcome).unwrap();
    assert_valid_outcome(&outcome);
    assert_eq!(outcome["upstream_model"], "nimble:latest");
    // Outcomes, codes and numbers: never the text of an answer.
    let text = outcome.to_string();
    for answer in ["The image is", "From 9:40", "\"color\":\"blue\""] {
        assert!(!text.contains(answer), "{answer} in {text}");
    }
    let names: Vec<&str> = outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, probes, "in the order of the test");
    for p in outcome["probes"].as_array().unwrap() {
        assert_eq!(
            (&p["outcome"], &p["code"]),
            (&json!("passed"), &json!("ok")),
            "{p}"
        );
    }
    let vision = probe(&outcome, "vision");
    assert_eq!(vision["requests"], 2);
    assert_eq!(
        vision["usage"],
        json!({"input_tokens": 200, "output_tokens": 20})
    );
    // The deployment is priced at zero per request: a cost of zero, in its currency.
    assert_eq!(vision["cost"], json!({"amount": "0", "currency": "USD"}));
    assert_eq!(probe(&outcome, "tools")["requests"], 1);

    // Temperature 0 everywhere but in the reasoning request; the images of the colors drawn.
    let bodies = seen.lock().unwrap().clone();
    assert_eq!(bodies.len(), 6);
    for b in &bodies {
        assert_eq!(b["model"], "nimble:latest");
        let reasoning = b.get("reasoning_effort").is_some();
        assert_eq!(b.get("temperature").is_none(), reasoning, "{b}");
    }
    let suite = lgw_capability_tests::Suite::get();
    let green = &suite.colors[&lgw_capability_tests::Color::Green].png_base64;
    let yellow = &suite.colors[&lgw_capability_tests::Color::Yellow].png_base64;
    assert!(bodies[3].to_string().contains(green.as_str()));
    assert!(bodies[4].to_string().contains(yellow.as_str()));

    // One usage event per request, marked with the test and its probe.
    let evs = events(&sink, 6).await;
    assert_eq!(evs.len(), 6);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let mut ids = Vec::new();
    for (e, name) in evs.iter().zip([
        "tools",
        "streaming_tools",
        "structured_output",
        "vision",
        "vision",
        "reasoning",
    ]) {
        let doc = serde_json::to_value(e).unwrap();
        let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        let d = &e.data;
        assert_eq!(
            d["capability_test"],
            json!({"test_id": "ctest_0123456789abcdef", "probe": name})
        );
        assert_eq!(
            d["tenant"],
            json!({"organization_id": "org_default01", "project_id": "prj_default01",
                   "api_key_id": "cpt_0123456789abcdef", "user_id": "usr_admin0001"})
        );
        assert_eq!(d["model"], "nimble:latest");
        assert_eq!(d["dialect"], "chat_completions");
        assert_eq!(d["deployment"]["id"], "dep_ollamanimble");
        assert_eq!(d["outcome"]["status"], "success");
        ids.push(d["request_id"].clone());
    }
    let reported: Vec<Value> = outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["request_ids"].as_array().unwrap().clone())
        .collect();
    assert_eq!(
        reported, ids,
        "the ids of the results are those of the events"
    );
}

#[tokio::test]
async fn a_probe_contradicts_a_declared_capability() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let (state, _) = node(&url).await;
    // The deployment declares tools: without streaming they work, in a stream they do not.
    let job = capability_job("dep_ollamacloud", &["streaming_tools", "tools"], &[]);
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let streaming = probe(&outcome, "streaming_tools");
    assert_eq!(
        (&streaming["outcome"], &streaming["code"]),
        (&json!("failed"), &json!("no_tool_call"))
    );
    assert_eq!(probe(&outcome, "tools")["code"], "ok");
    // No price for this deployment: no cost in the results.
    assert!(streaming.get("cost").is_none(), "{streaming}");
    assert_eq!(seen.lock().unwrap().len(), 2);

    // A cap with no price to check it against stops every request before the call.
    let mut capped = capability_job("dep_ollamacloud", &["streaming_tools", "tools"], &[]);
    capped.max_cost = Some(capability_tests::Money {
        amount: "1".into(),
        currency: "USD".into(),
    });
    let outcome =
        serde_json::to_value(capability_tests::run(&state, &capped).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    for p in outcome["probes"].as_array().unwrap() {
        assert_eq!(
            (&p["code"], &p["requests"]),
            (&json!("cost_cap"), &json!(0)),
            "{p}"
        );
    }
    assert_eq!(seen.lock().unwrap().len(), 2, "no call past the cap");
}

#[tokio::test]
async fn a_refused_temperature_is_sent_again_without_it() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let (state, sink) = node_with(&url, |doc| {
        doc["deployments"][2]["upstream_model"] = json!("no-temperature");
    })
    .await;
    let job = capability_job("dep_ollamacloud", &["tools"], &[]);
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let tools = probe(&outcome, "tools");
    assert_eq!(
        (&tools["code"], &tools["requests"]),
        (&json!("ok"), &json!(2)),
        "{tools}"
    );
    let bodies = seen.lock().unwrap().clone();
    assert_eq!(bodies[0]["temperature"], 0.0);
    assert!(bodies[1].get("temperature").is_none(), "{}", bodies[1]);
    // Both calls reached the provider: both have their event, the first one an error.
    let evs = events(&sink, 2).await;
    assert_eq!(evs[0].data["outcome"]["error_category"], "invalid_request");
    assert_eq!(evs[1].data["outcome"]["status"], "success");
    assert_eq!(tools["request_ids"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn conditions_of_the_node_stop_a_test_before_any_call() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    // A spent budget of the organization.
    let (state, sink) = node_with(&url, |doc| {
        doc["limits"][0]["budget"]["amount"] = json!("0");
    })
    .await;
    let job = capability_job("dep_ollamanimble", &["tools", "reasoning"], &[]);
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    for p in outcome["probes"].as_array().unwrap() {
        assert_eq!(
            (&p["outcome"], &p["code"]),
            (&json!("inconclusive"), &json!("budget_exceeded"))
        );
    }

    let (state, _) = node(&url).await;
    // A deployment of another organization, or none.
    let mut other = capability_job("dep_ollamanimble", &["tools"], &[]);
    other.organization_id = "org_nochat001".into();
    let outcome =
        serde_json::to_value(capability_tests::run(&state, &other).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    assert_eq!(probe(&outcome, "tools")["code"], "deployment_missing");
    assert!(outcome.get("upstream_model").is_none());
    // A test past its expiry by this node's clock.
    let mut late = capability_job("dep_ollamanimble", &["tools", "vision"], &["red", "red"]);
    late.expires_at = "2026-01-01T00:00:00Z".into();
    let outcome =
        serde_json::to_value(capability_tests::run(&state, &late).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    for p in outcome["probes"].as_array().unwrap() {
        assert_eq!(p["code"], "expired");
    }
    assert!(seen.lock().unwrap().is_empty());
    assert!(events(&sink, 1).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_node_behind_the_snapshot_of_the_test_says_so() {
    let (state, _) = node("http://127.0.0.1:9").await;
    let mut job = capability_job("dep_ollamanimble", &["tools"], &[]);
    job.snapshot_version = 2;
    let started = tokio::time::Instant::now();
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert!(
        started.elapsed() >= Duration::from_secs(30),
        "it waits for the snapshot"
    );
    assert_valid_outcome(&outcome);
    assert_eq!(probe(&outcome, "tools")["code"], "snapshot_behind");
    assert_eq!(outcome["snapshot_version"], 1);
}

/// The whole channel against a fake control plane: the node declares the suite, takes the
/// test, runs it on the deployment and hands the result back.
#[tokio::test]
async fn capability_tests_come_and_go_on_the_test_channel() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let (state, _) = node(&url).await;
    let job = serde_json::to_value({
        let j = capability_job("dep_ollamanimble", &["tools", "vision"], &["blue", "red"]);
        json!({"kind": "capability", "id": j.id, "organization_id": j.organization_id,
               "project_id": j.project_id, "user_id": j.user_id, "deployment_id": j.deployment_id,
               "snapshot_version": j.snapshot_version, "suite_version": j.suite_version,
               "probes": ["tools", "vision"], "colors": ["blue", "red"], "expires_at": j.expires_at})
    })
    .unwrap();
    let given = Arc::new(AtomicBool::new(false));
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let results = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let control_plane = {
        let (given, queries, results) = (given.clone(), queries.clone(), results.clone());
        Router::new()
            .route(
                "/distribution/v1/provider-tests",
                get(move |uri: axum::http::Uri| async move {
                    let q = uri.query().unwrap_or_default().to_string();
                    queries.lock().unwrap().push(q.clone());
                    if q.contains("capability_suite=0.1") && !given.swap(true, Ordering::SeqCst) {
                        return Json(job).into_response();
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    StatusCode::NO_CONTENT.into_response()
                }),
            )
            .route(
                "/distribution/v1/capability-tests/{id}/result",
                post(
                    move |Path(id): Path<String>, Json(body): Json<Value>| async move {
                        results.lock().unwrap().push((id, body));
                        StatusCode::NO_CONTENT
                    },
                ),
            )
    };
    let base = serve(control_plane).await;
    let poller = tokio::spawn(provider_tests::run(
        state.clone(),
        provider_tests::Channel {
            base,
            token: lgw_config::Secret::new("lgw_node_fixture-not-a-secret-0001"),
            key: node_key(),
        },
    ));
    for _ in 0..200 {
        if !results.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    poller.abort();
    let results = results.lock().unwrap().clone();
    assert_eq!(results.len(), 1, "one result");
    let (id, outcome) = &results[0];
    assert_eq!(id, "ctest_0123456789abcdef");
    assert_valid_outcome(outcome);
    assert_eq!(probe(outcome, "tools")["code"], "ok");
    assert_eq!(probe(outcome, "vision")["code"], "ok");
    assert_eq!(probe(outcome, "vision")["requests"], 2);
    let queries = queries.lock().unwrap().clone();
    assert!(queries[0].contains("capability_suite=0.1"), "{queries:?}");
}

/// The readings of MCP catalogs come on the same channel, encrypted for the node, which
/// answers on a path of their own.
#[tokio::test]
async fn an_mcp_catalog_is_read_for_the_control_plane() {
    let mcp = Router::new().route(
        "/mcp",
        post(|Json(body): Json<Value>| async move {
            let result = match body["method"].as_str() {
                Some("server/discover") => json!({"supportedVersions": ["2026-07-28"],
                    "capabilities": {"tools": {}}}),
                _ => json!({"tools": [{"name": "search", "inputSchema": {"type": "object"}}]}),
            };
            Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": result}))
        }),
    );
    let request = lgw_mcp_client::ReadRequest {
        organization_id: "org_default01".into(),
        server_id: "mcp_0123456789".into(),
        url: format!("{}/mcp", serve(mcp).await),
        credential: None,
        credential_header: None,
        egress_allowlist: vec![lgw_provider_probe::egress::AllowRule {
            cidr_or_host: "127.0.0.1/32".into(),
            ports: vec![],
        }],
    };
    let job = |id: &str, expires: &str, key: &lgw_config::secrets::NodeKey| {
        json!({"kind": "mcp_read", "id": id, "expires_at": expires,
               "request": request.seal("node_fixture0001", key)})
    };
    let far = "2126-12-31T00:00:00Z";
    let other = lgw_config::secrets::NodeKey::from_token("lgw_node_other");
    let jobs = Arc::new(Mutex::new(vec![
        job("mread_0000000001", far, &node_key()),
        job("ptest_0000000002", far, &node_key()),
        job("mread_0000000003", far, &other),
        job("mread_0000000004", "2020-01-01T00:00:00Z", &node_key()),
    ]));
    let results = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let control_plane = {
        let (jobs, results) = (jobs.clone(), results.clone());
        Router::new()
            .route(
                "/distribution/v1/provider-tests",
                get(move || async move {
                    let mut jobs = jobs.lock().unwrap();
                    match jobs.is_empty() {
                        true => StatusCode::NO_CONTENT.into_response(),
                        false => Json(jobs.remove(0)).into_response(),
                    }
                }),
            )
            .route(
                "/distribution/v1/mcp-reads/{id}/result",
                post(
                    move |Path(id): Path<String>, Json(body): Json<Value>| async move {
                        results.lock().unwrap().push((id, body));
                        StatusCode::NO_CONTENT
                    },
                ),
            )
    };
    let base = serve(control_plane).await;
    let state = Arc::new(AppState::new(
        None,
        Metering::start("/gateway/test".into(), vec![]),
    ));
    let poller = tokio::spawn(provider_tests::run(
        state,
        provider_tests::Channel {
            base,
            token: lgw_config::Secret::new("lgw_node_fixture-not-a-secret-0001"),
            key: node_key(),
        },
    ));
    for _ in 0..200 {
        if results.lock().unwrap().len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    poller.abort();
    let results = results.lock().unwrap().clone();
    let ids: Vec<&str> = results.iter().map(|(id, _)| id.as_str()).collect();
    let answered = ["mread_0000000001", "mread_0000000003", "mread_0000000004"];
    assert_eq!(
        ids, answered,
        "a job with the id of another kind is dropped"
    );
    assert_eq!(results[0].1["protocol"], "2026-07-28", "{results:?}");
    assert_eq!(results[0].1["tools"][0]["name"], "search");
    assert_eq!(results[1].1["error"]["code"], "unexpected_response");
    assert_eq!(results[2].1["error"]["code"], "timeout");
}

/// A node that cannot take a capability test asks for connection tests with a short wait,
/// so that it asks with the suite soon after it can: here, as soon as its first snapshot
/// lands. With the long wait it would stay deaf to capability tests for up to 30 seconds,
/// as long as a test waits to be taken.
#[tokio::test]
async fn a_node_that_cannot_take_capability_tests_asks_again_soon() {
    let queries = Arc::new(Mutex::new(Vec::<String>::new()));
    let control_plane = {
        let queries = queries.clone();
        Router::new().route(
            "/distribution/v1/provider-tests",
            get(move |uri: axum::http::Uri| async move {
                let q = uri.query().unwrap_or_default().to_string();
                queries.lock().unwrap().push(q);
                tokio::time::sleep(Duration::from_millis(20)).await;
                StatusCode::NO_CONTENT
            }),
        )
    };
    let base = serve(control_plane).await;
    let state = Arc::new(AppState::new(
        None,
        Metering::start("/gateway/test".into(), vec![]),
    ));
    let poller = tokio::spawn(provider_tests::run(
        state.clone(),
        provider_tests::Channel {
            base,
            token: lgw_config::Secret::new("lgw_node_fixture-not-a-secret-0001"),
            key: node_key(),
        },
    ));
    async fn wait_for(
        queries: &Mutex<Vec<String>>,
        done: impl Fn(&[String]) -> bool,
    ) -> Vec<String> {
        for _ in 0..200 {
            if done(&queries.lock().unwrap()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        queries.lock().unwrap().clone()
    }

    let before = wait_for(&queries, |q| q.len() >= 2).await;
    assert!(before.len() >= 2, "{before:?}");
    assert!(before.iter().all(|q| q == "wait=5&mcp=true"), "{before:?}");

    let snapshot = snapshot_with("http://127.0.0.1:9", |_| {}).await;
    state.replace(Runtime::new(snapshot, Some(&node_key())).unwrap());
    let after = wait_for(&queries, |q| {
        q.iter().any(|q| q.contains("capability_suite"))
    })
    .await;
    poller.abort();
    assert!(
        after
            .iter()
            .any(|q| q == "wait=30&mcp=true&capability_suite=0.1"),
        "{after:?}"
    );
}

/// The fake answers with 100 input and 10 output tokens; at 10 per million each request of
/// a test costs 0.0011, and the worst case of a request is its estimate in the suite.
fn priced(doc: &mut Value) {
    doc["prices"][1] = json!({"deployment_id": "dep_ollamanimble", "organization_id": "org_default01",
        "price_list_id": "prl_2026q4list", "currency": "USD", "effective_from": "2026-12-01T00:00:00Z",
        "input_per_mtok": "10", "output_per_mtok": "10"});
}

#[tokio::test]
async fn the_spend_of_a_test_counts_in_the_budgets_and_the_cap() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    // A budget that the first request spends: the second probe finds it exhausted.
    let (state, _) = node_with(&url, |doc| {
        priced(doc);
        doc["limits"][0]["budget"]["amount"] = json!("0.001");
    })
    .await;
    let job = capability_job("dep_ollamanimble", &["tools", "structured_output"], &[]);
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let tools = probe(&outcome, "tools");
    assert_eq!(tools["code"], "ok");
    assert_eq!(
        tools["cost"],
        json!({"amount": "0.0011", "currency": "USD"})
    );
    assert_eq!(
        probe(&outcome, "structured_output")["code"],
        "budget_exceeded"
    );

    // A cap of 0.02: tools (worst case 0.01324) and structured output (0.0011 spent plus
    // 0.01224) fit, the first image alone (0.02024) does not; the probes after it stop too.
    let (state, _) = node_with(&url, priced).await;
    let mut job = capability_job(
        "dep_ollamanimble",
        &["tools", "structured_output", "vision", "reasoning"],
        &["red", "blue"],
    );
    job.max_cost = Some(capability_tests::Money {
        amount: "0.02".into(),
        currency: "USD".into(),
    });
    seen.lock().unwrap().clear();
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let codes: Vec<&str> = outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["ok", "ok", "cost_cap", "cost_cap"]);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// A provider whose stream does not end: a thousand events of 64 KiB, counted as the node
/// reads them (the body is produced only as fast as it is read). Each event is text, or
/// with `tools` a new tool call whose name is the 64 KiB.
async fn fake_endless(produced: Arc<std::sync::atomic::AtomicUsize>, tools: bool) -> String {
    serve(Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            let big = "x".repeat(64 * 1024);
            let body = futures::StreamExt::map(futures::stream::iter(0..1000), move |i| {
                produced.fetch_add(1, Ordering::SeqCst);
                let delta = if tools {
                    format!(
                        "{{\"tool_calls\":[{{\"index\":{i},\"id\":\"call_{i}\",\"type\":\"function\",\"function\":{{\"name\":\"{big}\",\"arguments\":\"\"}}}}]}}"
                    )
                } else {
                    format!("{{\"content\":\"{big}\"}}")
                };
                let event = format!("data: {{\"choices\":[{{\"index\":0,\"delta\":{delta}}}]}}\n\n");
                Ok::<_, std::convert::Infallible>(bytes::Bytes::from(event))
            });
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                Body::from_stream(body),
            )
                .into_response()
        }),
    ))
    .await
}

#[tokio::test]
async fn a_stream_that_never_ends_stops_at_a_mebibyte_and_counts_its_worst_case() {
    let produced = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let url = fake_endless(produced.clone(), false).await;
    let (state, sink) = node_with(&url, priced).await;
    // The interrupted stream counts its worst case, 0.01324: tools no longer fits in 0.02.
    let mut job = capability_job("dep_ollamanimble", &["streaming_tools", "tools"], &[]);
    job.max_cost = Some(capability_tests::Money {
        amount: "0.02".into(),
        currency: "USD".into(),
    });
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let streaming = probe(&outcome, "streaming_tools");
    assert_eq!(streaming["code"], "stream_interrupted", "{streaming}");
    assert_eq!(probe(&outcome, "tools")["code"], "cost_cap");
    // Its event has an estimate, at most the output limit, as the request path does.
    let evs = events(&sink, 1).await;
    let usage = &evs[0].data["usage"];
    assert_eq!(
        (
            &usage["input_tokens"],
            &usage["output_tokens"],
            &usage["source"]
        ),
        (&json!(300), &json!(1024), &json!("estimated")),
        "{usage}"
    );
    assert_eq!(evs[0].data["cost"]["amount"], "0.01324");
    // The node stopped reading after a mebibyte: far from the 64 MiB on offer.
    let read = produced.load(Ordering::SeqCst);
    assert!(read < 500, "{read} events of 64 KiB produced");
}

#[tokio::test]
async fn a_call_cut_by_a_timeout_counts_its_worst_case_for_the_cap() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let (state, _) = node_with(&url, |doc| {
        priced(doc);
        doc["deployments"][1]["upstream_model"] = json!("slow");
        doc["providers"][1]["timeouts"]["first_byte_ms"] = json!(100);
    })
    .await;
    // tools (0.01324, cut by the timeout) leaves no room for structured output (0.01224).
    let mut job = capability_job("dep_ollamanimble", &["tools", "structured_output"], &[]);
    job.max_cost = Some(capability_tests::Money {
        amount: "0.02".into(),
        currency: "USD".into(),
    });
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let codes: Vec<&str> = outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["timeout", "cost_cap"]);
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// The codes of the probes of an outcome, in order.
fn codes(outcome: &Value) -> Vec<String> {
    outcome["probes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["code"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_stream_of_huge_tool_calls_stops_at_a_mebibyte_too() {
    let produced = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let url = fake_endless(produced.clone(), true).await;
    let (state, _) = node_with(&url, priced).await;
    let job = capability_job("dep_ollamanimble", &["streaming_tools"], &[]);
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    assert_eq!(codes(&outcome), ["stream_interrupted"]);
    // Every byte of an event counts, the name of a tool as much as text.
    let read = produced.load(Ordering::SeqCst);
    assert!(read < 500, "{read} events of 64 KiB produced");
}

/// With a cap of 0.02 on tools and structured output, the second probe fits only if the
/// first one counts its real cost (0.0011) and not its worst case (0.01324).
async fn capped_run(upstream_model: &str) -> (Value, usize, Arc<MemorySink>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = fake_capable(seen.clone()).await;
    let model = upstream_model.to_string();
    let (state, sink) = node_with(&url, move |doc| {
        priced(doc);
        doc["deployments"][1]["upstream_model"] = json!(model);
    })
    .await;
    let mut job = capability_job("dep_ollamanimble", &["tools", "structured_output"], &[]);
    job.max_cost = Some(capability_tests::Money {
        amount: "0.02".into(),
        currency: "USD".into(),
    });
    let outcome = serde_json::to_value(capability_tests::run(&state, &job).await.unwrap()).unwrap();
    assert_valid_outcome(&outcome);
    let calls = seen.lock().unwrap().len();
    (outcome, calls, sink)
}

#[tokio::test]
async fn a_call_charged_without_a_usage_counts_its_worst_case_for_the_cap() {
    // The control: with its usage, a call counts what it cost.
    let (outcome, calls, _) = capped_run("capable").await;
    assert_eq!(
        (codes(&outcome), calls),
        (vec!["ok".into(), "ok".into()], 2)
    );

    // An answer without usage: the probe passes, its event estimates the usage, and the cap
    // counts the worst case.
    let (outcome, calls, sink) = capped_run("no-usage").await;
    assert_eq!(
        (codes(&outcome), calls),
        (vec!["ok".into(), "cost_cap".into()], 1)
    );
    let evs = events(&sink, 1).await;
    let usage = &evs[0].data["usage"];
    assert_eq!(
        (&usage["input_tokens"], &usage["source"]),
        (&json!(300), &json!("estimated")),
        "{usage}"
    );

    // An answer the gateway could not read may have been charged.
    let (outcome, calls, _) = capped_run("garbage").await;
    assert_eq!(
        (codes(&outcome), calls),
        (vec!["provider_error".into(), "cost_cap".into()], 1)
    );

    // An error status is not charged: the cap stays where it was.
    let (outcome, calls, _) = capped_run("server-error").await;
    assert_eq!(
        (codes(&outcome), calls),
        (vec!["provider_error".into(), "provider_error".into()], 2)
    );
}

// --- Signed receipts (ADR-0061) ------------------------------------------------------

use lgw_config::signed_receipt::{self, KeySet, Verified};

const SIGNED: &str = "x-gateway-receipt-jws";
const SALT: &str = "x-gateway-receipt-salt";

/// A node with a registered key, and the public key set a verifier has. The key is read
/// from disk, as after a restart.
async fn signing_node(
    ollama_url: &str,
    edit: impl FnOnce(&mut Value),
) -> (Arc<AppState>, Arc<MemorySink>, KeySet) {
    let (state, sink) = node_with(ollama_url, edit).await;
    let dir = std::env::temp_dir().join(format!("lgw-sign-{}", uuid::Uuid::now_v7().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = signed_receipt::new_key();
    std::fs::write(
        dir.join("snapshot.json.receipt-key"),
        signed_receipt::private_jwk(&key).to_string(),
    )
    .unwrap();
    let keys = receipt_key::ReceiptKeys::open(&dir.join("snapshot.json"));
    std::fs::remove_dir_all(dir).unwrap();
    let state = Arc::into_inner(state).unwrap().with_receipt_keys(keys);
    let mut jwk = signed_receipt::public_jwk(&key.verifying_key());
    jwk["kid"] = json!(signed_receipt::thumbprint(&key.verifying_key()));
    jwk["use"] = json!("sig");
    jwk["iat"] = json!(unix_now());
    let set = KeySet::from_json(&json!({"keys": [jwk]})).unwrap();
    (Arc::new(state), sink, set)
}

/// The signed receipt of an answer to `body`, verified with the public keys only: it says
/// what the plain header says, and it is about this request and this body.
fn verified(h: &HeaderMap, keys: &KeySet, body: &str) -> Verified {
    let jws = h
        .get(SIGNED)
        .unwrap_or_else(|| panic!("not signed: {h:?}"))
        .to_str()
        .unwrap();
    assert!(jws.len() <= signed_receipt::MAX_CHARS);
    let v = signed_receipt::verify(jws, keys).unwrap_or_else(|e| panic!("{e:?}: {jws}"));
    assert!(v.issuer_is(CONSOLE));
    let salt = h[SALT].to_str().unwrap();
    assert!(signed_receipt::is_salt(salt));
    assert!(v.body_is(salt, body.as_bytes()));
    assert!(!v.body_is(salt, format!("{body} ").as_bytes()));
    assert_eq!(v.claims["jti"], h[REQUEST_ID_HEADER].to_str().unwrap());
    assert!(v.claims["iat"].as_u64().unwrap().abs_diff(unix_now()) < 60);

    let plain = receipt(h);
    let yes = |b: &Value| if b == true { "?1" } else { "?0" };
    assert_eq!(plain["attempts"], v.claims["attempts"].to_string());
    assert_eq!(plain["local"], yes(&v.claims["local"]));
    assert_eq!(plain["translated"], yes(&v.claims["translated"]));
    assert_eq!(plain["mode"], v.claims["mode"].as_str().unwrap());
    assert_eq!(plain["config"], v.claims["config"].to_string());
    assert_eq!(
        plain.get("deployment").map(|d| d.trim_matches('"')),
        v.claims.get("deployment").and_then(Value::as_str)
    );
    let warnings: Vec<String> = v.claims["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| format!("\"{}\"", w.as_str().unwrap()))
        .collect();
    assert_eq!(plain["warnings"], format!("({})", warnings.join(" ")));
    v
}

fn assert_valid_event(ev: &CloudEvent) {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../spec/schemas/events/0.1/usage.schema.json"
    ))
    .unwrap();
    let doc = serde_json::to_value(ev).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(&doc).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// Every endpoint, complete and streamed, forwarded and translated: whoever has the public
/// key verifies the receipt, and the usage event carries the same one without its salt.
#[tokio::test]
async fn every_dialect_signs_its_receipt() {
    let (state, sink, keys) = signing_node(&fake_ollama().await, |doc| {
        with_embeddings(doc);
        disclosed(doc);
    })
    .await;
    let embedding = json!({"model": "embed-local", "input": "Ciao"}).to_string();
    let chat = |stream| chat("local-chat", stream).to_string();
    // Endpoint, body, dialect, in house, translated.
    let cases = [
        (
            "/v1/chat/completions",
            chat(false),
            "chat_completions",
            true,
            false,
        ),
        (
            "/v1/chat/completions",
            chat(true),
            "chat_completions",
            true,
            false,
        ),
        (
            "/v1/messages",
            claude_code_body("Ciao", false),
            "messages",
            false,
            false,
        ),
        (
            "/v1/messages",
            claude_code_body("Ciao", true),
            "messages",
            false,
            false,
        ),
        (
            "/v1/messages",
            local_body(false, false),
            "messages",
            true,
            true,
        ),
        (
            "/v1/messages",
            local_body(true, false),
            "messages",
            true,
            true,
        ),
        (
            "/v1/responses",
            codex_body("codex-fast", false),
            "responses",
            false,
            false,
        ),
        (
            "/v1/responses",
            codex_body("codex-fast", true),
            "responses",
            false,
            false,
        ),
        (
            "/v1/responses",
            codex_body("local-chat", false),
            "responses",
            true,
            true,
        ),
        (
            "/v1/responses",
            codex_body("local-chat", true),
            "responses",
            true,
            true,
        ),
        ("/v1/embeddings", embedding, "embeddings", true, false),
    ];
    for (i, (uri, body, dialect, local, translated)) in cases.into_iter().enumerate() {
        let (status, h, out) = call_at(&state, uri, body.clone(), Some(KEY), CLAUDE_CODE).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {out}");
        let v = verified(&h, &keys, &body);
        let c = &v.claims;
        assert_eq!(c["dialect"], dialect);
        assert_eq!(c["attempts"], 1, "{uri}");
        assert_eq!(
            (&c["local"], &c["translated"]),
            (&json!(local), &json!(translated)),
            "{uri}"
        );
        assert_eq!(v.stayed_local().is_ok(), local);
        assert_eq!(
            (c["org"].as_str(), c["prj"].as_str()),
            (Some("org_default01"), Some("prj_default01"))
        );
        assert!(c["key"].as_str().unwrap().starts_with("key_"));
        assert!(c.get("count_tokens").is_none());
        assert!(c.get("constraints").is_none());

        let ev = events(&sink, i + 1).await;
        assert_eq!(
            ev[i].data["signed_receipt"],
            h[SIGNED].to_str().unwrap(),
            "{uri}"
        );
        assert!(!ev[i].data.to_string().contains(h[SALT].to_str().unwrap()));
        assert_valid_event(&ev[i]);
    }
}

/// `count_tokens` says what it is: the provider sees the prompt, but nobody asked for an
/// answer. No usage event.
#[tokio::test]
async fn count_tokens_signs_its_receipt_too() {
    let (state, sink, keys) = signing_node(&fake_ollama().await, |_| {}).await;
    // Forwarded, estimated without any provider, refused before one.
    let refused = local_body(false, false).replace("\"stream\":false", "\"container\":\"c1\"");
    for (body, code, attempts) in [
        (claude_code_body("Ciao", false), StatusCode::OK, Some(1)),
        (local_body(false, false), StatusCode::OK, Some(0)),
        (refused, StatusCode::BAD_REQUEST, None),
    ] {
        let uri = "/v1/messages/count_tokens";
        let (status, h, out) = call_at(&state, uri, body.clone(), Some(KEY), CLAUDE_CODE).await;
        assert_eq!(status, code, "{out}");
        match attempts {
            Some(n) => {
                let v = verified(&h, &keys, &body);
                assert_eq!(v.claims["count_tokens"], true);
                assert_eq!(v.claims["attempts"], n);
                assert_eq!(
                    v.stayed_local(),
                    Err(if n == 0 { "no_attempts" } else { "not_local" })
                );
            }
            None => assert!(!h.contains_key(RECEIPT) && !h.contains_key(SIGNED)),
        }
    }
    let (_, h, _) = chat_with(&state, chat("local-chat", false), "local").await;
    assert!(h.contains_key(SIGNED));
    assert_eq!(
        events(&sink, 1).await.len(),
        1,
        "only the chat has an event"
    );
}

/// After a fallback, on a failure and on a refusal after the plan the receipt is signed as
/// on a good answer; the constraints are in it.
#[tokio::test]
async fn errors_and_fallbacks_are_signed_after_the_plan() {
    let (down, sink, keys) = signing_node("http://127.0.0.1:9", disclosed).await;
    let body = chat("local-chat", false);
    let (status, h, out) = call(&down, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let v = verified(&h, &keys, &body.to_string());
    assert_eq!(v.claims["attempts"], 2);
    assert_eq!(v.claims["deployment"], "dep_claudehaiku");
    assert_eq!(v.stayed_local(), Err("not_local"));

    // The provider fails, in house.
    let (status, h, _) = chat_with(&down, body.clone(), "local, mode=strict").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let v = verified(&h, &keys, &body.to_string());
    assert_eq!(v.stayed_local(), Ok(()));
    assert_eq!(
        v.claims["constraints"],
        json!({"local": true, "fallback": true, "mode": "strict"})
    );
    let ev = events(&sink, 2).await;
    assert_eq!(ev[1].data["signed_receipt"], h[SIGNED].to_str().unwrap());
    assert_eq!(ev[1].data["outcome"]["http_status"], 502);
    assert_valid_event(&ev[1]);

    // No destination: signed, and it proves nothing about where data go.
    let remote = chat("claude-fast", false);
    let (status, h, _) = chat_with(&down, remote.clone(), "local").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let v = verified(&h, &keys, &remote.to_string());
    assert_eq!(v.stayed_local(), Err("no_attempts"));
}

/// No signature on what comes before the plan, on an admission refusal and on a dry run,
/// and none from a node without a registered key.
#[tokio::test]
async fn only_a_served_request_is_signed() {
    let ollama = fake_ollama().await;
    let one_request = |doc: &mut Value| {
        doc["limits"][1]["rate_limits"] =
            json!([{"metric": "requests", "limit": 1, "window_seconds": 3600}]);
    };
    let (state, sink, _) = signing_node(&ollama, one_request).await;
    let unsigned =
        |h: &HeaderMap| assert!(!h.contains_key(SIGNED) && !h.contains_key(SALT), "{h:?}");
    let body = chat("local-chat", false);

    let (status, h, _) = call(&state, body.clone(), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    unsigned(&h);
    let (status, h, _) = call(&state, json!({"model": 1}), Some(KEY)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    unsigned(&h);
    let uri = "/v1/chat/completions";
    let (_, h, _) = dry_run(
        &state,
        uri,
        chat("claude-fast", false).to_string(),
        Some("local"),
    )
    .await;
    assert!(h.contains_key(RECEIPT));
    unsigned(&h);
    let (status, h, _) = dry_run(&state, uri, body.to_string(), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.contains_key(RECEIPT));
    unsigned(&h);
    // The dry run took the only request of the limit.
    let (status, h, _) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    unsigned(&h);
    let ev = events(&sink, 1).await;
    assert!(ev[0].data.get("signed_receipt").is_none());

    let (state, sink) = node(&ollama).await;
    let (status, h, _) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.contains_key(RECEIPT));
    unsigned(&h);
    assert!(
        events(&sink, 1).await[0]
            .data
            .get("signed_receipt")
            .is_none()
    );

    // Without the public address there is nobody to name as the issuer.
    let (state, _, _) = signing_node(&ollama, |doc| {
        doc["installation"].as_object_mut().unwrap().remove("chat");
    })
    .await;
    let (status, h, _) = call(&state, body, Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    unsigned(&h);
}

/// The receipt is made to be handed to others: the one of the console chat names no person,
/// while the ledger does.
#[tokio::test]
async fn the_signed_receipt_of_the_chat_names_no_person() {
    let (state, sink, keys) = signing_node(&fake_ollama().await, |_| {}).await;
    let body = local_body(true, false);
    let (status, h, out) = call_at(
        &state,
        "/v1/messages",
        body.clone(),
        Some(&chat_token(|_| {})),
        &[("origin", CONSOLE)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let v = verified(&h, &keys, &body);
    assert!(v.claims.get("key").is_none());
    assert!(!v.claims.to_string().contains("michele"), "{}", v.claims);
    // The console can read it.
    let exposed = h["access-control-expose-headers"].to_str().unwrap();
    assert!(
        exposed.contains(SIGNED) && exposed.contains(SALT),
        "{exposed}"
    );
    let ev = events(&sink, 1).await;
    assert_eq!(ev[0].data["tenant"]["user_id"], "usr_michele0001");
    assert_eq!(ev[0].data["signed_receipt"], h[SIGNED].to_str().unwrap());
}

/// The same request twice: two salts, so nobody can tell from two receipts that the bodies
/// were the same.
#[tokio::test]
async fn the_salt_changes_at_every_request() {
    let (state, _, keys) = signing_node(&fake_ollama().await, |_| {}).await;
    let body = chat("local-chat", false);
    let mut seen = vec![];
    for _ in 0..2 {
        let (_, h, _) = call(&state, body.clone(), Some(KEY)).await;
        let v = verified(&h, &keys, &body.to_string());
        seen.push((h[SALT].clone(), v.claims["body"]["hash"].clone()));
    }
    assert_ne!(seen[0].0, seen[1].0);
    assert_ne!(seen[0].1, seen[1].1);
}

/// Names the client chose, whatever they are, leave a receipt that still verifies.
#[tokio::test]
async fn unknown_names_leave_a_valid_signed_receipt() {
    let (state, _, keys) = signing_node(&fake_ollama().await, |_| {}).await;
    let mut body = chat("local-chat", false);
    for name in ["perché", "perchè", "a\nb", "", "x\"y"] {
        body[name] = json!(1);
    }
    let (status, h, out) = call(&state, body.clone(), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let v = verified(&h, &keys, &body.to_string());
    assert_eq!(v.claims["warnings"], json!(["parameter_dropped:*"]));
}
