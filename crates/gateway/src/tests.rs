//! End-to-end tests of the node against fake providers: an OpenAI-compatible server
//! standing in for Ollama and a fake Bifrost passthrough route.

use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use lgw_spi::{CloudEvent, EventSink, SinkError};
use tower::ServiceExt;

use super::*;

const KEY: &str = "lgw_test_key_value";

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
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn fake_ollama() -> String {
    serve(Router::new().route(
        "/v1/chat/completions",
        post(|Json(body): Json<Value>| async move {
            assert_eq!(body["model"], "nimble:latest");
            if body["stream"] == true {
                let sse = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning\":\"hm\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Ciao\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3,\"total_tokens\":10}}\n\ndata: [DONE]\n\n";
                ([(header::CONTENT_TYPE, "text/event-stream")], sse).into_response()
            } else {
                Json(json!({"id": "x", "choices": [{"index": 0, "message": {"role": "assistant", "content": "Ciao"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}})).into_response()
            }
        }),
    ))
    .await
}

async fn fake_bifrost() -> String {
    serve(Router::new().route(
        "/anthropic_passthrough/v1/messages",
        post(|Json(body): Json<Value>| async move {
            assert_eq!(body["model"], "claude-haiku-4-5");
            Json(json!({"id": "msg_1", "content": [{"type": "text", "text": "Da Claude"}], "stop_reason": "end_turn", "usage": {"input_tokens": 11, "output_tokens": 4}}))
        }),
    ))
    .await
}

async fn node(ollama_url: &str) -> (Arc<AppState>, Arc<MemorySink>) {
    let raw = include_str!("../../../spec/fixtures/snapshot/0.1/example.json")
        .replace(
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            &lgw_config::hash_api_key(KEY),
        )
        .replace("http://127.0.0.1:11434", ollama_url)
        .replace("http://127.0.0.1:8090", &fake_bifrost().await);
    let snapshot = Snapshot::from_json(raw.as_bytes()).unwrap();
    let sink = Arc::new(MemorySink::default());
    let metering = Metering::start("/gateway/test".into(), vec![sink.clone()]);
    (
        Arc::new(AppState::new(Some(Runtime::new(snapshot)), metering)),
        sink,
    )
}

async fn call(
    state: &Arc<AppState>,
    body: Value,
    key: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut req = Request::post("/v1/chat/completions").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let resp = app(state.clone())
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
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

#[tokio::test]
async fn streaming_through_ollama() {
    let (state, sink) = node(&fake_ollama().await).await;
    let (status, headers, body) = call(&state, chat("local-chat", true), Some(KEY)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "text/event-stream");
    assert!(body.contains("\"content\":\"Ciao\""), "{body}");
    assert!(body.contains("\"prompt_tokens\":7"), "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    assert!(
        !body.contains("reasoning"),
        "reasoning is not sent to Chat clients"
    );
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
    assert_eq!(v["data"].as_array().unwrap().len(), 2);
    assert_eq!(v["first_id"], "claude-fast");
}
