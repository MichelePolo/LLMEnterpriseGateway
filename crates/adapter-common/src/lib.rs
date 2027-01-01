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

use futures::{Stream, StreamExt};
use lgw_canonical::{CanonicalError, ErrorCategory, ProviderErrorDetail, ProviderFamily};
use lgw_egress::outbound::{Outbound, ProxyFailure, Route, proxy_failure};
use lgw_egress::{Refusal, Rules};
use lgw_spi::{RawBody, RawResponse};
use serde_json::Value;

/// `provider.code` of a connection failure (route condition `connect_error`).
pub const CONNECT_ERROR: &str = "connect_error";

/// `provider.code` of a connection the egress rules refused (ADR-0038). For `fallback_on`
/// it counts as `connect_error`.
pub const EGRESS_DENIED: &str = "egress_denied";

/// `provider.code` when the corporate proxy of the installation does not answer (ADR-0067).
pub const PROXY_UNREACHABLE: &str = "proxy_unreachable";

/// `provider.code` when the proxy refused the destination, or our credentials.
pub const PROXY_REFUSED: &str = "proxy_refused";

/// Whether `code` says that no connection to the provider was made, so that the request
/// never left: for `fallback_on` they are all `connect_error`.
pub fn never_connected(code: &str) -> bool {
    matches!(
        code,
        CONNECT_ERROR | EGRESS_DENIED | PROXY_UNREACHABLE | PROXY_REFUSED
    )
}

/// Largest provider body read whole (a response that is not a stream): 64 MiB, twice the
/// largest request the gateway accepts. A node shared by many organizations must not hold
/// whatever a provider sends.
pub const MAX_RESPONSE_BYTES: usize = 64 << 20;

/// Largest SSE event of a provider stream, line ends excluded: 16 MiB. Deltas are small;
/// a whole tool call or an image in one event stays far below.
pub const MAX_EVENT_BYTES: usize = 16 << 20;

/// Largest part of an error body read: the message is at the start, the rest stays unread.
const MAX_ERROR_BYTES: usize = 64 << 10;

/// One SSE event from the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Stream of SSE events with the stream timeouts applied.
pub type SseStream = Pin<Box<dyn Stream<Item = Result<SseEvent, CanonicalError>> + Send>>;

/// HTTP clients keyed by connect timeout (reqwest sets it per client) and, with egress
/// rules, by way, reused across requests so that connections are pooled. They ignore the
/// proxy of the environment and never follow redirects.
#[derive(Debug, Default)]
pub struct HttpClients {
    clients: Mutex<HashMap<(u64, Option<Route>), reqwest::Client>>,
    rules: Option<Rules>,
}

impl HttpClients {
    /// Clients for servers chosen by an organization admin: they go only where the rules
    /// allow (ADR-0038), directly or through the proxy of the installation (ADR-0067).
    pub fn with_rules(rules: Rules) -> Self {
        Self {
            rules: Some(rules),
            ..Self::default()
        }
    }

    /// Client with this connect timeout, without egress rules: for the sidecars.
    pub fn get(&self, connect_ms: u64) -> reqwest::Client {
        self.cached(connect_ms, None)
    }

    /// Client for a request to `url`. With egress rules a host written as an IP address
    /// is checked here, because no resolver sees it; a name is checked by the resolver of
    /// a direct client, at every connection.
    pub async fn client(
        &self,
        connect_ms: u64,
        url: &str,
        family: ProviderFamily,
    ) -> Result<reqwest::Client, CanonicalError> {
        let client = self.checked(connect_ms, url).await;
        client.map_err(|r| match r {
            Refusal::Denied(why) => egress_denied(&why, family),
            Refusal::Invalid(_) | Refusal::Unresolved(_) => invalid_address(family),
        })
    }

    /// The same, for a server that is not a provider.
    pub async fn checked(&self, connect_ms: u64, url: &str) -> Result<reqwest::Client, Refusal> {
        let Some(rules) = &self.rules else {
            return Ok(self.get(connect_ms));
        };
        let parsed = reqwest::Url::parse(url).map_err(|_| Refusal::Invalid("not a valid URL"))?;
        let route = rules.route(&parsed).await?;
        Ok(self.cached(connect_ms, Some(route)))
    }

    /// [`HttpClients::checked`] without choosing the way: a client to compare, not to call
    /// with. Nothing is allowed that [`HttpClients::checked`] refuses for its address.
    pub fn unrouted(&self, connect_ms: u64, url: &str) -> Result<reqwest::Client, Refusal> {
        if let Some(rules) = &self.rules {
            let parsed =
                reqwest::Url::parse(url).map_err(|_| Refusal::Invalid("not a valid URL"))?;
            let port = rules.check_url(&parsed)?;
            return Ok(self.cached(connect_ms, Some(Route::Direct(port))));
        }
        Ok(self.get(connect_ms))
    }

    /// The client of `route`, or of a sidecar without one.
    fn cached(&self, connect_ms: u64, route: Option<Route>) -> reqwest::Client {
        let mut map = self.clients.lock().expect("client cache poisoned");
        map.entry((connect_ms, route.clone()))
            .or_insert_with(|| {
                let outbound = match &self.rules {
                    Some(rules) => rules.outbound().clone(),
                    None => Outbound::installed(),
                };
                let b = match (&route, &self.rules) {
                    (Some(Route::Proxy), _) => outbound.proxied(),
                    (Some(Route::Direct(port)), Some(rules)) => outbound
                        .direct()
                        .dns_resolver(Arc::new(rules.resolver(*port))),
                    _ => outbound.direct(),
                };
                b.connect_timeout(Duration::from_millis(connect_ms))
                    .build()
                    .expect("HTTP client")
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
    trace: bool,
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
            .field("trace", &self.trace)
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
            trace: false,
        }
    }

    /// Adds the W3C trace context of the current span (`traceparent`, `tracestate`) to every
    /// request, so that a proxy which records traces, such as the Bifrost sidecar, joins the
    /// gateway's trace (docs/observability.md). Nothing is added while the node exports no
    /// traces: there is no propagator and no span context then.
    pub fn propagate_trace(mut self) -> Self {
        self.trace = true;
        self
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

    /// `rb` with the headers, which replace any of the same name, and the trace context
    /// when [`Upstream::propagate_trace`] asked for it.
    pub fn apply(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let rb = rb.headers(self.headers.clone());
        if !self.trace {
            return rb;
        }
        trace_context()
            .into_iter()
            .fold(rb, |rb, (k, v)| rb.header(k, v))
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

/// The headers that carry the current span's context, written by the global propagator: the
/// node installs the W3C one only when it exports traces, so otherwise this is empty.
fn trace_context() -> HashMap<String, String> {
    use tracing_opentelemetry::OpenTelemetrySpanExt as _;
    let cx = tracing::Span::current().context();
    let mut headers = HashMap::new();
    opentelemetry::global::get_text_map_propagator(|p| p.inject_context(&cx, &mut headers));
    headers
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
    not_connected(EGRESS_DENIED, family)
}

/// Error for a connection that was not made: to the client they are all the same.
pub fn not_connected(code: &str, family: ProviderFamily) -> CanonicalError {
    let mut err = error(
        ErrorCategory::ProviderError,
        true,
        "cannot connect to the provider",
        family,
    );
    if let Some(p) = err.provider.as_mut() {
        p.code = Some(code.into());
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
    } else if let Some(failure) = proxy_failure(e) {
        // Which proxy, and that there is one, stays in the log.
        tracing::warn!(error = ?e, family = ?family, "the outbound proxy made no connection to the provider");
        let code = match failure {
            ProxyFailure::Unreachable => PROXY_UNREACHABLE,
            ProxyFailure::Refused => PROXY_REFUSED,
        };
        not_connected(code, family)
    } else if e.is_timeout() {
        error(
            ErrorCategory::Timeout,
            true,
            "timeout towards the provider",
            family,
        )
    } else if e.is_connect() {
        not_connected(CONNECT_ERROR, family)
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
    let body = tokio::time::timeout(first_byte, read_prefix(resp, MAX_ERROR_BYTES))
        .await
        .unwrap_or_default();
    Err(provider_error(status.as_u16(), &body, retry_after, family))
}

/// Why a body was not read whole.
enum Cut {
    TooLarge,
    Transport(reqwest::Error),
}

/// The body, if it is at most `max` bytes: the announced length is checked first, then
/// the bytes as they arrive, so a larger body is never held.
async fn read_capped(mut resp: reqwest::Response, max: usize) -> Result<bytes::Bytes, Cut> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err(Cut::TooLarge);
    }
    let mut body = bytes::BytesMut::new();
    while let Some(chunk) = resp.chunk().await.map_err(Cut::Transport)? {
        if body.len() + chunk.len() > max {
            return Err(Cut::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

/// The first `max` bytes of the body, or what arrived before a failure.
async fn read_prefix(mut resp: reqwest::Response, max: usize) -> bytes::Bytes {
    let mut body = bytes::BytesMut::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let room = max - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() == max {
            break;
        }
    }
    body.freeze()
}

/// A body read whole within `deadline`, at most [`MAX_RESPONSE_BYTES`].
async fn read_body(
    resp: reqwest::Response,
    deadline: Duration,
    family: ProviderFamily,
) -> Result<bytes::Bytes, CanonicalError> {
    match tokio::time::timeout(deadline, read_capped(resp, MAX_RESPONSE_BYTES)).await {
        Err(_) => Err(error(
            ErrorCategory::Timeout,
            true,
            "the provider response took too long",
            family,
        )),
        Ok(Err(Cut::Transport(e))) => Err(transport_error(&e, family)),
        Ok(Err(Cut::TooLarge)) => Err(too_large("the provider response exceeds 64 MiB", family)),
        Ok(Ok(b)) => Ok(b),
    }
}

/// Error for a response over a size limit. Not retryable: the provider may have charged it.
pub fn too_large(message: &str, family: ProviderFamily) -> CanonicalError {
    tracing::warn!(family = ?family, message, "provider response over a size limit");
    error(ErrorCategory::ProviderError, false, message, family)
}

/// Error for a stream event over [`MAX_EVENT_BYTES`].
pub fn event_too_large(family: ProviderFamily) -> CanonicalError {
    too_large("a provider stream event exceeds 16 MiB", family)
}

/// Reads a JSON body within `deadline`, at most [`MAX_RESPONSE_BYTES`].
pub async fn json_body(
    resp: reqwest::Response,
    deadline: Duration,
    family: ProviderFamily,
) -> Result<Value, CanonicalError> {
    let b = read_body(resp, deadline, family).await?;
    serde_json::from_slice(&b).map_err(|e| {
        error(
            ErrorCategory::ProviderError,
            false,
            format!("invalid JSON from the provider: {e}"),
            family,
        )
    })
}

/// SSE events of a streaming response, cut when the provider stays silent longer than
/// `idle`, the whole stream exceeds `total` or an event exceeds [`MAX_EVENT_BYTES`].
pub fn sse(
    resp: reqwest::Response,
    idle: Duration,
    total: Duration,
    family: ProviderFamily,
) -> SseStream {
    let deadline = tokio::time::Instant::now() + total;
    let mut chunks = resp.bytes_stream();
    Box::pin(async_stream_lite(move |tx| async move {
        let mut parser = SseSplitter::strict();
        loop {
            let wait = idle.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
            let chunk = match tokio::time::timeout(wait, chunks.next()).await {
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
                    let _ = tx.send(Err(broken_stream(family))).await;
                    return;
                }
                Ok(Some(Ok(chunk))) => chunk,
            };
            let events = match parser.push(&chunk) {
                Ok(events) => events,
                Err(SseError::TooLarge) => {
                    let _ = tx.send(Err(event_too_large(family))).await;
                    return;
                }
                Err(SseError::InvalidUtf8) => {
                    tracing::warn!(family = ?family, "provider stream that is not UTF-8");
                    let _ = tx.send(Err(broken_stream(family))).await;
                    return;
                }
            };
            for ev in events {
                if tx.send(Ok(ev)).await.is_err() {
                    // The consumer dropped the stream: stop reading, which closes the
                    // upstream connection.
                    return;
                }
            }
        }
    }))
}

fn broken_stream(family: ProviderFamily) -> CanonicalError {
    error(
        ErrorCategory::ProviderError,
        false,
        "broken provider stream",
        family,
    )
}

/// Faithful mode: the provider's body as it is. A stream (`text/event-stream`) is passed on
/// chunk by chunk with the stream timeouts (whoever parses it uses [`SseSplitter`], which
/// bounds its events); any other body is read whole within `total`, at most
/// [`MAX_RESPONSE_BYTES`].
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
        let bytes = read_body(resp, total, family).await?;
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
                    Err(broken_stream(family))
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

/// Why [`SseSplitter::push`] failed. After a failure the splitter is not used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SseError {
    /// An event over [`MAX_EVENT_BYTES`].
    TooLarge,
    /// A line that is not UTF-8, with [`SseSplitter::strict`].
    InvalidUtf8,
}

/// Splits a byte stream into SSE events incrementally, after the WHATWG rules for the
/// fields the gateway reads: a line ends with CRLF, LF or CR, even when split between
/// chunks; a blank line ends an event; `event` and `data` count, comments and the other
/// fields are skipped; an event without data is not one. Each byte is looked at once,
/// and an event holds at most [`MAX_EVENT_BYTES`]. Used for provider streams, translated
/// ([`sse`]) or relayed unchanged (faithful mode), and for captured streams.
#[derive(Debug, Default)]
pub struct SseSplitter {
    /// The line being read, without its end.
    line: Vec<u8>,
    event: String,
    /// Every `data` value, each followed by LF.
    data: String,
    /// Bytes of the event being read, line ends excluded.
    size: usize,
    /// The last byte was a CR: an LF right after it ends no other line.
    after_cr: bool,
    /// A line has ended: a byte order mark is skipped only at the start.
    started: bool,
    /// Lines that are not UTF-8 fail instead of being read with replacement characters.
    strict: bool,
}

impl SseSplitter {
    /// A splitter that fails on a line that is not UTF-8 (the default replaces the bad
    /// bytes, for streams that are relayed anyway).
    pub fn strict() -> Self {
        Self {
            strict: true,
            ..Self::default()
        }
    }

    /// Feeds a chunk; returns the events it completed.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, SseError> {
        let mut out = vec![];
        let mut rest = chunk;
        while let Some((&first, tail)) = rest.split_first() {
            if std::mem::take(&mut self.after_cr) && first == b'\n' {
                rest = tail;
                continue;
            }
            match rest.iter().position(|&b| b == b'\n' || b == b'\r') {
                None => {
                    self.take(rest)?;
                    break;
                }
                Some(i) => {
                    self.take(&rest[..i])?;
                    self.after_cr = rest[i] == b'\r';
                    rest = &rest[i + 1..];
                    self.end_line(&mut out)?;
                }
            }
        }
        Ok(out)
    }

    /// Nothing of the next event has come yet.
    fn between_events(&self) -> bool {
        self.size == 0
    }

    fn take(&mut self, bytes: &[u8]) -> Result<(), SseError> {
        self.size += bytes.len();
        if self.size > MAX_EVENT_BYTES {
            return Err(SseError::TooLarge);
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn end_line(&mut self, out: &mut Vec<SseEvent>) -> Result<(), SseError> {
        let mut line = std::mem::take(&mut self.line);
        let mut l = line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            l = l.strip_prefix("\u{feff}".as_bytes()).unwrap_or(l);
        }
        if l.is_empty() {
            self.size = 0;
            let event = std::mem::take(&mut self.event);
            let mut data = std::mem::take(&mut self.data);
            if data.pop().is_some() {
                out.push(SseEvent {
                    event: if event.is_empty() {
                        "message".into()
                    } else {
                        event
                    },
                    data,
                });
            }
        } else if l[0] != b':' {
            let (name, value) = match l.iter().position(|&b| b == b':') {
                Some(i) => {
                    let v = &l[i + 1..];
                    (&l[..i], v.strip_prefix(b" ").unwrap_or(v))
                }
                None => (l, &b""[..]),
            };
            match name {
                b"event" => self.event = self.text(value)?,
                b"data" => {
                    let value = self.text(value)?;
                    self.data.push_str(&value);
                    self.data.push('\n');
                }
                _ => {}
            }
        }
        line.clear();
        self.line = line;
        Ok(())
    }

    fn text(&self, bytes: &[u8]) -> Result<String, SseError> {
        match std::str::from_utf8(bytes) {
            Ok(s) => Ok(s.to_string()),
            Err(_) if self.strict => Err(SseError::InvalidUtf8),
            Err(_) => Ok(String::from_utf8_lossy(bytes).into_owned()),
        }
    }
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

/// The bytes of one event as they came, and what they say. `None` for a comment.
pub type WholeEvent = (Vec<u8>, Option<SseEvent>);

/// Splits a stream into its events, each with the bytes it came in: for a relay that looks
/// at an event before passing it on. Put together again, the bytes are those of the stream.
#[derive(Debug, Default)]
pub struct WholeEvents {
    splitter: SseSplitter,
    /// The bytes since the last event.
    raw: Vec<u8>,
}

impl WholeEvents {
    /// Feeds a chunk; returns what it completed. A comment, or an event without data, has
    /// only its bytes.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<WholeEvent>, SseError> {
        let mut out = vec![];
        let mut rest = chunk;
        while !rest.is_empty() {
            let mut end = rest
                .iter()
                .position(|b| matches!(b, b'\n' | b'\r'))
                .map_or(rest.len(), |i| i + 1);
            if rest[..end].ends_with(b"\r") && rest.get(end) == Some(&b'\n') {
                end += 1;
            }
            let (line, tail) = rest.split_at(end);
            rest = tail;
            let event = self.splitter.push(line)?.pop();
            self.raw.extend_from_slice(line);
            if self.splitter.between_events() {
                out.push((std::mem::take(&mut self.raw), event));
            }
        }
        Ok(out)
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

    fn ev(event: &str, data: &str) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
        }
    }

    #[test]
    fn sse_splitter_handles_split_chunks() {
        let mut s = SseSplitter::default();
        assert!(s.push(b"event: ping\ndata: {\"type\"").unwrap().is_empty());
        let evs = s
            .push(b":\"ping\"}\n\nevent: message_stop\r\ndata: {}\r\n\r\nda")
            .unwrap();
        assert_eq!(
            evs,
            vec![ev("ping", "{\"type\":\"ping\"}"), ev("message_stop", "{}")]
        );
        assert_eq!(s.push(b"ta: x\n\n").unwrap(), vec![ev("message", "x")]);
        // A character split between chunks is read whole.
        let e = "data: è\n\n".as_bytes();
        assert!(s.push(&e[..7]).unwrap().is_empty());
        assert_eq!(s.push(&e[7..]).unwrap(), vec![ev("message", "è")]);
    }

    #[test]
    fn a_line_ends_with_crlf_lf_or_cr_even_split_between_chunks() {
        let mut s = SseSplitter::default();
        // A CRLF split in two is one line end: no blank line, no early event.
        assert!(s.push(b"data: a\r").unwrap().is_empty());
        assert!(s.push(b"\n").unwrap().is_empty());
        assert_eq!(s.push(b"\r\n").unwrap(), vec![ev("message", "a")]);
        assert_eq!(
            s.push(b"data: b\r\rdata: c\n\ndata: d\n\r\n").unwrap(),
            vec![ev("message", "b"), ev("message", "c"), ev("message", "d")]
        );
        assert_eq!(
            s.push(b"data: e\ndata:f\n\n").unwrap(),
            vec![ev("message", "e\nf")]
        );
    }

    #[test]
    fn comments_other_fields_a_bom_and_events_without_data_are_skipped() {
        let mut s = SseSplitter::default();
        let evs = s
            .push(
                "\u{feff}: keep-alive\nid: 7\nretry: 10\nevent: delta\ndata\n\n\
                 event: lonely\n\ndata:x\n\n"
                    .as_bytes(),
            )
            .unwrap();
        assert_eq!(evs, vec![ev("delta", ""), ev("message", "x")]);
        // The mark goes only at the very start: before a field, the field still counts.
        let mut s = SseSplitter::default();
        let evs = s.push("\u{feff}data: a\n\n\u{feff}data: b\n\n".as_bytes());
        assert_eq!(evs.unwrap(), vec![ev("message", "a")]);
    }

    #[test]
    fn an_event_holds_at_most_the_limit_however_it_arrives() {
        let mib = vec![b'a'; 1 << 20];
        // One line in pieces: the piece that crosses the limit fails.
        let mut s = SseSplitter::default();
        s.push(b"data: ").unwrap();
        for _ in 0..15 {
            assert!(s.push(&mib).unwrap().is_empty());
        }
        assert_eq!(s.push(&mib), Err(SseError::TooLarge));
        // Many lines without a blank one count together.
        let mut line = b"data: ".to_vec();
        line.extend_from_slice(&mib);
        line.push(b'\n');
        let mut s = SseSplitter::default();
        let r = (0..17).map(|_| s.push(&line)).find(Result::is_err);
        assert_eq!(r, Some(Err(SseError::TooLarge)));
        // The count starts again at each event.
        let mut s = SseSplitter::default();
        let mut event = b"data: ".to_vec();
        event.extend_from_slice(&vec![b'a'; 10 << 20]);
        event.extend_from_slice(b"\n\n");
        for _ in 0..3 {
            assert_eq!(s.push(&event).unwrap().len(), 1);
        }
    }

    #[test]
    fn a_strict_splitter_fails_on_bytes_that_are_not_utf8() {
        assert_eq!(
            SseSplitter::strict().push(b"data: \xff\n\n"),
            Err(SseError::InvalidUtf8)
        );
        assert_eq!(
            SseSplitter::default().push(b"data: \xff\n\n").unwrap(),
            vec![ev("message", "\u{fffd}")]
        );
    }

    /// A server that answers one request with `head`, then `first`, then `chunk` until it
    /// has written `max` bytes or the client goes away; counts the bytes written.
    async fn server(
        head: &'static str,
        first: &'static [u8],
        chunk: Vec<u8>,
        max: usize,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let written = Arc::new(AtomicUsize::new(0));
        let count = written.clone();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match sock.read(&mut buf).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            if sock.write_all(head.as_bytes()).await.is_err()
                || sock.write_all(first).await.is_err()
            {
                return;
            }
            while count.load(Ordering::SeqCst) < max {
                if sock.write_all(&chunk).await.is_err() {
                    return;
                }
                count.fetch_add(chunk.len(), Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        (format!("http://{addr}/"), written)
    }

    const JSON_HEAD: &str =
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n";
    const FAMILY: ProviderFamily = ProviderFamily::OpenaiCompatible;

    fn written(w: &std::sync::atomic::AtomicUsize) -> usize {
        w.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_body_over_the_limit_is_never_held_whole() {
        for raw in [false, true] {
            let (url, w) = server(JSON_HEAD, b"", vec![b'a'; 64 << 10], 200 << 20).await;
            let resp = reqwest::get(&url).await.unwrap();
            let e = if raw {
                raw_body(
                    resp,
                    Duration::from_secs(30),
                    Duration::from_secs(30),
                    FAMILY,
                )
                .await
                .err()
                .expect("over the limit")
            } else {
                json_body(resp, Duration::from_secs(30), FAMILY)
                    .await
                    .expect_err("over the limit")
            };
            assert_eq!(
                (e.category, e.retryable, e.message.as_str()),
                (
                    ErrorCategory::ProviderError,
                    false,
                    "the provider response exceeds 64 MiB"
                )
            );
            // Reading stopped at the limit: far from the 200 MiB on offer.
            assert!(
                written(&w) < MAX_RESPONSE_BYTES + (16 << 20),
                "{}",
                written(&w)
            );
        }
    }

    #[tokio::test]
    async fn an_announced_length_over_the_limit_is_refused_before_reading() {
        let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 104857600\r\n\r\n";
        let (url, _) = server(head, b"", vec![], 0).await;
        let resp = reqwest::get(&url).await.unwrap();
        // Nothing comes: without the check, the read would wait for the deadline.
        let e = json_body(resp, Duration::from_secs(20), FAMILY)
            .await
            .expect_err("announced over the limit");
        assert_eq!(e.message, "the provider response exceeds 64 MiB");
    }

    #[tokio::test]
    async fn an_error_body_is_read_only_at_its_start() {
        let head = "HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n";
        let (url, w) = server(head, b"", vec![b'a'; 64 << 10], 200 << 20).await;
        let e = send(
            reqwest::Client::new().get(&url),
            Duration::from_secs(20),
            FAMILY,
        )
        .await
        .expect_err("an error");
        assert_eq!(e.provider.unwrap().http_status, Some(500));
        assert!(written(&w) < 16 << 20, "{}", written(&w));
    }

    #[tokio::test]
    async fn a_stream_event_over_the_limit_stops_the_stream() {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        // A whole event, then lines of one event that never ends.
        let mut line = b"data: ".to_vec();
        line.extend_from_slice(&[b'a'; 64 << 10]);
        line.push(b'\n');
        let (url, w) = server(head, b"data: {\"a\":1}\n\n", line, 200 << 20).await;
        let resp = reqwest::get(&url).await.unwrap();
        let got: Vec<_> = sse(
            resp,
            Duration::from_secs(20),
            Duration::from_secs(60),
            FAMILY,
        )
        .collect()
        .await;
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].as_ref().unwrap(), &ev("message", "{\"a\":1}"));
        let e = got[1].as_ref().unwrap_err();
        assert_eq!(
            (e.category, e.retryable, e.message.as_str()),
            (
                ErrorCategory::ProviderError,
                false,
                "a provider stream event exceeds 16 MiB"
            )
        );
        assert!(
            written(&w) < MAX_EVENT_BYTES + (16 << 20),
            "{}",
            written(&w)
        );
    }

    /// However the chunks cut it, a relay gets whole events and the same bytes.
    #[test]
    fn whole_events_keep_the_bytes_of_the_stream() {
        for end in ["\n", "\r\n", "\r"] {
            let stream =
                "event: a\ndata: 1\n\n: comment\n\ndata: 2\ndata: 3\n\n".replace('\n', end);
            for size in 1..stream.len() {
                let mut whole = WholeEvents::default();
                let (mut bytes, mut data) = (vec![], vec![]);
                for chunk in stream.as_bytes().chunks(size) {
                    for (raw, event) in whole.push(chunk).unwrap() {
                        let raw = String::from_utf8(raw).unwrap();
                        if let Some(e) = event {
                            assert!(raw.contains(&e.data[..1]), "{raw:?} {e:?}");
                            data.push(e.data);
                        }
                        bytes.push(raw);
                    }
                }
                assert_eq!(bytes.concat(), stream, "{end:?} {size}");
                assert_eq!(data, ["1", "2\n3"], "{end:?} {size}");
            }
        }
        // Half an event stays here.
        let mut whole = WholeEvents::default();
        assert!(whole.push(b"data: 1\n").unwrap().is_empty());
        assert_eq!(whole.push(b"\n").unwrap().len(), 1);
    }
}
