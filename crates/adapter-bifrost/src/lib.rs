//! `ProviderAdapter` backed by the Bifrost sidecar.
//!
//! Invariant 2: this is the only crate that knows Bifrost exists. Token counts, costs
//! and quotas are never read from Bifrost; they come from our metering.
//!
//! Routing rules (ADR-0018, docs/spec/bifrost.md):
//! - `anthropic` goes only to Bifrost's passthrough route (`/anthropic_passthrough/...`):
//!   this adapter translates the canonical model to the Messages format itself. The
//!   integration routes silently retry without replayed reasoning and drop unknown fields
//!   and beta headers. `openai` follows the same rule: canonical requests are translated
//!   to Chat Completions (shared code in `lgw-adapter-openai-compatible::chat`) and sent
//!   to `/openai_passthrough/v1/chat/completions`; when they ask for reasoning together
//!   with function tools, which OpenAI refuses there, they go to Responses instead
//!   (`/openai_passthrough/v1/responses`, module [`responses`]; rule 11). Embeddings go
//!   to `/openai_passthrough/v1/embeddings` with the shared
//!   `lgw-adapter-openai-compatible::embeddings`; the other families have none yet.
//! - `xai` and `google` have no passthrough route: they go to Bifrost's unified
//!   `/v1/chat/completions` with the model named `xai/<model>` or `gemini/<model>`, with
//!   the same Chat Completions translation. What Bifrost loses there without a word is
//!   dropped first, with a warning (rule 12).
//! - local models (Ollama, vLLM, LM Studio) do not go through Bifrost: the native
//!   `openai-compatible` adapter serves them.
//! - response headers from Bifrost and the provider never reach the client: only bodies
//!   leave `lgw-adapter-common`.
//! - a provider with a credential sends it as a Bifrost direct key, and the response must
//!   say that Bifrost used it (rule 13, ADR-0032; [`upstream`]).

use std::time::Duration;

pub mod catalog;
mod responses;

use async_trait::async_trait;
use futures::StreamExt;
use lgw_adapter_common::{HttpClients, Upstream, json_body, raw_body, send, sse};
use lgw_adapter_openai_compatible::{chat, embeddings};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, Dialect, EmbeddingRequest,
    EmbeddingResponse, ErrorCategory, ProviderFamily, ProviderOrigin, StreamEvent, Warning,
};
use lgw_dialect_messages::{ANTHROPIC_VERSION, ProviderRequest, StreamParser, Target};
use lgw_spi::{
    AdapterDescriptor, Deployment, EventStream, Health, ProviderAdapter, RawRequest, RawResponse,
    unsupported,
};

/// Response header in which Bifrost names the key it used: [`DIRECT_KEY_USED`] for a
/// direct key.
pub(crate) const ROUTING_KEY_HEADER: &str = "x-bifrost-routing-info-key";

/// The value of [`ROUTING_KEY_HEADER`] when Bifrost used the direct key.
pub(crate) const DIRECT_KEY_USED: &str = "header-provided";

/// Error code when Bifrost answered with a key of its own instead of the direct key.
pub const DIRECT_KEYS_DISABLED: &str = "bifrost_direct_keys_disabled";

/// The headers that carry `key` to Bifrost as a direct key for `family` (rule 13):
/// `x-bf-direct-key` and the family's own key header. Bifrost does not pass the `x-bf-*`
/// headers on to the provider. The control plane's connection test uses
/// [`catalog::direct_key_headers`].
pub(crate) fn direct_key_headers(family: ProviderFamily, key: &str) -> [(&'static str, String); 2] {
    let header = match family {
        ProviderFamily::Anthropic => ("x-api-key", key.to_string()),
        ProviderFamily::Google => ("x-goog-api-key", key.to_string()),
        _ => ("authorization", format!("Bearer {key}")),
    };
    [("x-bf-direct-key", "true".to_string()), header]
}

/// What every inference request to `d` carries: the trace context, so that Bifrost's spans
/// join the gateway's trace when its OpenTelemetry plugin is on; its credential as a direct
/// key, and the requirement that Bifrost says it used that key; a response served with one
/// of Bifrost's own keys is refused before its body is read. Without a credential no key is
/// added and Bifrost uses its own keys, if it has any.
fn upstream(d: &Deployment) -> Result<Upstream, CanonicalError> {
    let mut up = Upstream::new(d.family).propagate_trace();
    let Some(c) = &d.credential else {
        return Ok(up);
    };
    for (name, value) in direct_key_headers(d.family, c.expose()) {
        up = up.header(name, &value, name != "x-bf-direct-key")?;
    }
    Ok(up.require(
        ROUTING_KEY_HEADER,
        DIRECT_KEY_USED,
        DIRECT_KEYS_DISABLED,
        "the gateway's Bifrost sidecar answered with a key of its own instead of the provider \
         key sent by the gateway (direct keys disabled in Bifrost?): a gateway configuration \
         problem",
    ))
}

/// Client headers that may be forwarded to Anthropic (Claude Code needs the beta list).
const FORWARDED_HEADERS: &[&str] = &["anthropic-beta", "openai-beta"];

/// `max_tokens` when neither the client nor the deployment says otherwise.
const DEFAULT_MAX_TOKENS: u32 = 8192;

/// Adapter configuration.
#[derive(Debug, Clone)]
pub struct BifrostConfig {
    /// Local address of the sidecar, e.g. `http://127.0.0.1:8080`.
    pub base_url: String,
}

/// The Bifrost adapter.
#[derive(Debug)]
pub struct BifrostAdapter {
    config: BifrostConfig,
    clients: HttpClients,
}

impl BifrostAdapter {
    /// Creates the adapter.
    pub fn new(config: BifrostConfig) -> Self {
        Self {
            config,
            clients: HttpClients::default(),
        }
    }

    /// Address of the sidecar.
    pub fn base_url(&self) -> &str {
        &self.config.base_url
    }

    fn origin(d: &Deployment) -> ProviderOrigin {
        ProviderOrigin {
            family: d.family,
            deployment: d.id.clone(),
            model: Some(d.upstream_model.clone()),
        }
    }

    fn check_family(d: &Deployment) -> Result<(), CanonicalError> {
        match d.family {
            ProviderFamily::Anthropic
            | ProviderFamily::Openai
            | ProviderFamily::Xai
            | ProviderFamily::Google => Ok(()),
            f => Err(unsupported(format!(
                "bifrost adapter: family {f:?} is not served by Bifrost"
            ))),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.config.base_url.trim_end_matches('/'))
    }

    fn openai_url(&self, path: &str) -> String {
        self.url(&format!("openai_passthrough/v1/{path}"))
    }

    /// The model name on Bifrost's unified route, for the families without a passthrough
    /// route: `xai/<model>`, `gemini/<model>`.
    fn unified_model(d: &Deployment) -> Option<String> {
        let family = match d.family {
            ProviderFamily::Xai => "xai",
            ProviderFamily::Google => "google",
            _ => return None,
        };
        catalog::bifrost_provider(family).map(|p| format!("{p}/{}", d.upstream_model))
    }

    /// OpenAI's Responses instead of Chat Completions: reasoning with function tools,
    /// which Chat Completions refuses (rule 11). Not with `n > 1`, which only Chat has:
    /// there the reasoning is dropped with a warning.
    fn wants_responses(d: &Deployment, req: &CanonicalRequest) -> bool {
        chat::drops_reasoning(d, req, ProviderFamily::Openai)
            && req
                .generation
                .as_ref()
                .and_then(|g| g.n)
                .is_none_or(|n| n <= 1)
    }

    fn build(d: &Deployment, req: &CanonicalRequest) -> Result<ProviderRequest, CanonicalError> {
        let target = Target {
            default_max_tokens: d
                .hints
                .max_output_tokens
                .map_or(DEFAULT_MAX_TOKENS, |m| m.min(DEFAULT_MAX_TOKENS)),
            reasoning: d.hints.reasoning,
        };
        lgw_dialect_messages::build_request(req, &d.upstream_model, &d.id, target)
    }

    async fn post(
        &self,
        d: &Deployment,
        req: &CanonicalRequest,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response, CanonicalError> {
        let url = self.url("anthropic_passthrough/v1/messages");
        let headers = req.client.forwardable_headers.clone().unwrap_or_default();
        let version = headers
            .get("anthropic-version")
            .map_or(ANTHROPIC_VERSION, String::as_str);
        let mut rb = self
            .clients
            .get(d.timeouts.connect_ms)
            .post(url)
            .header("anthropic-version", version)
            .json(body);
        for (k, v) in headers
            .iter()
            .filter(|(k, _)| FORWARDED_HEADERS.contains(&k.as_str()))
        {
            rb = rb.header(k, v);
        }
        upstream(d)?
            .send(
                rb,
                Duration::from_millis(d.timeouts.first_byte_ms),
                ProviderFamily::Anthropic,
            )
            .await
            .map_err(name_bifrost_error)
    }
}

fn with_warnings(mut warnings: Vec<Warning>, extra: Option<Vec<Warning>>) -> Option<Vec<Warning>> {
    warnings.extend(extra.unwrap_or_default());
    (!warnings.is_empty()).then_some(warnings)
}

/// Names a refusal of Bifrost itself, which happens before the provider is called and says
/// nothing about the provider's credentials (for example `virtual_key_required` when
/// Bifrost's governance wants its own virtual keys, or `provider_not_configured` when it
/// has no key for the family). Without this the client sees the generic "the provider
/// returned HTTP 401" and blames the vendor key, or a 400 that blames the request. Such a
/// refusal is never the client's fault: it becomes a provider error (rule 9).
///
/// A provider error that the unified route wraps as text gets the provider's own message
/// and code back (rule 12).
fn name_bifrost_error(mut e: CanonicalError) -> CanonicalError {
    let body = e.provider.as_ref().and_then(|p| p.body.as_ref());
    let reason = body.and_then(catalog::refusal_reason);
    let wrapped = body.and_then(catalog::wrapped_provider_error);
    if let Some((code, p)) = body
        .and_then(catalog::proxy_failure)
        .zip(e.provider.as_ref())
    {
        // Which proxy, and that there is one, stays in the log.
        tracing::warn!(body = ?p.body, "the outbound proxy made no connection to the provider");
        return lgw_adapter_common::not_connected(code, p.family.unwrap_or(ProviderFamily::Openai));
    }
    if let Some(reason) = reason {
        tracing::warn!(reason = %reason, "Bifrost refused the request before the provider");
        e.message = format!(
            "the gateway's Bifrost sidecar refused the request before the provider ({reason}): \
             a gateway configuration problem, not the provider key"
        );
        e.category = ErrorCategory::ProviderError;
        e.retryable = false;
        if let Some(p) = e.provider.as_mut() {
            p.code = Some(reason);
        }
    } else if let Some((message, code)) = wrapped {
        // Only an error the client can fix shows the provider's words (adapter-common).
        if e.category == ErrorCategory::InvalidRequest {
            e.message = message;
        }
        if let Some(p) = e.provider.as_mut() {
            p.code = p.code.take().or(code);
        }
    }
    e
}

#[async_trait]
impl ProviderAdapter for BifrostAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "bifrost".into(),
            families: vec![
                ProviderFamily::Anthropic,
                ProviderFamily::Openai,
                ProviderFamily::Xai,
                ProviderFamily::Google,
            ],
            supports_streaming: true,
            supports_embeddings: true,
        }
    }

    async fn complete(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError> {
        Self::check_family(d)?;
        if let Some(model) = Self::unified_model(d) {
            let url = self.url("v1/chat/completions");
            return chat::complete(
                &self.clients,
                &upstream(d)?,
                d,
                request,
                &url,
                &model,
                d.family,
            )
            .await
            .map_err(name_bifrost_error);
        }
        if d.family == ProviderFamily::Openai {
            if Self::wants_responses(d, &request) {
                let url = self.openai_url("responses");
                return responses::complete(&self.clients, &upstream(d)?, d, request, &url)
                    .await
                    .map_err(name_bifrost_error);
            }
            let url = self.openai_url("chat/completions");
            let model = &d.upstream_model;
            return chat::complete(
                &self.clients,
                &upstream(d)?,
                d,
                request,
                &url,
                model,
                d.family,
            )
            .await
            .map_err(name_bifrost_error);
        }
        let mut req = request;
        req.stream = false;
        let out = Self::build(d, &req)?;
        let resp = self.post(d, &req, &out.body).await?;
        let body = json_body(
            resp,
            Duration::from_millis(d.timeouts.total_ms),
            ProviderFamily::Anthropic,
        )
        .await?;
        let mut parsed = lgw_dialect_messages::parse_response(
            &body,
            req.id.clone(),
            req.model.clone(),
            Self::origin(d),
            &out.tools,
        );
        parsed.warnings = with_warnings(out.warnings, parsed.warnings);
        Ok(parsed)
    }

    /// The same choice of route as [`Self::complete`]: only a Chat Completions body carries
    /// forwarded fields, and the unified route's target refuses them.
    fn extra_fields(&self, d: &Deployment, request: &CanonicalRequest) -> Vec<&'static str> {
        if Self::check_family(d).is_err() {
            return Vec::new();
        }
        if Self::unified_model(d).is_some() {
            return chat::extra_fields(d, request, d.family);
        }
        if d.family == ProviderFamily::Openai && !Self::wants_responses(d, request) {
            return chat::extra_fields(d, request, d.family);
        }
        Vec::new()
    }

    /// The same choice of route as [`Self::complete`], with the translation of that route.
    fn request_warnings(&self, d: &Deployment, request: &CanonicalRequest) -> Option<Vec<Warning>> {
        Self::check_family(d).ok()?;
        if let Some(model) = Self::unified_model(d) {
            return chat::request_warnings(d, request, &model, d.family);
        }
        if d.family == ProviderFamily::Openai {
            if Self::wants_responses(d, request) {
                return responses::request_warnings(d, request);
            }
            return chat::request_warnings(d, request, &d.upstream_model, d.family);
        }
        Self::build(d, request).ok().map(|out| out.warnings)
    }

    async fn stream(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError> {
        Self::check_family(d)?;
        if let Some(model) = Self::unified_model(d) {
            let url = self.url("v1/chat/completions");
            return chat::stream(
                &self.clients,
                &upstream(d)?,
                d,
                request,
                &url,
                &model,
                d.family,
            )
            .await
            .map_err(name_bifrost_error);
        }
        if d.family == ProviderFamily::Openai {
            if Self::wants_responses(d, &request) {
                let url = self.openai_url("responses");
                return responses::stream(&self.clients, &upstream(d)?, d, request, &url)
                    .await
                    .map_err(name_bifrost_error);
            }
            let url = self.openai_url("chat/completions");
            let model = &d.upstream_model;
            return chat::stream(
                &self.clients,
                &upstream(d)?,
                d,
                request,
                &url,
                model,
                d.family,
            )
            .await
            .map_err(name_bifrost_error);
        }
        let mut req = request;
        req.stream = true;
        let out = Self::build(d, &req)?;
        let resp = self.post(d, &req, &out.body).await?;
        let mut parser = StreamParser::new(
            req.id.clone(),
            req.model.clone(),
            Self::origin(d),
            out.tools,
        );
        let mut warnings = Some(out.warnings);
        let events = sse(
            resp,
            Duration::from_millis(d.timeouts.stream_idle_ms),
            Duration::from_millis(d.timeouts.total_ms),
            ProviderFamily::Anthropic,
        );
        let stream = events
            .map(Some)
            .chain(futures::stream::once(async { None }))
            .flat_map(move |item| {
                let batch: Vec<Result<StreamEvent, CanonicalError>> = if parser.is_done() {
                    vec![]
                } else {
                    match item {
                        Some(Ok(ev)) => match serde_json::from_str(&ev.data) {
                            Ok(v) => parser.on_event(&v).into_iter().map(Ok).collect(),
                            Err(e) => vec![Err(CanonicalError {
                                category: ErrorCategory::ProviderError,
                                retryable: false,
                                retry_after: None,
                                message: format!("invalid event from the provider: {e}"),
                                field: None,
                                provider: None,
                                code: None,
                            })],
                        },
                        Some(Err(e)) => {
                            parser.finish();
                            vec![Err(e)]
                        }
                        None => parser.finish().into_iter().map(Ok).collect(),
                    }
                };
                let batch: Vec<_> = batch
                    .into_iter()
                    .map(|r| match r {
                        Ok(StreamEvent::ResponseEnd { usage, warnings: w }) => {
                            Ok(StreamEvent::ResponseEnd {
                                usage,
                                warnings: with_warnings(warnings.take().unwrap_or_default(), w),
                            })
                        }
                        other => other,
                    })
                    .collect();
                futures::stream::iter(batch)
            });
        Ok(Box::pin(stream))
    }

    /// Only OpenAI, through its passthrough route; xAI and Google embeddings are not
    /// verified yet (docs/spec/inference-api.md).
    async fn embed(
        &self,
        d: &Deployment,
        request: EmbeddingRequest,
    ) -> Result<EmbeddingResponse, CanonicalError> {
        Self::check_family(d)?;
        if d.family != ProviderFamily::Openai {
            return Err(unsupported(format!(
                "bifrost adapter: no embeddings for family {:?} yet",
                d.family
            )));
        }
        let url = self.openai_url("embeddings");
        let up = upstream(d)?;
        embeddings::embed(
            &self.clients,
            &up,
            d,
            request,
            &url,
            &d.upstream_model,
            d.family,
        )
        .await
        .map_err(name_bifrost_error)
    }

    async fn health(&self, d: &Deployment) -> Health {
        let rb = self.clients.get(d.timeouts.connect_ms).get(format!(
            "{}/health",
            self.config.base_url.trim_end_matches('/')
        ));
        match send(rb, Duration::from_secs(5), ProviderFamily::Anthropic).await {
            Ok(_) => Health::Healthy,
            Err(_) => Health::Unhealthy,
        }
    }

    fn can_forward(&self, d: &Deployment, dialect: Dialect) -> bool {
        passthrough(d.family, dialect).is_some()
    }

    async fn forward(
        &self,
        d: &Deployment,
        request: RawRequest,
    ) -> Result<RawResponse, CanonicalError> {
        let Some((route, prefix)) = passthrough(d.family, request.dialect) else {
            return Err(unsupported(format!(
                "bifrost adapter: no faithful mode for {:?} towards {:?}",
                request.dialect, d.family
            )));
        };
        if !request.path.starts_with(prefix) {
            return Err(unsupported(format!(
                "bifrost adapter: path {} is not forwarded",
                request.path
            )));
        }
        let url = format!(
            "{}/{route}{}",
            self.config.base_url.trim_end_matches('/'),
            request.path
        );
        let mut rb = self
            .clients
            .get(d.timeouts.connect_ms)
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(request.body.clone());
        if d.family == ProviderFamily::Anthropic {
            let version = request
                .headers
                .get("anthropic-version")
                .map_or(ANTHROPIC_VERSION, String::as_str);
            rb = rb.header("anthropic-version", version);
        }
        for (k, v) in request
            .headers
            .iter()
            .filter(|(k, _)| FORWARDED_HEADERS.contains(&k.as_str()))
        {
            rb = rb.header(k, v);
        }
        let resp = upstream(d)?
            .send(
                rb,
                Duration::from_millis(d.timeouts.first_byte_ms),
                d.family,
            )
            .await
            .map_err(name_bifrost_error)?;
        raw_body(
            resp,
            Duration::from_millis(d.timeouts.stream_idle_ms),
            Duration::from_millis(d.timeouts.total_ms),
            d.family,
        )
        .await
    }
}

/// Bifrost passthrough route and accepted path prefix for a family and client dialect
/// (ADR-0018): the client's own format goes to the provider that speaks it.
fn passthrough(family: ProviderFamily, dialect: Dialect) -> Option<(&'static str, &'static str)> {
    match (family, dialect) {
        (ProviderFamily::Anthropic, Dialect::Messages) => {
            Some(("anthropic_passthrough", "/v1/messages"))
        }
        (ProviderFamily::Openai, Dialect::Responses) => {
            Some(("openai_passthrough", "/v1/responses"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use lgw_canonical::{ClientContext, ContentBlock, Message, Role};
    use lgw_spi::{DeploymentHints, Timeouts};
    use std::sync::{Arc, Mutex};

    const SSE: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"usage\":{\"input_tokens\":9,\"output_tokens\":1}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Ciao\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    async fn fake_bifrost() -> String {
        let app = Router::new().route(
            "/anthropic_passthrough/v1/messages",
            post(|headers: HeaderMap, axum::Json(body): axum::Json<serde_json::Value>| async move {
                assert_eq!(headers["anthropic-version"], ANTHROPIC_VERSION);
                assert_eq!(headers["anthropic-beta"], "some-beta");
                assert!(headers.get("x-not-forwarded").is_none());
                assert_eq!(body["model"], "claude-haiku-4-5");
                assert_eq!(body["max_tokens"], 1000);
                if body["stream"] == true {
                    // Upstream headers that must never reach a client.
                    ([("content-type", "text/event-stream"), ("anthropic-organization-id", "secret-org")], SSE).into_response()
                } else {
                    ([("content-type", "application/json"), ("anthropic-organization-id", "secret-org")],
                     r#"{"id":"msg_2","content":[{"type":"thinking","thinking":"hm","signature":"sig"},{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":3,"cache_read_input_tokens":4}}"#).into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn deployment() -> Deployment {
        Deployment {
            id: "dep_claude0001".into(),
            family: ProviderFamily::Anthropic,
            upstream_model: "claude-haiku-4-5".into(),
            base_url: None,
            timeouts: Timeouts::default(),
            hints: DeploymentHints {
                reasoning: true,
                supports_n: false,
                max_output_tokens: Some(1000),
                logprobs: false,
            },
            credential: None,
            extra_headers: Default::default(),
        }
    }

    fn request() -> CanonicalRequest {
        CanonicalRequest {
            id: "req_1".into(),
            model: "claude-fast".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "hi".into(),
                    citations: None,
                    cache: None,
                    ext: None,
                }],
                phase: None,
            }],
            tools: None,
            tool_choice: None,
            parallel_tool_calls: None,
            generation: None,
            reasoning: None,
            output_format: None,
            stream: false,
            cache: None,
            client: ClientContext {
                dialect: Dialect::ChatCompletions,
                api_key_id: "key_1".into(),
                tenant: None,
                user_agent: None,
                session_hint: None,
                forwardable_headers: Some(
                    [
                        ("anthropic-beta".to_string(), "some-beta".to_string()),
                        ("x-not-forwarded".to_string(), "x".to_string()),
                    ]
                    .into(),
                ),
                metadata: None,
                constraints: None,
                unknown_fields: None,
            },
            ext: None,
        }
    }

    #[tokio::test]
    async fn passthrough_route_complete_and_stream() {
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: fake_bifrost().await,
        });
        let resp = adapter.complete(&deployment(), request()).await.unwrap();
        assert_eq!(resp.usage.cache_read_tokens, Some(4));
        assert!(
            matches!(&resp.choices[0].output.content[0], ContentBlock::Reasoning { opaque: Some(o), .. } if o.signature.as_deref() == Some("sig"))
        );

        let events: Vec<StreamEvent> = adapter
            .stream(&deployment(), request())
            .await
            .unwrap()
            .map(|e| e.unwrap())
            .collect()
            .await;
        assert!(
            matches!(events.last(), Some(StreamEvent::ResponseEnd { usage, .. }) if usage.input_tokens == 9 && usage.output_tokens == 4)
        );
    }

    async fn fake_openai_passthrough() -> String {
        const CHUNKS: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Ci\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ao\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n\
data: [DONE]\n\n";
        let app = Router::new().route(
            "/openai_passthrough/v1/chat/completions",
            post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                assert_eq!(body["model"], "gpt-4o-mini");
                // OpenAI refuses `max_tokens` on reasoning models.
                assert_eq!(body["max_completion_tokens"], 64);
                assert!(body.get("max_tokens").is_none());
                if body["stream"] == true {
                    assert_eq!(body["stream_options"]["include_usage"], true);
                    ([("content-type", "text/event-stream"), ("openai-organization", "secret-org")], CHUNKS).into_response()
                } else {
                    ([("content-type", "application/json"), ("openai-organization", "secret-org")],
                     r#"{"id":"chatcmpl-1","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#).into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn openai_goes_to_the_chat_completions_passthrough() {
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: fake_openai_passthrough().await,
        });
        let mut d = deployment();
        d.family = ProviderFamily::Openai;
        d.upstream_model = "gpt-4o-mini".into();
        d.hints.reasoning = false;
        let request = || {
            let mut r = request();
            r.generation =
                Some(serde_json::from_value(serde_json::json!({"max_output_tokens": 64})).unwrap());
            r
        };

        let resp = adapter.complete(&d, request()).await.unwrap();
        assert_eq!(resp.usage.input_tokens, 5);
        assert_eq!(resp.deployment.unwrap().family, ProviderFamily::Openai);

        let events: Vec<StreamEvent> = adapter
            .stream(&d, request())
            .await
            .unwrap()
            .map(|e| e.unwrap())
            .collect()
            .await;
        let text: String = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "Ciao");
        assert!(
            matches!(events.last(), Some(StreamEvent::ResponseEnd { usage, .. }) if usage.output_tokens == 2)
        );
    }

    /// Bifrost with both OpenAI routes: each answer names the route it came from.
    async fn fake_openai_both_routes() -> String {
        const EVENTS: &str = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"status\":\"in_progress\"}}\n\n\
event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"Read\",\"arguments\":\"\"}}\n\n\
event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{}\"}\n\n\
event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"Read\",\"arguments\":\"{}\"}}\n\n\
event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"Read\",\"arguments\":\"{}\"}],\"usage\":{\"input_tokens\":30,\"output_tokens\":8,\"output_tokens_details\":{\"reasoning_tokens\":5}}}}\n\n";
        let app = Router::new()
            .route(
                "/openai_passthrough/v1/responses",
                post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(body["model"], "gpt-5.4-nano");
                    assert_eq!(body["store"], false);
                    assert_eq!(body["reasoning"]["effort"], "high");
                    assert_eq!(body["tools"][0]["strict"], false);
                    assert!(body.get("temperature").is_none());
                    if body["stream"] == true {
                        ([("content-type", "text/event-stream")], EVENTS).into_response()
                    } else {
                        ([("content-type", "application/json")],
                         r#"{"id":"resp_1","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"responses"}]}],"usage":{"input_tokens":30,"output_tokens":8}}"#).into_response()
                    }
                }),
            )
            .route(
                "/openai_passthrough/v1/chat/completions",
                post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                    // Rule 11: reasoning dropped, tools kept.
                    assert!(body.get("reasoning_effort").is_none());
                    assert_eq!(body["n"], 2);
                    ([("content-type", "application/json")],
                     r#"{"id":"chatcmpl-1","choices":[{"index":0,"message":{"role":"assistant","content":"chat"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#).into_response()
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[test]
    fn only_the_chat_route_of_openai_carries_the_forwarded_fields() {
        // docs/spec/inference-api.md#campi-inoltrati, table of the destinations.
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: "http://127.0.0.1:9".into(),
        });
        let mut req = request();
        req.ext = serde_json::from_value(
            serde_json::json!({"chat_completions": {"logprobs": true, "top_logprobs": 2}}),
        )
        .unwrap();
        let mut d = deployment();
        d.hints.logprobs = true;
        d.upstream_model = "m".into();
        let carried = |d: &Deployment, r: &CanonicalRequest| adapter.extra_fields(d, r);

        // Anthropic: the body is Messages.
        assert!(carried(&d, &req).is_empty());
        // xAI and Google: the unified route drops them.
        for family in [ProviderFamily::Xai, ProviderFamily::Google] {
            d.family = family;
            assert!(carried(&d, &req).is_empty(), "{family:?}");
        }
        // OpenAI on the Chat Completions route, with the capability.
        d.family = ProviderFamily::Openai;
        assert_eq!(carried(&d, &req), vec!["logprobs", "top_logprobs"]);
        d.hints.logprobs = false;
        assert!(carried(&d, &req).is_empty());
        // OpenAI with reasoning and function tools: the body is Responses (rule 11).
        d.hints.logprobs = true;
        req.tools = Some(vec![
            serde_json::from_value(serde_json::json!({
                "kind": "function", "name": "Read",
                "parameters": {"type": "object", "properties": {}},
            }))
            .unwrap(),
        ]);
        req.reasoning = Some(
            serde_json::from_value(serde_json::json!({"mode": "effort", "effort": "high"}))
                .unwrap(),
        );
        assert!(carried(&d, &req).is_empty());
    }

    #[tokio::test]
    async fn openai_reasoning_with_tools_goes_to_responses() {
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: fake_openai_both_routes().await,
        });
        let mut d = deployment();
        d.family = ProviderFamily::Openai;
        d.upstream_model = "gpt-5.4-nano".into();
        d.hints.supports_n = true;
        let request = |n: Option<u32>| {
            let mut r = request();
            r.tools = Some(vec![
                serde_json::from_value(serde_json::json!({
                    "kind": "function", "name": "Read",
                    "parameters": {"type": "object", "properties": {}},
                }))
                .unwrap(),
            ]);
            r.reasoning = Some(
                serde_json::from_value(serde_json::json!({"mode": "effort", "effort": "high"}))
                    .unwrap(),
            );
            r.generation = Some(
                serde_json::from_value(serde_json::json!({"temperature": 1.0, "n": n})).unwrap(),
            );
            r
        };
        let text = |resp: &CanonicalResponse| match &resp.choices[0].output.content[0] {
            ContentBlock::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        };

        let resp = adapter.complete(&d, request(None)).await.unwrap();
        assert_eq!(text(&resp), "responses");
        assert_eq!(resp.deployment.unwrap().family, ProviderFamily::Openai);
        let warned: Vec<_> = resp
            .warnings
            .unwrap()
            .into_iter()
            .map(|w| w.field)
            .collect();
        assert_eq!(warned, vec![Some("generation.temperature".to_string())]);

        let events: Vec<StreamEvent> = adapter
            .stream(&d, request(None))
            .await
            .unwrap()
            .map(|e| e.unwrap())
            .collect()
            .await;
        assert!(events.iter().any(|e| matches!(e, StreamEvent::ChoiceEnd { stop_reason, .. } if *stop_reason == lgw_canonical::StopReason::ToolUse)));
        assert!(
            matches!(events.last(), Some(StreamEvent::ResponseEnd { usage, warnings: Some(w) }) if usage.reasoning_tokens == Some(5) && w.len() == 1)
        );

        // n > 1 exists only on Chat Completions: the reasoning goes, the route stays.
        let resp = adapter.complete(&d, request(Some(2))).await.unwrap();
        assert_eq!(text(&resp), "chat");
    }

    /// Bifrost answering 401 for its own reason on every route, or with a provider error
    /// passed through when the request asks for it.
    async fn refusing_bifrost() -> String {
        const BIFROST: &str = r#"{"type":"virtual_key_required","is_bifrost_error":false,"status_code":401,"error":{"message":"virtual key is required. Provide a virtual key via the x-bf-vk header."},"extra_fields":{"provider":"anthropic","request_type":"passthrough","error_type":"policy_access_denied"}}"#;
        const PROVIDER: &str = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        let refuse = |headers: HeaderMap| async move {
            let body = if headers.contains_key("anthropic-beta")
                && headers["anthropic-beta"] == "provider-401"
            {
                PROVIDER
            } else {
                BIFROST
            };
            (
                axum::http::StatusCode::UNAUTHORIZED,
                [("content-type", "application/json")],
                body,
            )
        };
        let app = Router::new()
            .route("/anthropic_passthrough/v1/messages", post(refuse))
            .route("/openai_passthrough/v1/chat/completions", post(refuse));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn bifrost_own_refusals_are_named() {
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: refusing_bifrost().await,
        });
        let named = |e: CanonicalError| {
            assert_eq!(e.category, ErrorCategory::ProviderError);
            assert!(
                e.message.contains("Bifrost") && e.message.contains("virtual_key_required"),
                "{}",
                e.message
            );
            assert_eq!(
                e.provider.unwrap().code.as_deref(),
                Some("virtual_key_required")
            );
        };
        named(
            adapter
                .complete(&deployment(), request())
                .await
                .unwrap_err(),
        );
        let mut streaming = request();
        streaming.stream = true;
        named(
            adapter
                .stream(&deployment(), streaming)
                .await
                .err()
                .unwrap(),
        );

        let mut openai = deployment();
        openai.family = ProviderFamily::Openai;
        named(adapter.complete(&openai, request()).await.unwrap_err());

        let raw = |beta: &str| RawRequest {
            dialect: Dialect::Messages,
            path: "/v1/messages".into(),
            body: r#"{"model":"claude-haiku-4-5","max_tokens":5,"messages":[]}"#.into(),
            headers: [("anthropic-beta".to_string(), beta.to_string())].into(),
        };
        named(
            adapter
                .forward(&deployment(), raw("x"))
                .await
                .err()
                .unwrap(),
        );

        // A provider error passed through by Bifrost keeps the generic message.
        let e = adapter
            .forward(&deployment(), raw("provider-401"))
            .await
            .err()
            .unwrap();
        assert_eq!(e.message, "the provider returned HTTP 401");
        assert_eq!(
            e.provider.unwrap().code.as_deref(),
            Some("authentication_error")
        );
    }

    /// Bifrost's unified route as seen on v2.9.1 with a fake xAI and Gemini behind it:
    /// keeps what it receives, and answers in the shapes Bifrost writes (reasoning copied
    /// three times for xAI, only in `reasoning_details` for Gemini, whose signature rides
    /// in the tool call id). Models named `*-err400`, `*-unconfigured`
    /// and `*-proxy-off` or `*-proxy-no` fail as Bifrost does.
    async fn fake_unified_route() -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
        const GEMINI_SSE: &str = "data: {\"id\":\"g1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_details\":[{\"index\":0,\"type\":\"reasoning.text\",\"text\":\"Pen\"}]}}]}\n\n\
data: {\"id\":\"g1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_details\":[{\"index\":0,\"type\":\"reasoning.text\",\"text\":\"so.\"}]}}]}\n\n\
data: {\"id\":\"g1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"reasoning_details\":[{\"id\":\"tool_call_get_weather\",\"index\":0,\"type\":\"reasoning.encrypted\",\"signature\":\"c2ln\"}],\"tool_calls\":[{\"index\":0,\"type\":\"function\",\"id\":\"get_weather_ts_c2ln\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\": \\\"Roma\\\"}\"}}]}}]}\n\n\
data: {\"id\":\"g1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":120,\"prompt_tokens_details\":{\"cached_tokens\":100},\"completion_tokens\":30,\"completion_tokens_details\":{\"reasoning_tokens\":12},\"total_tokens\":150}}\n\n\
data: [DONE]\n\n";
        const XAI: &str = r#"{"id":"x1","choices":[{"index":0,"message":{"role":"assistant","content":"Sole.","reasoning":"Penso.","reasoning_content":"Penso.","reasoning_details":[{"index":0,"type":"reasoning.text","text":"Penso."}]},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}"#;
        const UNCONFIGURED: &str = r#"{"is_bifrost_error":false,"error":{"error":"failed to get config for provider gemini: not found","message":"failed to get config for provider gemini: not found"},"extra_fields":{"routing_info":{},"provider":"gemini"}}"#;
        const WRAPPED: &str = r#"{"is_bifrost_error":false,"status_code":400,"error":{"message":"provider API error: {\"error\": {\"message\": \"stop is not supported\", \"type\": \"invalid_request_error\"}}"},"extra_fields":{"provider":"xai"}}"#;
        const PROXY_OFF: &str = r#"{"is_bifrost_error":false,"status_code":502,"error":{"error":"dial proxy: dial tcp: lookup proxy.corp on 127.0.0.11:53: server misbehaving","type":"provider_connection_failed","message":"network error occurred while connecting to provider API (DNS lookup, connection refused, etc.)"},"extra_fields":{"provider":"xai"}}"#;
        const PROXY_NO: &str = r#"{"is_bifrost_error":false,"status_code":502,"error":{"error":"proxy refused CONNECT to api.x.ai:443: 403 Forbidden","type":"provider_connection_failed","message":"failed to execute HTTP request to provider API"},"extra_fields":{"provider":"xai"}}"#;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(
                move |axum::Json(body): axum::Json<serde_json::Value>| async move {
                    log.lock().unwrap().push(body.clone());
                    let model = body["model"].as_str().unwrap_or_default().to_string();
                    let json = [("content-type", "application/json")];
                    if model.ends_with("-unconfigured") {
                        (axum::http::StatusCode::BAD_REQUEST, json, UNCONFIGURED).into_response()
                    } else if model.ends_with("-proxy-off") {
                        (axum::http::StatusCode::BAD_GATEWAY, json, PROXY_OFF).into_response()
                    } else if model.ends_with("-proxy-no") {
                        (axum::http::StatusCode::BAD_GATEWAY, json, PROXY_NO).into_response()
                    } else if model.ends_with("-err400") {
                        (axum::http::StatusCode::BAD_REQUEST, json, WRAPPED).into_response()
                    } else if model.starts_with("gemini/") {
                        ([("content-type", "text/event-stream")], GEMINI_SSE).into_response()
                    } else {
                        (json, XAI).into_response()
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    fn generation(v: serde_json::Value) -> Option<lgw_canonical::GenerationParams> {
        Some(serde_json::from_value(v).unwrap())
    }

    #[tokio::test]
    async fn xai_goes_to_the_unified_route_without_what_grok_refuses() {
        let (base, seen) = fake_unified_route().await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let mut d = deployment();
        d.family = ProviderFamily::Xai;
        d.upstream_model = "grok-4.3".into();
        let mut req = request();
        req.generation = generation(serde_json::json!({"max_output_tokens": 64,
            "presence_penalty": 0.5, "frequency_penalty": 0.2, "stop": ["END"], "seed": 7}));
        req.reasoning = Some(
            serde_json::from_value(serde_json::json!({"mode": "effort", "effort": "minimal"}))
                .unwrap(),
        );

        let resp = adapter.complete(&d, req).await.unwrap();
        let body = seen.lock().unwrap().pop().unwrap();
        assert_eq!(body["model"], "xai/grok-4.3");
        assert_eq!(body["max_completion_tokens"], 64);
        assert_eq!(body["reasoning_effort"], "low", "xAI has no minimal");
        assert_eq!(body["seed"], 7);
        for gone in [
            "presence_penalty",
            "frequency_penalty",
            "stop",
            "max_tokens",
        ] {
            assert!(body.get(gone).is_none(), "{gone} must not reach xAI");
        }
        let dropped: Vec<_> = resp
            .warnings
            .iter()
            .flatten()
            .filter_map(|w| w.field.as_deref())
            .collect();
        assert_eq!(
            dropped,
            [
                "generation.presence_penalty",
                "generation.frequency_penalty",
                "generation.stop"
            ]
        );
        // The reasoning comes once, though Bifrost writes it three times.
        let content = &resp.choices[0].output.content;
        assert_eq!(content.len(), 2);
        assert!(
            matches!(&content[0], ContentBlock::Reasoning { text: Some(t), .. } if t == "Penso.")
        );
        let origin = resp.deployment.unwrap();
        assert_eq!(origin.family, ProviderFamily::Xai);
        assert_eq!(origin.model.as_deref(), Some("grok-4.3"));
    }

    #[tokio::test]
    async fn google_goes_to_the_unified_route_and_keeps_its_signature_in_the_call_id() {
        let (base, seen) = fake_unified_route().await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let mut d = deployment();
        d.family = ProviderFamily::Google;
        d.upstream_model = "gemini-3-flash-preview".into();
        let mut req = request();
        req.stream = true;
        req.generation = generation(serde_json::json!({"max_output_tokens": 64, "seed": 7}));
        req.tools = Some(vec![
            serde_json::from_value(
                serde_json::json!({"kind": "function", "name": "get_weather",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}}),
            )
            .unwrap(),
        ]);
        req.parallel_tool_calls = Some(false);

        let events: Vec<StreamEvent> = adapter
            .stream(&d, req.clone())
            .await
            .unwrap()
            .map(|e| e.unwrap())
            .collect()
            .await;
        let body = seen.lock().unwrap().pop().unwrap();
        assert_eq!(body["model"], "gemini/gemini-3-flash-preview");
        assert_eq!(body["max_tokens"], 64);
        assert!(body.get("seed").is_none() && body.get("parallel_tool_calls").is_none());
        let reasoning: String = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ReasoningDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(reasoning, "Penso.");
        assert!(events.iter().any(|e| matches!(e,
            StreamEvent::BlockStart { block, .. } if block.call_id.as_deref() == Some("get_weather_ts_c2ln"))));
        let Some(StreamEvent::ResponseEnd { usage, warnings }) = events.last() else {
            panic!("no end: {events:?}");
        };
        assert_eq!(usage.cache_read_tokens, Some(100));
        let fields: Vec<_> = warnings
            .iter()
            .flatten()
            .filter_map(|w| w.field.as_deref())
            .collect();
        assert_eq!(fields, ["parallel_tool_calls", "generation.seed"]);

        // Bifrost asks Gemini for `candidateCount` and returns one candidate: refused here.
        d.hints.supports_n = true;
        req.generation = generation(serde_json::json!({"n": 2}));
        let e = adapter.stream(&d, req).await.err().unwrap();
        assert_eq!(e.category, ErrorCategory::UnsupportedFeature);
    }

    #[tokio::test]
    async fn unified_route_errors_name_their_cause() {
        let (base, _) = fake_unified_route().await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let mut d = deployment();
        d.family = ProviderFamily::Google;
        d.upstream_model = "gemini-unconfigured".into();
        // No key for the family in Bifrost: the gateway's problem, not the request's.
        let e = adapter.complete(&d, request()).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::ProviderError);
        assert!(!e.retryable);
        assert!(
            e.message.contains("provider_not_configured"),
            "{}",
            e.message
        );

        // xAI's own refusal, wrapped as text by Bifrost, comes back in its words.
        d.family = ProviderFamily::Xai;
        d.upstream_model = "grok-err400".into();
        let e = adapter.complete(&d, request()).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::InvalidRequest);
        assert_eq!(e.message, "stop is not supported");
        assert_eq!(
            e.provider.unwrap().code.as_deref(),
            Some("invalid_request_error")
        );

        // The outbound proxy: its own code, retryable, and its address never leaves.
        for (model, code) in [
            ("grok-proxy-off", "proxy_unreachable"),
            ("grok-proxy-no", "proxy_refused"),
        ] {
            d.upstream_model = model.into();
            let e = adapter.complete(&d, request()).await.unwrap_err();
            assert!(e.retryable, "{e:?}");
            assert!(!format!("{e:?}").contains("proxy.corp"), "{e:?}");
            assert_eq!(e.provider.unwrap().code.as_deref(), Some(code));
        }

        // Families Bifrost does not serve for us stay out.
        d.family = ProviderFamily::OpenaiCompatible;
        assert_eq!(
            adapter.complete(&d, request()).await.unwrap_err().category,
            ErrorCategory::UnsupportedFeature
        );
    }

    #[tokio::test]
    async fn openai_embeddings_go_to_the_passthrough_and_the_others_have_none() {
        let app = Router::new().route(
            "/openai_passthrough/v1/embeddings",
            post(
                |axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(body["model"], "text-embedding-3-small");
                    assert_eq!(body["encoding_format"], "base64");
                    axum::Json(serde_json::json!({
                        "object": "list",
                        "data": [{"object": "embedding", "index": 0, "embedding": [0.5, -0.25]}],
                        "usage": {"prompt_tokens": 1, "total_tokens": 1},
                    }))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: format!("http://{addr}"),
        });
        let request = || -> EmbeddingRequest {
            serde_json::from_value(serde_json::json!({
                "id": "req_e1",
                "model": "embed-openai",
                "inputs": [{"type": "text", "text": "uno"}],
                "client": {"dialect": "embeddings", "api_key_id": "key_1"},
            }))
            .unwrap()
        };
        let mut d = deployment();
        d.family = ProviderFamily::Openai;
        d.upstream_model = "text-embedding-3-small".into();
        let resp = adapter.embed(&d, request()).await.unwrap();
        assert_eq!(resp.embeddings[0].vector, [0.5, -0.25]);
        assert_eq!(resp.deployment.unwrap().family, ProviderFamily::Openai);

        d.family = ProviderFamily::Google;
        let err = adapter.embed(&d, request()).await.unwrap_err();
        assert_eq!(err.category, ErrorCategory::UnsupportedFeature);
    }

    /// A Bifrost that records the request headers and names `used` as the key it used.
    async fn keyed_bifrost(used: &'static str) -> (String, Arc<Mutex<Vec<HeaderMap>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reply = move |seen: Arc<Mutex<Vec<HeaderMap>>>, body: &'static str| {
            move |h: HeaderMap| async move {
                seen.lock().unwrap().push(h);
                (
                    [
                        ("content-type", "application/json"),
                        (ROUTING_KEY_HEADER, used),
                    ],
                    body,
                )
                    .into_response()
            }
        };
        let app = Router::new()
            .route(
                "/anthropic_passthrough/v1/messages",
                post(reply(seen.clone(), r#"{"id":"msg_1","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#)),
            )
            .route(
                "/v1/chat/completions",
                post(reply(seen.clone(), r#"{"id":"c","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#)),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn a_credential_goes_as_a_direct_key_that_bifrost_must_use() {
        let (base, seen) = keyed_bifrost("header-provided").await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let mut anthropic = deployment();
        anthropic.credential = Some(lgw_spi::Credential::new("sk-ant-direct"));
        adapter.complete(&anthropic, request()).await.unwrap();
        let mut google = deployment();
        google.family = ProviderFamily::Google;
        google.upstream_model = "gemini-x".into();
        google.credential = Some(lgw_spi::Credential::new("goog-direct"));
        adapter.complete(&google, request()).await.unwrap();
        adapter.complete(&deployment(), request()).await.unwrap();
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen[0]["x-bf-direct-key"], "true");
            assert_eq!(seen[0]["x-api-key"], "sk-ant-direct");
            assert_eq!(seen[1]["x-bf-direct-key"], "true");
            assert_eq!(seen[1]["x-goog-api-key"], "goog-direct");
            assert!(seen[1].get("authorization").is_none());
            // Without a credential no key goes to Bifrost.
            assert!(seen[2].get("x-bf-direct-key").is_none());
            assert!(seen[2].get("x-api-key").is_none());
        }
        assert_eq!(
            direct_key_headers(ProviderFamily::Xai, "k")[1],
            ("authorization", "Bearer k".to_string())
        );

        // Bifrost answered with a key of its own: refused before the body, streams too.
        let (base, _) = keyed_bifrost("stored-anthropic").await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let code = |e: CanonicalError| e.provider.and_then(|p| p.code);
        let err = adapter.complete(&anthropic, request()).await.unwrap_err();
        assert_eq!(err.category, ErrorCategory::ProviderError);
        assert_eq!(code(err).as_deref(), Some(DIRECT_KEYS_DISABLED));
        let err = adapter.stream(&anthropic, request()).await.err().unwrap();
        assert_eq!(code(err).as_deref(), Some(DIRECT_KEYS_DISABLED));
        let err = adapter.complete(&google, request()).await.unwrap_err();
        assert_eq!(code(err).as_deref(), Some(DIRECT_KEYS_DISABLED));
        // A provider without a credential uses Bifrost's keys by design.
        adapter.complete(&deployment(), request()).await.unwrap();
    }

    #[tokio::test]
    async fn requests_carry_the_trace_context_only_while_traces_are_exported() {
        use opentelemetry::trace::{TraceContextExt as _, TracerProvider as _};
        use tracing::Instrument as _;
        use tracing_opentelemetry::OpenTelemetrySpanExt as _;
        use tracing_subscriber::layer::SubscriberExt as _;

        let (base, seen) = keyed_bifrost("header-provided").await;
        let adapter = BifrostAdapter::new(BifrostConfig { base_url: base });
        let raw = || RawRequest {
            dialect: Dialect::Messages,
            path: "/v1/messages".into(),
            body: r#"{"model":"claude-haiku-4-5","max_tokens":5,"messages":[]}"#.into(),
            headers: Default::default(),
        };
        // A node without trace export: no OpenTelemetry layer, no context to send.
        adapter.complete(&deployment(), request()).await.unwrap();

        // A node with trace export: the span of the attempt is the parent Bifrost sees.
        let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));
        let _guard = tracing::subscriber::set_default(subscriber);
        opentelemetry::global::set_text_map_propagator(
            opentelemetry_sdk::propagation::TraceContextPropagator::new(),
        );
        let span = tracing::info_span!("chat");
        let parent = span.context().span().span_context().clone();
        assert!(parent.is_valid());
        adapter
            .complete(&deployment(), request())
            .instrument(span.clone())
            .await
            .unwrap();
        adapter
            .forward(&deployment(), raw())
            .instrument(span.clone())
            .await
            .unwrap();
        // Outside any span there is still nothing to send.
        adapter.complete(&deployment(), request()).await.unwrap();

        let seen = seen.lock().unwrap();
        assert!(seen[0].get("traceparent").is_none());
        let expected = format!("00-{}-{}-01", parent.trace_id(), parent.span_id());
        assert_eq!(seen[1]["traceparent"], expected.as_str());
        assert_eq!(seen[2]["traceparent"], expected.as_str());
        assert!(seen[3].get("traceparent").is_none());
    }
}
