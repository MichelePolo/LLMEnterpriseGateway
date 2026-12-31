//! A fake MCP server that remembers what it receives.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// One request the server received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: Method,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Seen {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
    pub fn rpc(&self) -> &str {
        self.body["method"].as_str().unwrap_or("")
    }
}

type Answer = Arc<dyn Fn(&Seen) -> Response + Send + Sync>;

pub struct Server {
    pub url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    pub async fn start(answer: impl Fn(&Seen) -> Response + Send + Sync + 'static) -> Self {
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

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

pub fn json_answer(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    (status, axum::Json(body)).into_response()
}

pub fn result(seen: &Seen, result: Value) -> Response {
    json_answer(
        200,
        json!({"jsonrpc": "2.0", "id": seen.body["id"], "result": result}),
    )
}

pub fn error(seen: &Seen, status: u16, code: i64, data: Value) -> Response {
    let error = json!({"code": code, "message": "words of the server", "data": data});
    json_answer(
        status,
        json!({"jsonrpc": "2.0", "id": seen.body["id"], "error": error}),
    )
}

pub fn events(messages: &[Value]) -> Response {
    let mut body = String::from("id: 1\ndata:\n\n");
    for m in messages {
        body.push_str(&format!("event: message\ndata: {m}\n\n"));
    }
    ([("content-type", "text/event-stream; charset=utf-8")], body).into_response()
}
