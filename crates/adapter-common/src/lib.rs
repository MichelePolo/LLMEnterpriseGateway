//! HTTP plumbing shared by the provider adapters.
//!
//! Every failure becomes a [`CanonicalError`] whose category and `retryable` flag let the
//! router decide whether to fall back (`fallback_on` in the route). Upstream response
//! headers are never handed back: callers only get bodies and parsed events, so nothing
//! from the provider (organization ids, key names, rate limits) can leak to a client.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eventsource_stream::Eventsource;
use futures::{Stream, StreamExt};
use lgw_canonical::{CanonicalError, ErrorCategory, ProviderErrorDetail, ProviderFamily};
use lgw_egress::{Refusal, Rules};
use lgw_spi::{RawBody, RawResponse};
use serde_json::Value;

/// `provider.code` of a connection failure (route condition `connect_error`).
pub const CONNECT_ERROR: &str = "connect_error";

/// `provider.code` of a connection the egress rules refused (ADR-0038). For `fallback_on`
/// it counts as `connect_error`.
pub const EGRESS_DENIED: &str = "egress_denied";

/// One SSE event from the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Stream of SSE events with the stream timeouts applied.
pub type SseStream = Pin<Box<dyn Stream<Item = Result<SseEvent, CanonicalError>> + Send>>;

/// HTTP clients keyed by connect timeout (reqwest sets it per client) and, with egress
/// rules, by port, reused across requests so that connections are pooled. Redirects are
/// never followed.
#[derive(Debug, Default)]
pub struct HttpClients {
    clients: Mutex<HashMap<(u64, u16), reqwest::Client>>,
    direct: bool,
    rules: Option<Rules>,
}

impl HttpClients {
    /// Clients for servers chosen by an organization admin (ADR-0038). They ignore the
    /// proxy of the environment, which would connect in their place; with `rules` they
    /// connect only to the addresses the egress rules allow, checked at every connection.
    pub fn direct(rules: Option<Rules>) -> Self {
        Self {
            direct: true,
            rules,
            ..Self::default()
        }
    }

    /// Client with this connect timeout, without egress rules: for the sidecars.
    pub fn get(&self, connect_ms: u64) -> reqwest::Client {
        self.cached(connect_ms, 0, false)
    }

    /// Client for a request to `url`. With egress rules a host written as an IP address
    /// is checked here, because no resolver sees it; a name is checked by the resolver of
    /// the client, at every connection.
    pub fn client(
        &self,
        connect_ms: u64,
        url: &str,
        family: ProviderFamily,
    ) -> Result<reqwest::Client, CanonicalError> {
        let Some(rules) = &self.rules else {
            return Ok(self.get(connect_ms));
        };
        let parsed = reqwest::Url::parse(url).map_err(|_| invalid_address(family))?;
        let port = rules.check_url(&parsed).map_err(|r| match r {
            Refusal::Denied(why) => egress_denied(&why, family),
            Refusal::Invalid(_) | Refusal::Unresolved(_) => invalid_address(family),
        })?;
        Ok(self.cached(connect_ms, port, true))
    }

    fn cached(&self, connect_ms: u64, port: u16, with_rules: bool) -> reqwest::Client {
        let mut map = self.clients.lock().expect("client cache poisoned");
        map.entry((connect_ms, port))
            .or_insert_with(|| {
                let mut b = reqwest::Client::builder()
                    .connect_timeout(Duration::from_millis(connect_ms))
                    .redirect(reqwest::redirect::Policy::none());
                if self.direct {
                    b = b.no_proxy();
                }
                if let (true, Some(rules)) = (with_rules, &self.rules) {
                    b = b.dns_resolver(Arc::new(rules.resolver(port)));
                }
                b.build().expect("HTTP client")
            })
            .clone()
    }
}

/// What every request to one provider carries besides its body, and what its response
/// headers must show. The adapter builds it from the deployment (the credential in the form
/// it sends it, the static headers); the code it shares with other adapters applies it, so
/// that code knows nothing of the credential's form. `Debug` lists header names only.
#[derive(Clone)]
pub struct Upstream {
    family: ProviderFamily,
    headers: reqwest::header::HeaderMap,
    expect: Option<Expected>,
}

#[derive(Clone)]
struct Expected {
    header: &'static str,
    value: &'static str,
    code: &'static str,
    message: &'static str,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("expect", &self.expect.as_ref().map(|e| e.header))
            .finish()
    }
}

impl Upstream {
    /// Nothing added, nothing checked; `family` labels the errors of [`Upstream::header`].
    pub fn new(family: ProviderFamily) -> Self {
        Self {
            family,
            headers: reqwest::header::HeaderMap::new(),
            expect: None,
        }
    }

    /// Adds a header to every request. A `secret` value is marked sensitive, so the HTTP
    /// stack never prints it. A name or value that HTTP does not allow is a provider
    /// configuration error, and its value is not quoted.
    pub fn header(mut self, name: &str, value: &str, secret: bool) -> Result<Self, CanonicalError> {
        let invalid = || {
            error(
                ErrorCategory::ProviderError,
                false,
                format!("the provider's header {name} is not a valid HTTP header"),
                self.family,
            )
        };
        let name =
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
        let mut value = reqwest::header::HeaderValue::from_str(value).map_err(|_| invalid())?;
        value.set_sensitive(secret);
        self.headers.insert(name, value);
        Ok(self)
    }

    /// Requires `header: value` on every successful response. Checked on the headers, before
    /// the body or the stream is read: a response without it is dropped and the call fails
    /// with a provider error whose code is `code`.
    pub fn require(
        mut self,
        header: &'static str,
        value: &'static str,
        code: &'static str,
        message: &'static str,
    ) -> Self {
        self.expect = Some(Expected {
            header,
            value,
            code,
            message,
        });
        self
    }

    /// `rb` with the headers, which replace any of the same name.
    pub fn apply(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        rb.headers(self.headers.clone())
    }

    /// [`send`] with the headers applied and the response headers checked.
    pub async fn send(
        &self,
        rb: reqwest::RequestBuilder,
        first_byte: Duration,
        family: ProviderFamily,
    ) -> Result<reqwest::Response, CanonicalError> {
        let resp = send(self.apply(rb), first_byte, family).await?;
        let Some(e) = &self.expect else {
            return Ok(resp);
        };
        let found = resp.headers().get(e.header).and_then(|v| v.to_str().ok());
        if found == Some(e.value) {
            return Ok(resp);
        }
        tracing::error!(header = e.header, found = ?found, code = e.code, "{}", e.message);
        let mut err = error(ErrorCategory::ProviderError, false, e.message, family);
        if let Some(p) = err.provider.as_mut() {
            p.http_status = Some(resp.status().as_u16());
            p.code = Some(e.code.to_string());
        }
        Err(err)
    }
}

fn error(
    category: ErrorCategory,
    retryable: bool,
    message: impl Into<String>,
    family: ProviderFamily,
) -> CanonicalError {
    CanonicalError {
        category,
        retryable,
        retry_after: None,
        message: message.into(),
        field: None,
        code: None,
        provider: Some(Box::new(ProviderErrorDetail {
            family: Some(family),
            http_status: None,
            code: None,
            body: None,
        })),
    }
}

/// Error for a connection the egress rules refused. The reason, with the address, goes to
/// the log; the client gets the message of a failed connection, without network details.
pub fn egress_denied(reason: &str, family: ProviderFamily) -> CanonicalError {
    tracing::warn!(reason, family = ?family, "connection refused by the egress rules");
    let mut err = error(
        ErrorCategory::ProviderError,
        true,
        "cannot connect to the provider",
        family,
    );
    if let Some(p) = err.provider.as_mut() {
        p.code = Some(EGRESS_DENIED.into());
    }
    err
}

/// Error for a provider address that is not a valid URL: a configuration problem, logged.
fn invalid_address(family: ProviderFamily) -> CanonicalError {
    tracing::error!(family = ?family, "the provider address is not a valid http or https URL");
    error(
        ErrorCategory::ProviderError,
        false,
        "the provider address is not valid: a gateway configuration problem",
        family,
    )
}

/// Error for a transport failure (no HTTP response).
pub fn transport_error(e: &reqwest::Error, family: ProviderFamily) -> CanonicalError {
    if let Some(d) = lgw_egress::denied(e) {
        egress_denied(&d.0, family)
    } else if e.is_timeout() {
        error(
            ErrorCategory::Timeout,
            true,
            "timeout towards the provider",
            family,
        )
    } else if e.is_connect() {
        let mut err = error(
            ErrorCategory::ProviderError,
            true,
            "cannot connect to the provider",
            family,
        );
        if let Some(p) = err.provider.as_mut() {
            p.code = Some(CONNECT_ERROR.into());
        }
        err
    } else {
        // The details (and the upstream URL) stay in the server logs, never in the message
        // the client receives.
        tracing::warn!(error = %e, family = ?family, "transport error towards the provider");
        error(
            ErrorCategory::ProviderError,
            true,
            "transport error towards the provider",
            family,
        )
    }
}

/// Error for a non-2xx response. `body` is kept in `provider` for diagnosis and never
/// rendered to the client. The provider's own message reaches the client only for errors
/// the client can fix (invalid requests); for the others it may name the gateway's upstream
/// account (rate limits, refused credentials), so the client gets a generic message.
pub fn provider_error(
    status: u16,
    body: &[u8],
    retry_after: Option<u64>,
    family: ProviderFamily,
) -> CanonicalError {
    let json: Option<Value> = serde_json::from_slice(body).ok();
    let message = json
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .or_else(|| v.get("error"))
        })
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("provider returned HTTP {status}"));
    let code = json
        .as_ref()
        .and_then(|v| {
            v.pointer("/error/type")
                .or_else(|| v.pointer("/error/code"))
        })
        .and_then(Value::as_str)
        .map(str::to_string);
    let (category, retryable) = match status {
        400 | 404 | 409 | 413 | 422 => (ErrorCategory::InvalidRequest, false),
        // The gateway's own credentials were refused: nothing the client can fix.
        401 | 403 => (ErrorCategory::ProviderError, false),
        408 | 504 => (ErrorCategory::Timeout, true),
        429 => (ErrorCategory::RateLimited, true),
        503 | 529 => (ErrorCategory::ProviderOverloaded, true),
        _ => (ErrorCategory::ProviderError, status >= 500),
    };
    let message = match category {
        ErrorCategory::InvalidRequest => message,
        ErrorCategory::RateLimited => "the provider is rate limiting the gateway".to_string(),
        ErrorCategory::ProviderOverloaded => "the provider is overloaded".to_string(),
        ErrorCategory::Timeout => "timeout towards the provider".to_string(),
        _ => {
            tracing::warn!(status, message = %message, family = ?family, "provider error");
            format!("the provider returned HTTP {status}")
        }
    };
    CanonicalError {
        category,
        retryable,
        retry_after,
        message,
        field: None,
        code: None,
        provider: Some(Box::new(ProviderErrorDetail {
            family: Some(family),
            http_status: Some(status),
            code,
            body: json,
        })),
    }
}

/// Sends a request and waits for the response headers at most `first_byte`. Non-2xx
/// responses are read and turned into errors.
pub async fn send(
    rb: reqwest::RequestBuilder,
    first_byte: Duration,
    family: ProviderFamily,
) -> Result<reqwest::Response, CanonicalError> {
    let resp = match tokio::time::timeout(first_byte, rb.send()).await {
        Err(_) => {
            return Err(error(
                ErrorCategory::Timeout,
                true,
                "no response from the provider in time",
                family,
            ));
        }
        Ok(Err(e)) => return Err(transport_error(&e, family)),
        Ok(Ok(r)) => r,
    };
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let retry_after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let body = resp.bytes().await.unwrap_or_default();
    Err(provider_error(status.as_u16(), &body, retry_after, family))
}

/// Reads a JSON body within `deadline`.
pub async fn json_body(
    resp: reqwest::Response,
    deadline: Duration,
    family: ProviderFamily,
) -> Result<Value, CanonicalError> {
    match tokio::time::timeout(deadline, resp.bytes()).await {
        Err(_) => Err(error(
            ErrorCategory::Timeout,
            true,
            "the provider response took too long",
            family,
        )),
        Ok(Err(e)) => Err(transport_error(&e, family)),
        Ok(Ok(b)) => serde_json::from_slice(&b).map_err(|e| {
            error(
                ErrorCategory::ProviderError,
                false,
                format!("invalid JSON from the provider: {e}"),
                family,
            )
        }),
    }
}

/// SSE events of a streaming response, cut when the provider stays silent longer than
/// `idle` or the whole stream exceeds `total`.
pub fn sse(
    resp: reqwest::Response,
    idle: Duration,
    total: Duration,
    family: ProviderFamily,
) -> SseStream {
    let deadline = tokio::time::Instant::now() + total;
    let mut events = resp.bytes_stream().eventsource();
    Box::pin(async_stream_lite(move |tx| async move {
        loop {
            let wait = idle.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
            match tokio::time::timeout(wait, events.next()).await {
                Err(_) => {
                    let _ = tx
                        .send(Err(error(
                            ErrorCategory::Timeout,
                            false,
                            "the provider stream stalled or exceeded the total timeout",
                            family,
                        )))
                        .await;
                    return;
                }
                Ok(None) => return,
                Ok(Some(Err(e))) => {
                    tracing::warn!(error = %e, family = ?family, "broken provider stream");
                    let _ = tx
                        .send(Err(error(
                            ErrorCategory::ProviderError,
                            false,
                            "broken provider stream",
                            family,
                        )))
                        .await;
                    return;
                }
                Ok(Some(Ok(ev))) => {
                    if tx
                        .send(Ok(SseEvent {
                            event: ev.event,
                            data: ev.data,
                        }))
                        .await
                        .is_err()
                    {
                        // The consumer dropped the stream: stop reading, which closes the
                        // upstream connection.
                        return;
                    }
                }
            }
        }
    }))
}

/// Faithful mode: the provider's body as it is. A stream (`text/event-stream`) is passed on
/// chunk by chunk with the stream timeouts; any other body is read whole within `total`.
pub async fn raw_body(
    resp: reqwest::Response,
    idle: Duration,
    total: Duration,
    family: ProviderFamily,
) -> Result<RawResponse, CanonicalError> {
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    if !content_type.starts_with("text/event-stream") {
        let bytes = match tokio::time::timeout(total, resp.bytes()).await {
            Err(_) => {
                return Err(error(
                    ErrorCategory::Timeout,
                    true,
                    "the provider response took too long",
                    family,
                ));
            }
            Ok(Err(e)) => return Err(transport_error(&e, family)),
            Ok(Ok(b)) => b,
        };
        return Ok(RawResponse {
            content_type,
            body: RawBody::Full(bytes),
        });
    }
    let deadline = tokio::time::Instant::now() + total;
    let mut chunks = resp.bytes_stream();
    let stream = async_stream_lite(move |tx| async move {
        loop {
            let wait = idle.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
            let item = match tokio::time::timeout(wait, chunks.next()).await {
                Err(_) => Err(error(
                    ErrorCategory::Timeout,
                    false,
                    "the provider stream stalled or exceeded the total timeout",
                    family,
                )),
                Ok(None) => return,
                Ok(Some(Err(e))) => {
                    tracing::warn!(error = %e, family = ?family, "broken provider stream");
                    Err(error(
                        ErrorCategory::ProviderError,
                        false,
                        "broken provider stream",
                        family,
                    ))
                }
                Ok(Some(Ok(b))) => Ok(b),
            };
            let last = item.is_err();
            if tx.send(item).await.is_err() || last {
                return;
            }
        }
    });
    Ok(RawResponse {
        content_type,
        body: RawBody::Stream(Box::pin(stream)),
    })
}

/// Splits a byte stream into SSE events incrementally, for reading a stream that is
/// relayed unchanged (faithful mode). Only `event:` and `data:` lines matter here.
#[derive(Debug, Default)]
pub struct SseSplitter {
    buf: Vec<u8>,
}

impl SseSplitter {
    /// Feeds a chunk; returns the events it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = vec![];
        while let Some((end, sep)) = find_event_end(&self.buf) {
            let raw: Vec<u8> = self.buf.drain(..end + sep).collect();
            let text = String::from_utf8_lossy(&raw[..end]);
            let mut ev = SseEvent {
                event: String::new(),
                data: String::new(),
            };
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("event:") {
                    ev.event = v.trim_start().to_string();
                } else if let Some(v) = line.strip_prefix("data:") {
                    if !ev.data.is_empty() {
                        ev.data.push('\n');
                    }
                    ev.data.push_str(v.strip_prefix(' ').unwrap_or(v));
                }
            }
            if !ev.data.is_empty() || !ev.event.is_empty() {
                out.push(ev);
            }
        }
        out
    }
}

/// Position and length of the first blank-line separator (`\n\n` or `\r\n\r\n`).
fn find_event_end(buf: &[u8]) -> Option<(usize, usize)> {
    (0..buf.len()).find_map(|i| {
        if buf[i..].starts_with(b"\n\n") {
            Some((i, 2))
        } else if buf[i..].starts_with(b"\r\n\r\n") {
            Some((i, 4))
        } else {
            None
        }
    })
}

/// Minimal generator: runs `f` in a task feeding a bounded channel. Dropping the
/// returned stream drops the receiver, which ends the task at its next send.
fn async_stream_lite<T, F, Fut>(f: F) -> impl Stream<Item = T> + Send
where
    T: Send + 'static,
    F: FnOnce(tokio::sync::mpsc::Sender<T>) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    let task = tokio::spawn(f(tx));
    let guard = AbortOnDrop(task);
    futures::stream::unfold((rx, guard), |(mut rx, guard)| async move {
        rx.recv().await.map(|v| (v, (rx, guard)))
    })
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_categories() {
        let e = provider_error(
            429,
            br#"{"error":{"message":"slow down","type":"rate_limit_error"}}"#,
            Some(7),
            ProviderFamily::Anthropic,
        );
        assert_eq!(
            (e.category, e.retryable, e.retry_after),
            (ErrorCategory::RateLimited, true, Some(7))
        );
        // Rate-limit messages can name the gateway's upstream account: never passed on.
        assert_eq!(e.message, "the provider is rate limiting the gateway");
        assert_eq!(
            e.provider.as_ref().unwrap().code.as_deref(),
            Some("rate_limit_error")
        );
        let e = provider_error(
            400,
            br#"{"error":{"message":"max_tokens is too large"}}"#,
            None,
            ProviderFamily::Anthropic,
        );
        assert_eq!(
            e.message, "max_tokens is too large",
            "client-fixable errors keep the provider's message"
        );
        let e = provider_error(400, b"not json", None, ProviderFamily::OpenaiCompatible);
        assert_eq!(
            (e.category, e.retryable),
            (ErrorCategory::InvalidRequest, false)
        );
        let e = provider_error(529, b"{}", None, ProviderFamily::Anthropic);
        assert_eq!(e.category, ErrorCategory::ProviderOverloaded);
        let e = provider_error(
            401,
            br#"{"error":{"message":"invalid x-api-key for org abc"}}"#,
            None,
            ProviderFamily::Openai,
        );
        assert_eq!(
            (e.category, e.retryable),
            (ErrorCategory::ProviderError, false)
        );
        assert_eq!(e.message, "the provider returned HTTP 401");
    }

    #[test]
    fn sse_splitter_handles_split_chunks() {
        let mut s = SseSplitter::default();
        assert!(s.push(b"event: ping\ndata: {\"type\"").is_empty());
        let evs = s.push(b":\"ping\"}\n\nevent: message_stop\r\ndata: {}\r\n\r\nda");
        assert_eq!(
            evs,
            vec![
                SseEvent {
                    event: "ping".into(),
                    data: "{\"type\":\"ping\"}".into()
                },
                SseEvent {
                    event: "message_stop".into(),
                    data: "{}".into()
                },
            ]
        );
        assert_eq!(s.push(b"ta: x\n\n")[0].data, "x");
    }
}
