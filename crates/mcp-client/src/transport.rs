//! JSON-RPC messages over Streamable HTTP, for both generations of the protocol. Every
//! message is a POST; the answer is a JSON body or a stream of events. The words of a
//! failure are ours, never the server's.

use std::collections::VecDeque;

use lgw_adapter_common::{SseError, SseSplitter};
use lgw_egress::outbound::{ProxyFailure, proxy_failure};
use reqwest::header::{
    ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT,
};
use serde_json::{Map, Value, json};

use crate::VERSION;

/// Header with the session an older server assigns.
pub const SESSION: &str = "mcp-session-id";
/// Longest session id accepted.
const MAX_SESSION: usize = 1024;

/// Why a server gave no answer of the protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Unreachable,
    Dns,
    Tls,
    Timeout,
    /// `401` or `403`.
    Unauthorized,
    Egress(String),
    /// The proxy of the installation made no connection.
    Proxy(ProxyFailure),
    /// The connection ended before the answer did.
    Broken,
    /// Another HTTP error, without an error of the protocol in the body.
    Status(u16),
    /// An answer over the limit of the caller.
    TooLarge,
    Unexpected(String),
}

pub(crate) fn unexpected(what: &str) -> Failure {
    Failure::Unexpected(what.into())
}

fn classify(e: &reqwest::Error) -> Failure {
    if let Some(denied) = lgw_egress::denied(e) {
        return Failure::Egress(denied.0.clone());
    }
    if let Some(failure) = proxy_failure(e) {
        return Failure::Proxy(failure);
    }
    if e.is_timeout() {
        return Failure::Timeout;
    }
    if !e.is_connect() {
        return Failure::Broken;
    }
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        let text = s.to_string().to_ascii_lowercase();
        if text.contains("certificate") || text.contains("tls") {
            return Failure::Tls;
        }
        if text.contains("dns error") {
            return Failure::Dns;
        }
        source = s.source();
    }
    Failure::Unreachable
}

/// An error of the protocol, in the words of the server.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

pub type Answer = Result<Map<String, Value>, RpcError>;

/// The answer to a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// Session assigned with this answer.
    pub session: Option<String>,
    /// HTTP status.
    pub status: u16,
    pub result: Answer,
}

/// A server, and what every message to it carries.
#[derive(Clone)]
pub struct Upstream {
    client: reqwest::Client,
    url: String,
    credential: Option<(HeaderName, HeaderValue)>,
}

impl Upstream {
    /// `client` follows no redirect and applies the egress rules. Without `header` the
    /// credential goes as `Authorization: Bearer`.
    pub fn new(
        client: reqwest::Client,
        url: &str,
        header: Option<&str>,
        credential: Option<&str>,
    ) -> Result<Self, Failure> {
        let credential = credential
            .map(|c| {
                let (name, value) = match header {
                    Some(name) => (HeaderName::from_bytes(name.as_bytes()).ok(), c.to_string()),
                    None => (Some(AUTHORIZATION), format!("Bearer {c}")),
                };
                let mut value = HeaderValue::from_str(&value).ok()?;
                value.set_sensitive(true);
                Some((name?, value))
            })
            .map(|pair| pair.ok_or_else(|| unexpected("a credential that HTTP does not allow")))
            .transpose()?;
        Ok(Self {
            client,
            url: url.to_string(),
            credential,
        })
    }

    /// Whether the two are the same address with the same credential.
    pub fn same_as(&self, other: &Self) -> bool {
        self.url == other.url && self.credential == other.credential
    }

    pub fn has_credential(&self) -> bool {
        self.credential.is_some()
    }

    fn with_headers(
        &self,
        mut request: reqwest::RequestBuilder,
        headers: &[(String, String)],
    ) -> reqwest::RequestBuilder {
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some((name, value)) = &self.credential {
            request = request.header(name, value.clone());
        }
        request.header(USER_AGENT, format!("{}/{VERSION}", lgw_mcp::CLIENT_NAME))
    }

    /// Sends a message. The answer is read while it arrives, up to `max` bytes in all.
    pub async fn post(
        &self,
        headers: &[(String, String)],
        body: &Value,
        max: usize,
    ) -> Result<Answers, Failure> {
        let request = self
            .client
            .post(&self.url)
            .header(ACCEPT, "application/json, text/event-stream")
            .json(body);
        let response = self
            .with_headers(request, headers)
            .send()
            .await
            .map_err(|e| classify(&e))?;
        let status = response.status().as_u16();
        match status {
            300..=399 => return Err(unexpected("a redirect, which is not followed")),
            401 | 403 => return Err(Failure::Unauthorized),
            _ => {}
        }
        let events = is_event_stream(response.headers());
        Ok(Answers {
            session: session(response.headers()),
            status,
            events: (events && response.status().is_success()).then(SseSplitter::strict),
            response,
            left: max,
            ready: VecDeque::new(),
            ended: false,
        })
    }

    /// Sends a request and waits for its answer. Notifications are skipped; a request of an
    /// older server is answered, as `legacy` says it may make some.
    pub async fn request(
        &self,
        headers: &[(String, String)],
        body: &Value,
        max: usize,
        legacy: bool,
    ) -> Result<Reply, Failure> {
        self.exchange(headers, body, max, legacy, &mut |_| ()).await
    }

    /// The same, with the notifications of progress of this request: `progress` receives
    /// their `params`.
    pub async fn exchange(
        &self,
        headers: &[(String, String)],
        body: &Value,
        max: usize,
        legacy: bool,
        progress: &mut (dyn FnMut(&Map<String, Value>) + Send),
    ) -> Result<Reply, Failure> {
        let token = body.pointer("/params/_meta/progressToken");
        let mut answers = self.post(headers, body, max).await?;
        while let Some(message) = answers.next().await? {
            if let Some(result) = answer_to(&body["id"], &message) {
                return Ok(Reply {
                    session: answers.session,
                    status: answers.status,
                    result,
                });
            }
            if let Some(params) = message["params"].as_object()
                && message["method"] == "notifications/progress"
                && token.is_some_and(|t| params.get("progressToken") == Some(t))
            {
                progress(params);
            }
            if legacy && let Some(answer) = refusal(&message) {
                // The server decides what to do without it.
                let _ = self.post(headers, &answer, 0).await;
            }
        }
        Err(match answers.status {
            200..300 => unexpected("no answer to the request"),
            status => Failure::Status(status),
        })
    }

    /// Tells an older server that its session is over. It may refuse: nothing changes.
    pub async fn close(&self, headers: &[(String, String)]) {
        let request = self.client.delete(&self.url);
        let _ = self.with_headers(request, headers).send().await;
    }
}

fn is_event_stream(headers: &HeaderMap) -> bool {
    let kind = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let essence = kind.and_then(|k| k.split(';').next()).unwrap_or("").trim();
    essence.eq_ignore_ascii_case("text/event-stream")
}

/// Visible ASCII only, as the protocol asks.
fn session(headers: &HeaderMap) -> Option<String> {
    let id = headers.get(SESSION)?.to_str().ok()?;
    let valid = (1..=MAX_SESSION).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic());
    valid.then(|| id.to_string())
}

/// The answer in `message`, when it is the one to request `id`.
fn answer_to(id: &Value, message: &Value) -> Option<Answer> {
    if message.get("method").is_some() {
        return None;
    }
    let of_request = message.get("id") == Some(id);
    // A server that could not read the request answers without its id.
    let of_none = message.get("id").is_none_or(Value::is_null);
    if let Some(error) = message.get("error").and_then(Value::as_object) {
        let text = error.get("message").and_then(Value::as_str);
        return (of_request || of_none).then_some(Err(RpcError {
            code: error.get("code")?.as_i64()?,
            message: text.unwrap_or_default().to_string(),
            data: error.get("data").cloned(),
        }));
    }
    let result = message.get("result")?.as_object()?;
    of_request.then(|| Ok(result.clone()))
}

/// What the gateway answers to a request of the server: it offers nothing but `ping`.
fn refusal(message: &Value) -> Option<Value> {
    let method = message.get("method")?.as_str()?;
    let id = message.get("id").filter(|id| !id.is_null())?;
    Some(if method == "ping" {
        json!({"jsonrpc": "2.0", "id": id, "result": {}})
    } else {
        let error = json!({"code": -32601, "message": "Method not found"});
        json!({"jsonrpc": "2.0", "id": id, "error": error})
    })
}

/// The messages of one answer, in order.
pub struct Answers {
    pub session: Option<String>,
    pub status: u16,
    response: reqwest::Response,
    /// `None`: one JSON body.
    events: Option<SseSplitter>,
    left: usize,
    ready: VecDeque<Value>,
    ended: bool,
}

impl Answers {
    /// The next message, or `None` when the answer is over.
    pub async fn next(&mut self) -> Result<Option<Value>, Failure> {
        loop {
            if let Some(message) = self.ready.pop_front() {
                return Ok(Some(message));
            }
            if self.ended {
                return Ok(None);
            }
            if self.events.is_some() {
                self.read_events().await?;
            } else {
                self.read_body().await?;
            }
        }
    }

    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, Failure> {
        let Some(chunk) = self.response.chunk().await.map_err(|e| classify(&e))? else {
            self.ended = true;
            return Ok(None);
        };
        self.left = self
            .left
            .checked_sub(chunk.len())
            .ok_or(Failure::TooLarge)?;
        Ok(Some(chunk.to_vec()))
    }

    async fn read_events(&mut self) -> Result<(), Failure> {
        let Some(chunk) = self.chunk().await? else {
            return Ok(());
        };
        let splitter = self.events.as_mut().expect("an event stream");
        let events = splitter.push(&chunk).map_err(|e| match e {
            SseError::TooLarge => Failure::TooLarge,
            SseError::InvalidUtf8 => unexpected("a stream that is not UTF-8"),
        })?;
        // An event without data only marks a point of the stream.
        for event in events.iter().filter(|e| !e.data.trim().is_empty()) {
            let message = serde_json::from_str(&event.data)
                .map_err(|_| unexpected("an event that is not JSON"))?;
            self.add(message);
        }
        Ok(())
    }

    async fn read_body(&mut self) -> Result<(), Failure> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            body.extend_from_slice(&chunk);
        }
        let message = match serde_json::from_slice(&body) {
            Ok(message) => message,
            Err(_) if !(200..300).contains(&self.status) => {
                return Err(Failure::Status(self.status));
            }
            Err(_) if body.is_empty() => return Ok(()),
            Err(_) => return Err(unexpected("a body that is not JSON")),
        };
        self.add(message);
        Ok(())
    }

    /// Version 2025-03-26 may put more messages in a list.
    fn add(&mut self, message: Value) {
        match message {
            Value::Array(messages) => self.ready.extend(messages),
            message => self.ready.push_back(message),
        }
    }
}
