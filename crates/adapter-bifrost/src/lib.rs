//! `ProviderAdapter` backed by the Bifrost sidecar.
//!
//! Invariant 2: this is the only crate that knows Bifrost exists. Token counts, costs
//! and quotas are never read from Bifrost; they come from our metering.
//!
//! Routing rules (ADR-0018, docs/spec/bifrost.md):
//! - `anthropic` goes only to Bifrost's passthrough route (`/anthropic_passthrough/...`):
//!   this adapter translates the canonical model to the Messages format itself. The
//!   integration routes silently retry without replayed reasoning and drop unknown fields
//!   and beta headers. `openai` will follow the same rule with `/openai_passthrough`.
//! - other remote families will use the unified `/v1/chat/completions` route once their
//!   fidelity is verified.
//! - local models (Ollama, vLLM, LM Studio) do not go through Bifrost: the native
//!   `openai-compatible` adapter serves them.
//! - response headers from Bifrost and the provider never reach the client: only bodies
//!   leave `lgw-adapter-common`.

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use lgw_adapter_common::{HttpClients, json_body, raw_body, send, sse};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, Dialect, ErrorCategory, ProviderFamily,
    ProviderOrigin, StreamEvent, Warning,
};
use lgw_dialect_messages::{ANTHROPIC_VERSION, ProviderRequest, StreamParser, Target};
use lgw_spi::{
    AdapterDescriptor, Deployment, EventStream, Health, ProviderAdapter, RawRequest, RawResponse,
    unsupported,
};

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
            ProviderFamily::Anthropic => Ok(()),
            f => Err(unsupported(format!(
                "bifrost adapter: family {f:?} is not wired yet (only anthropic in phase 5)"
            ))),
        }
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
        let url = format!(
            "{}/anthropic_passthrough/v1/messages",
            self.config.base_url.trim_end_matches('/')
        );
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
        send(
            rb,
            Duration::from_millis(d.timeouts.first_byte_ms),
            ProviderFamily::Anthropic,
        )
        .await
    }
}

fn with_warnings(mut warnings: Vec<Warning>, extra: Option<Vec<Warning>>) -> Option<Vec<Warning>> {
    warnings.extend(extra.unwrap_or_default());
    (!warnings.is_empty()).then_some(warnings)
}

#[async_trait]
impl ProviderAdapter for BifrostAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "bifrost".into(),
            families: vec![ProviderFamily::Anthropic],
            supports_streaming: true,
            supports_embeddings: false,
        }
    }

    async fn complete(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError> {
        Self::check_family(d)?;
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
            &out.freeform_tools,
        );
        parsed.warnings = with_warnings(out.warnings, parsed.warnings);
        Ok(parsed)
    }

    async fn stream(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError> {
        Self::check_family(d)?;
        let mut req = request;
        req.stream = true;
        let out = Self::build(d, &req)?;
        let resp = self.post(d, &req, &out.body).await?;
        let mut parser = StreamParser::new(
            req.id.clone(),
            req.model.clone(),
            Self::origin(d),
            out.freeform_tools,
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
        let resp = send(
            rb,
            Duration::from_millis(d.timeouts.first_byte_ms),
            d.family,
        )
        .await?;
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
            },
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

    #[tokio::test]
    async fn other_families_are_not_wired_yet() {
        let adapter = BifrostAdapter::new(BifrostConfig {
            base_url: "http://127.0.0.1:9".into(),
        });
        let mut d = deployment();
        d.family = ProviderFamily::Google;
        assert_eq!(
            adapter.complete(&d, request()).await.unwrap_err().category,
            ErrorCategory::UnsupportedFeature
        );
    }
}
