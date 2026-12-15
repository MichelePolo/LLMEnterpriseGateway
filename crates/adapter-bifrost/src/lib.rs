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
//!   (`/openai_passthrough/v1/responses`, module [`responses`]; rule 11).
//! - other remote families will use the unified `/v1/chat/completions` route once their
//!   fidelity is verified.
//! - local models (Ollama, vLLM, LM Studio) do not go through Bifrost: the native
//!   `openai-compatible` adapter serves them.
//! - response headers from Bifrost and the provider never reach the client: only bodies
//!   leave `lgw-adapter-common`.

use std::time::Duration;

pub mod catalog;
mod responses;

use async_trait::async_trait;
use futures::StreamExt;
use lgw_adapter_common::{HttpClients, json_body, raw_body, send, sse};
use lgw_adapter_openai_compatible::chat;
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
            ProviderFamily::Anthropic | ProviderFamily::Openai => Ok(()),
            f => Err(unsupported(format!(
                "bifrost adapter: family {f:?} is not wired yet (only anthropic and openai)"
            ))),
        }
    }

    fn openai_url(&self, path: &str) -> String {
        format!(
            "{}/openai_passthrough/v1/{path}",
            self.config.base_url.trim_end_matches('/')
        )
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
        .map_err(name_bifrost_refusal)
    }
}

fn with_warnings(mut warnings: Vec<Warning>, extra: Option<Vec<Warning>>) -> Option<Vec<Warning>> {
    warnings.extend(extra.unwrap_or_default());
    (!warnings.is_empty()).then_some(warnings)
}

/// Names a refusal of Bifrost itself, which happens before the provider is called and says
/// nothing about the provider's credentials (for example `virtual_key_required` when
/// Bifrost's governance wants its own virtual keys). Without this the client sees the
/// generic "the provider returned HTTP 401" and blames the vendor key. Bifrost's own
/// errors carry its `extra_fields` and a top-level `type` with the reason; provider
/// errors passed through keep the provider's shape (`"type": "error"` or none).
fn name_bifrost_refusal(mut e: CanonicalError) -> CanonicalError {
    let reason = e
        .provider
        .as_ref()
        .and_then(|p| p.body.as_ref())
        .and_then(catalog::refusal_reason);
    if let Some(reason) = reason {
        tracing::warn!(reason = %reason, "Bifrost refused the request before the provider");
        e.message = format!(
            "the gateway's Bifrost sidecar refused the request before the provider ({reason}): \
             a gateway configuration problem, not the provider key"
        );
        if let Some(p) = e.provider.as_mut() {
            p.code = Some(reason);
        }
    }
    e
}

#[async_trait]
impl ProviderAdapter for BifrostAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "bifrost".into(),
            families: vec![ProviderFamily::Anthropic, ProviderFamily::Openai],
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
        if d.family == ProviderFamily::Openai {
            if Self::wants_responses(d, &request) {
                let url = self.openai_url("responses");
                return responses::complete(&self.clients, d, request, &url)
                    .await
                    .map_err(name_bifrost_refusal);
            }
            let url = self.openai_url("chat/completions");
            return chat::complete(&self.clients, d, request, &url, ProviderFamily::Openai)
                .await
                .map_err(name_bifrost_refusal);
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
        if d.family == ProviderFamily::Openai {
            if Self::wants_responses(d, &request) {
                let url = self.openai_url("responses");
                return responses::stream(&self.clients, d, request, &url)
                    .await
                    .map_err(name_bifrost_refusal);
            }
            let url = self.openai_url("chat/completions");
            return chat::stream(&self.clients, d, request, &url, ProviderFamily::Openai)
                .await
                .map_err(name_bifrost_refusal);
        }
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
        .await
        .map_err(name_bifrost_refusal)?;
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
