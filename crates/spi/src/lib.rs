//! Extension interfaces (SPI) of the gateway.
//!
//! The core talks only to these traits; concrete implementations are crates compiled
//! into the binary and enabled by the configuration snapshot (ADR-0016). See
//! `docs/spec/spi.md`.
//!
//! Hot-path rules shared by every interface:
//! - no synchronous database or network access unless the interface is async *and*
//!   its purpose is I/O (provider calls, event delivery);
//! - errors are always [`CanonicalError`] with a retryable flag.

use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;
use std::collections::BTreeMap;

use bytes::Bytes;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, Dialect, EmbeddingRequest,
    EmbeddingResponse, ErrorCategory, ProviderFamily, StreamEvent, Tenant, Warning,
};
use serde::{Deserialize, Serialize};

/// Version of the SPI. Bumped on any breaking change to these traits, so that a future
/// WebAssembly host can declare which version it implements.
pub const SPI_VERSION: &str = "0.7.0";

/// Stream of canonical events returned by an adapter. Dropping it cancels the upstream
/// request.
pub type EventStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, CanonicalError>> + Send>>;

/// Who is calling, as known after authentication.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestContext {
    pub request_id: String,
    pub tenant: Tenant,
    pub api_key_id: String,
}

// ---------------------------------------------------------------------------
// ProviderAdapter
// ---------------------------------------------------------------------------

/// A concrete deployment chosen by the router, as described by the snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deployment {
    pub id: String,
    pub family: ProviderFamily,
    /// Model name upstream (e.g. `claude-sonnet-4-5`, `llama3.1:8b`).
    pub upstream_model: String,
    /// Server address for adapters that call the provider directly; adapters behind a
    /// sidecar ignore it.
    pub base_url: Option<String>,
    pub timeouts: Timeouts,
    pub hints: DeploymentHints,
    /// The provider's credential, from the snapshot `secrets` (ADR-0032); `None` when the
    /// provider has none. Never serialized.
    #[serde(skip)]
    pub credential: Option<Credential>,
    /// Static headers for every request to the provider; not secrets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
}

/// A provider secret. `Debug` never prints it; adapters read it only to build the request.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential(String);

impl Credential {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value, for the request header only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential(***)")
    }
}

/// Timeouts towards the provider, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeouts {
    pub connect_ms: u64,
    /// Until the response headers arrive.
    pub first_byte_ms: u64,
    /// Longest silence allowed inside a stream.
    pub stream_idle_ms: u64,
    pub total_ms: u64,
}

impl Default for Timeouts {
    /// The Admin API defaults.
    fn default() -> Self {
        Self {
            connect_ms: 5_000,
            first_byte_ms: 60_000,
            stream_idle_ms: 300_000,
            total_ms: 900_000,
        }
    }
}

/// The capabilities an adapter needs to translate a request for this deployment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentHints {
    pub reasoning: bool,
    pub supports_n: bool,
    pub max_output_tokens: Option<u32>,
    /// The capability `logprobs`: receives the forwarded fields that ask for it (ADR-0058).
    #[serde(default)]
    pub logprobs: bool,
}

/// What an adapter can do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdapterDescriptor {
    /// Stable name used in the configuration, e.g. `bifrost`.
    pub name: String,
    pub families: Vec<ProviderFamily>,
    pub supports_streaming: bool,
    pub supports_embeddings: bool,
}

/// Result of a light health probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    Healthy,
    Degraded,
    Unhealthy,
}

/// Translates canonical requests to a provider (or a proxy such as Bifrost) and back.
#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    /// Static description of the adapter.
    fn descriptor(&self) -> AdapterDescriptor;

    /// Non-streaming completion.
    async fn complete(
        &self,
        deployment: &Deployment,
        request: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError>;

    /// Streaming completion. The returned stream must start with `response_start`.
    async fn stream(
        &self,
        deployment: &Deployment,
        request: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError>;

    /// Light probe used by the health checker.
    async fn health(&self, deployment: &Deployment) -> Health;

    /// One vector per input (`POST /v1/embeddings`, since SPI 0.3). The core only calls
    /// it on deployments with the `embeddings` capability. Vectors come back as float32
    /// numbers, whatever encoding the provider used.
    async fn embed(
        &self,
        _deployment: &Deployment,
        _request: EmbeddingRequest,
    ) -> Result<EmbeddingResponse, CanonicalError> {
        Err(unsupported("this adapter has no embeddings"))
    }

    /// The warnings `request` would get going to this deployment, computed without
    /// calling it (since SPI 0.5, ADR-0054); empty when the translation loses nothing.
    /// The modes `strict` and `native` keep a deployment in the plan only when this is
    /// `Some` and empty. `None` means the adapter cannot tell, the default; a translation
    /// that fails is `None` too, since the call would fail anyway. Only warnings born on
    /// the request count: those born on the response are not known before the call.
    fn request_warnings(
        &self,
        _deployment: &Deployment,
        _request: &CanonicalRequest,
    ) -> Option<Vec<Warning>> {
        None
    }

    /// The forwarded fields of `request` (`ext.chat_completions`, ADR-0058) the body sent to
    /// this deployment carries (since SPI 0.6, docs/spec/inference-api.md#campi-inoltrati):
    /// only a Chat Completions body, only with the capability the list asks. The core turns
    /// the others into `parameter_dropped` warnings. An adapter that carries a field copies
    /// back in `Choice.ext` and in `extension` events only the response fields the list
    /// declares. The default carries none.
    fn extra_fields(
        &self,
        _deployment: &Deployment,
        _request: &CanonicalRequest,
    ) -> Vec<&'static str> {
        Vec::new()
    }

    /// True if [`ProviderAdapter::forward`] can send requests of this client dialect to
    /// this deployment unchanged (faithful mode, ADR-0008).
    fn can_forward(&self, _deployment: &Deployment, _dialect: Dialect) -> bool {
        false
    }

    /// Faithful mode: sends the client's own body to the provider and returns the
    /// provider's body as it is, streamed when it is a stream. The core has already
    /// authenticated, routed and parsed the request to canonical form for policy and
    /// metering; only the model name in `body` is the deployment's. Response headers are
    /// never returned, only the body and its content type. Non-2xx responses are errors,
    /// as for the other methods.
    async fn forward(
        &self,
        _deployment: &Deployment,
        _request: RawRequest,
    ) -> Result<RawResponse, CanonicalError> {
        Err(unsupported("this adapter has no faithful mode"))
    }
}

/// A request for faithful mode.
#[derive(Debug, Clone, PartialEq)]
pub struct RawRequest {
    pub dialect: Dialect,
    /// Path under the provider's API root, e.g. `/v1/messages` or `/v1/messages/count_tokens`.
    pub path: String,
    pub body: Bytes,
    /// Client headers the provider needs (e.g. `anthropic-version`, `anthropic-beta`),
    /// names in lower case. The adapter forwards only those it knows.
    pub headers: BTreeMap<String, String>,
}

/// Stream of body bytes, with the stream timeouts already applied.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, CanonicalError>> + Send>>;

/// The provider's body in faithful mode.
pub enum RawBody {
    Full(Bytes),
    Stream(ByteStream),
}

/// A provider response in faithful mode.
pub struct RawResponse {
    pub content_type: String,
    pub body: RawBody,
}

// ---------------------------------------------------------------------------
// Filter
// ---------------------------------------------------------------------------

/// What a filter sees of a request.
#[derive(Debug, Clone, Copy)]
pub struct FilterRequest<'a> {
    pub request: RouteRequest<'a>,
    pub dialect: Dialect,
    /// The body as the client sent it. In faithful mode it reaches the provider as it is,
    /// with the fields the canonical request does not know.
    pub body: &'a serde_json::Value,
}

/// What a filter decides before routing. No decision changes the request: in faithful mode
/// the provider gets the body of the client, so the change would be lost (ADR-0063).
#[derive(Debug, Clone, PartialEq)]
pub enum RequestDecision {
    Continue,
    /// Only destinations hosted on premises, like the constraint `local` (ADR-0054).
    KeepLocal,
    /// Answer directly without calling a provider (e.g. cache hit).
    Respond(Box<CanonicalResponse>),
    /// Refuse the request.
    Reject(CanonicalError),
}

/// What a filter decides about a response, whole or one event of a stream.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseDecision {
    Continue,
    /// Do not send it. In a stream, the client gets this error in place of the event.
    Abort(CanonicalError),
}

/// Level of the configuration that has a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingLevel {
    Organization,
    Project,
    Key,
}

/// What a rule does when it matches, from the lightest to the most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingAction {
    Flag,
    Local,
    Block,
}

/// Where a rule matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSide {
    Request,
    Response,
}

/// A rule that matched, without the text it found: receipts and usage events show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub level: FindingLevel,
    pub rule: String,
    pub action: FindingAction,
    pub on: FindingSide,
    pub matches: u64,
}

/// Content of a request that no rule on text can read. In alphabetical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unread {
    Document,
    Encrypted,
    Image,
    Tokens,
}

/// What the filters found in a request and in its response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Findings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Unread>,
}

impl Findings {
    pub fn is_empty(&self) -> bool {
        self.matches.is_empty() && self.unread.is_empty()
    }
}

/// Per-stream state of a filter, created when a stream opens.
pub trait StreamInterceptor: Send {
    /// Called for every event, in order, before it goes to the client.
    fn on_event(&mut self, event: &StreamEvent) -> ResponseDecision;

    /// What it found so far; read when the stream ends, however it ends.
    fn findings(&self) -> Findings;
}

/// Interceptor of the pipeline, configurable per tenant. It looks and decides, and never
/// changes a request or a response (since SPI 0.7).
#[async_trait]
pub trait Filter: Send + Sync {
    /// Stable name of the filter.
    fn name(&self) -> &str;

    /// Before routing.
    async fn on_request(
        &self,
        _ctx: &RequestContext,
        _request: FilterRequest<'_>,
    ) -> (RequestDecision, Findings) {
        (RequestDecision::Continue, Findings::default())
    }

    /// After a non-streaming response, before it goes to the client.
    async fn on_response(
        &self,
        _ctx: &RequestContext,
        _response: &CanonicalResponse,
    ) -> (ResponseDecision, Findings) {
        (ResponseDecision::Continue, Findings::default())
    }

    /// Called once per stream; `None` means the filter does not look at streams.
    fn open_stream(&self, _ctx: &RequestContext) -> Option<Box<dyn StreamInterceptor>> {
        None
    }
}

// ---------------------------------------------------------------------------
// RoutingStrategy
// ---------------------------------------------------------------------------

/// A deployment that can serve a logical model, with what the router knows about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub deployment_id: String,
    /// Lower is preferred.
    pub priority: u32,
    pub weight: u32,
    pub health: Health,
}

/// The request a strategy ranks deployments for (since SPI 0.3).
#[derive(Debug, Clone, Copy)]
pub enum RouteRequest<'a> {
    /// Chat Completions, Messages or Responses.
    Chat(&'a CanonicalRequest),
    /// Embeddings. The candidates are already limited to one provider model, so no
    /// strategy can change the vector space of a route.
    Embeddings(&'a EmbeddingRequest),
}

/// Orders candidate deployments for a request. Synchronous: it runs on the hot path
/// and must only use in-memory state.
pub trait RoutingStrategy: Send + Sync {
    /// Stable name used in the configuration.
    fn name(&self) -> &str;

    /// Ids of the deployments to try, in order. Empty means no deployment can serve.
    fn rank(&self, request: RouteRequest<'_>, candidates: &[Candidate]) -> Vec<String>;
}

// ---------------------------------------------------------------------------
// EventSink
// ---------------------------------------------------------------------------

/// A CloudEvents 1.0 event in structured JSON form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudEvent {
    pub specversion: String,
    /// Unique id; sinks use it to deduplicate (at-least-once delivery).
    pub id: String,
    pub source: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub datacontenttype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataschema: Option<String>,
    pub data: serde_json::Value,
}

/// Delivery failure of a sink.
#[derive(Debug, Clone, PartialEq)]
pub struct SinkError {
    /// If true the batch is retried later.
    pub retryable: bool,
    pub message: String,
}

/// Delivers events to an external system.
#[async_trait]
pub trait EventSink: Send + Sync {
    /// Stable name used in the configuration.
    fn name(&self) -> &str;

    /// Delivers a batch. Must be idempotent on the event id.
    async fn deliver(&self, batch: &[CloudEvent]) -> Result<(), SinkError>;
}

/// Helper for adapters and filters: an `unsupported_feature` error.
pub fn unsupported(message: impl Into<String>) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::UnsupportedFeature,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: None,
        provider: None,
        code: None,
    }
}
