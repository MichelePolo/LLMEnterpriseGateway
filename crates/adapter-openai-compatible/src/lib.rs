//! `ProviderAdapter` for OpenAI-compatible servers (Ollama, vLLM, LM Studio).
//!
//! Local models do not go through Bifrost (ADR-0018): this adapter calls
//! `{base_url}/v1/chat/completions` directly and translates with `lgw-dialect-chat`.
//! What a server does not support (for example `n > 1` on Ollama) is declared in the
//! deployment's capabilities and refused before the call. Embeddings go to
//! `{base_url}/v1/embeddings` with `lgw-dialect-embeddings`. The [`chat`] and
//! [`embeddings`] modules are shared with the Bifrost adapter, which sends the same
//! formats to OpenAI: each adapter passes the [`Upstream`] with its own credential headers.
//!
//! The provider's credential goes as `Authorization: Bearer`, with the provider's static
//! headers, on every request (ADR-0032).
//!
//! The server is chosen by an organization admin, so the HTTP clients ignore the proxy of
//! the environment and, with the egress rules of the snapshot, connect only to the
//! addresses the rules allow for the provider's organization (ADR-0038), or leave through
//! the outbound proxy of the installation (ADR-0067).

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use lgw_adapter_common::{HttpClients, Upstream, json_body, sse};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, EmbeddingRequest, EmbeddingResponse,
    ProviderFamily, ProviderOrigin, StreamEvent, Warning,
};
use lgw_dialect_chat::egress::{self, StreamParser, Target};
use lgw_egress::Rules;
use lgw_spi::{AdapterDescriptor, Deployment, EventStream, Health, ProviderAdapter};

/// The adapter. Stateless apart from pooled HTTP clients.
#[derive(Debug)]
pub struct OpenAiCompatibleAdapter {
    clients: HttpClients,
}

impl Default for OpenAiCompatibleAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiCompatibleAdapter {
    /// Without egress rules: a snapshot that does not carry them (before 0.9).
    pub fn new() -> Self {
        Self {
            clients: HttpClients::default(),
        }
    }

    /// With the egress rules of the organization that owns the providers it serves.
    pub fn with_egress(rules: Rules) -> Self {
        Self {
            clients: HttpClients::with_rules(rules),
        }
    }

    fn url(d: &Deployment, path: &str) -> Result<String, CanonicalError> {
        let base = d
            .base_url
            .as_deref()
            .ok_or_else(|| lgw_spi::unsupported("openai-compatible deployment without base_url"))?;
        Ok(format!("{}{path}", base.trim_end_matches('/')))
    }

    /// The credential as a Bearer token and the static headers, which cannot override it.
    fn upstream(d: &Deployment) -> Result<Upstream, CanonicalError> {
        let mut up = Upstream::new(ProviderFamily::OpenaiCompatible);
        for (name, value) in &d.extra_headers {
            up = up.header(name, value, false)?;
        }
        if let Some(c) = &d.credential {
            up = up.header("authorization", &format!("Bearer {}", c.expose()), true)?;
        }
        Ok(up)
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiCompatibleAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "openai_compatible".into(),
            families: vec![ProviderFamily::OpenaiCompatible],
            supports_streaming: true,
            supports_embeddings: true,
        }
    }

    async fn complete(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError> {
        let url = Self::url(d, "/v1/chat/completions")?;
        chat::complete(
            &self.clients,
            &Self::upstream(d)?,
            d,
            request,
            &url,
            &d.upstream_model,
            ProviderFamily::OpenaiCompatible,
        )
        .await
    }

    async fn stream(
        &self,
        d: &Deployment,
        request: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError> {
        let url = Self::url(d, "/v1/chat/completions")?;
        chat::stream(
            &self.clients,
            &Self::upstream(d)?,
            d,
            request,
            &url,
            &d.upstream_model,
            ProviderFamily::OpenaiCompatible,
        )
        .await
    }

    fn extra_fields(&self, d: &Deployment, request: &CanonicalRequest) -> Vec<&'static str> {
        chat::extra_fields(d, request, ProviderFamily::OpenaiCompatible)
    }

    fn request_warnings(&self, d: &Deployment, request: &CanonicalRequest) -> Option<Vec<Warning>> {
        chat::request_warnings(
            d,
            request,
            &d.upstream_model,
            ProviderFamily::OpenaiCompatible,
        )
    }

    async fn embed(
        &self,
        d: &Deployment,
        request: EmbeddingRequest,
    ) -> Result<EmbeddingResponse, CanonicalError> {
        let url = Self::url(d, "/v1/embeddings")?;
        embeddings::embed(
            &self.clients,
            &Self::upstream(d)?,
            d,
            request,
            &url,
            &d.upstream_model,
            ProviderFamily::OpenaiCompatible,
        )
        .await
    }

    async fn health(&self, d: &Deployment) -> Health {
        let (Ok(url), Ok(up)) = (Self::url(d, "/v1/models"), Self::upstream(d)) else {
            return Health::Unhealthy;
        };
        let client = self.clients.client(
            d.timeouts.connect_ms,
            &url,
            ProviderFamily::OpenaiCompatible,
        );
        let Ok(client) = client.await else {
            return Health::Unhealthy;
        };
        let rb = client.get(url);
        match up
            .send(rb, Duration::from_secs(5), ProviderFamily::OpenaiCompatible)
            .await
        {
            Ok(_) => Health::Healthy,
            Err(_) => Health::Unhealthy,
        }
    }
}

fn origin(d: &Deployment, family: ProviderFamily) -> ProviderOrigin {
    ProviderOrigin {
        family,
        deployment: d.id.clone(),
        model: Some(d.upstream_model.clone()),
    }
}

/// One embeddings call, translated with `lgw-dialect-embeddings`. Shared with the Bifrost
/// adapter, which sends the same format to `/openai_passthrough/v1/embeddings`.
pub mod embeddings {
    use super::*;
    use lgw_dialect_embeddings::egress;

    /// Call to `url` for `model`, the name the server knows; `family` labels errors and the
    /// response origin. Vectors are asked in base64 and come back as numbers.
    pub async fn embed(
        clients: &HttpClients,
        up: &Upstream,
        d: &Deployment,
        request: EmbeddingRequest,
        url: &str,
        model: &str,
        family: ProviderFamily,
    ) -> Result<EmbeddingResponse, CanonicalError> {
        let out = egress::build_request(&request, model);
        let rb = clients
            .client(d.timeouts.connect_ms, url, family)
            .await?
            .post(url)
            .json(&out);
        let resp = up
            .send(rb, Duration::from_millis(d.timeouts.first_byte_ms), family)
            .await?;
        let body = json_body(resp, Duration::from_millis(d.timeouts.total_ms), family).await?;
        egress::parse_response(&body, &request, request.id.clone(), origin(d, family))
    }
}

/// One Chat Completions call, translated with `lgw-dialect-chat`. Shared with the Bifrost
/// adapter, which sends the same format to `/openai_passthrough/v1/chat/completions`.
pub mod chat {
    use super::*;

    /// What each family takes on Chat Completions, beyond the deployment's capabilities
    /// (docs/spec/bifrost.md, rules 11 and 12).
    fn target(d: &Deployment, family: ProviderFamily) -> Target {
        use ProviderFamily::{Google, Openai, OpenaiCompatible, Xai};
        Target {
            reasoning: d.hints.reasoning,
            // Gemini 3.5 refuses `candidateCount`; where it does not, Bifrost returns one.
            supports_n: d.hints.supports_n && family != Google,
            max_completion_tokens: matches!(family, Openai | Xai),
            no_reasoning_with_tools: family == Openai,
            no_minimal_effort: family == Xai,
            no_penalties: family == Xai,
            no_stop_with_reasoning: family == Xai,
            no_seed_or_parallel: family == Google,
            verbosity_and_cache_key: family == Openai,
            // The servers of this adapter, not the Bifrost routes (ADR-0062).
            reasoning_history: family == OpenaiCompatible,
            // Bifrost's unified route, the one of xAI and Google, drops them.
            logprobs: d.hints.logprobs && !matches!(family, Xai | Google),
        }
    }

    /// The forwarded fields of `request` the Chat Completions body carries to this
    /// deployment (SPI `extra_fields`), from the same target as [`complete`] and [`stream`].
    pub fn extra_fields(
        d: &Deployment,
        request: &CanonicalRequest,
        family: ProviderFamily,
    ) -> Vec<&'static str> {
        egress::extra_fields(request, target(d, family))
    }

    /// The warnings `request` gets on Chat Completions for `model`, from the same
    /// translation as [`complete`] and [`stream`], without the call (SPI
    /// `request_warnings`); `None` if the translation fails.
    pub fn request_warnings(
        d: &Deployment,
        request: &CanonicalRequest,
        model: &str,
        family: ProviderFamily,
    ) -> Option<Vec<Warning>> {
        egress::build_request(request, model, target(d, family))
            .ok()
            .map(|out| out.warnings)
    }

    /// True when Chat Completions would lose the reasoning of `req` to rule 11 on this
    /// deployment (docs/spec/bifrost.md): the Bifrost adapter then uses Responses.
    pub fn drops_reasoning(d: &Deployment, req: &CanonicalRequest, family: ProviderFamily) -> bool {
        egress::drops_reasoning_for_tools(req, target(d, family))
    }

    async fn post(
        clients: &HttpClients,
        up: &Upstream,
        d: &Deployment,
        url: &str,
        family: ProviderFamily,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response, CanonicalError> {
        let rb = clients
            .client(d.timeouts.connect_ms, url, family)
            .await?
            .post(url)
            .json(body);
        up.send(rb, Duration::from_millis(d.timeouts.first_byte_ms), family)
            .await
    }

    fn with_warnings(
        mut warnings: Vec<Warning>,
        extra: Option<Vec<Warning>>,
    ) -> Option<Vec<Warning>> {
        warnings.extend(extra.unwrap_or_default());
        (!warnings.is_empty()).then_some(warnings)
    }

    /// Non-streaming call to `url` for `model`, the name the server knows (Bifrost's
    /// unified route wants `provider/model`); `family` labels errors and the response
    /// origin.
    pub async fn complete(
        clients: &HttpClients,
        up: &Upstream,
        d: &Deployment,
        request: CanonicalRequest,
        url: &str,
        model: &str,
        family: ProviderFamily,
    ) -> Result<CanonicalResponse, CanonicalError> {
        let mut req = request;
        req.stream = false;
        let out = egress::build_request(&req, model, target(d, family))?;
        let resp = post(clients, up, d, url, family, &out.body).await?;
        let body = json_body(resp, Duration::from_millis(d.timeouts.total_ms), family).await?;
        let mut parsed = egress::parse_response(
            &body,
            req.id.clone(),
            req.model.clone(),
            origin(d, family),
            &out.tools,
            &out.returned,
        )?;
        parsed.warnings = with_warnings(out.warnings, parsed.warnings);
        Ok(parsed)
    }

    /// Streaming call to `url` for `model`, as [`complete`].
    pub async fn stream(
        clients: &HttpClients,
        up: &Upstream,
        d: &Deployment,
        request: CanonicalRequest,
        url: &str,
        model: &str,
        family: ProviderFamily,
    ) -> Result<EventStream, CanonicalError> {
        let mut req = request;
        req.stream = true;
        let out = egress::build_request(&req, model, target(d, family))?;
        let resp = post(clients, up, d, url, family, &out.body).await?;
        let multi = req
            .generation
            .as_ref()
            .and_then(|g| g.n)
            .is_some_and(|n| n > 1);
        let mut parser = StreamParser::new(
            req.id.clone(),
            req.model.clone(),
            origin(d, family),
            multi,
            out.tools,
        )
        .returning(out.returned);
        let mut warnings = Some(out.warnings);
        let events = sse(
            resp,
            Duration::from_millis(d.timeouts.stream_idle_ms),
            Duration::from_millis(d.timeouts.total_ms),
            family,
        );
        let mut done = false;
        let stream = events
            .map(Some)
            .chain(futures::stream::once(async { None }))
            .flat_map(move |item| {
                let batch: Vec<Result<StreamEvent, CanonicalError>> = if done {
                    vec![]
                } else {
                    match item {
                        Some(Ok(ev)) if ev.data == "[DONE]" => {
                            done = true;
                            parser.finish().into_iter().map(Ok).collect()
                        }
                        Some(Ok(ev)) => match serde_json::from_str(&ev.data) {
                            Ok(chunk) => parser.on_chunk(&chunk).into_iter().map(Ok).collect(),
                            Err(e) => {
                                done = true;
                                vec![Err(CanonicalError {
                                    category: lgw_canonical::ErrorCategory::ProviderError,
                                    retryable: false,
                                    retry_after: None,
                                    message: format!("invalid chunk from the provider: {e}"),
                                    field: None,
                                    provider: None,
                                    code: None,
                                })]
                            }
                        },
                        Some(Err(e)) => {
                            done = true;
                            vec![Err(e)]
                        }
                        None => {
                            done = true;
                            parser.finish().into_iter().map(Ok).collect()
                        }
                    }
                };
                let batch = batch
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
                    .collect::<Vec<_>>();
                futures::stream::iter(batch)
            });
        Ok(Box::pin(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::post;
    use lgw_canonical::{ClientContext, Dialect, Message, Role};
    use lgw_spi::{DeploymentHints, Timeouts};

    async fn fake_server(sse_body: &'static str) -> String {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |axum::Json(body): axum::Json<serde_json::Value>| async move {
                assert_eq!(body["model"], "tiny");
                if body["stream"] == true {
                    ([("content-type", "text/event-stream")], sse_body.to_string()).into_response_parts()
                } else {
                    ([("content-type", "application/json")], r#"{"id":"x","choices":[{"index":0,"message":{"role":"assistant","content":"ok","reasoning":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2,"total_tokens":7}}"#.to_string()).into_response_parts()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    trait IntoParts {
        fn into_response_parts(self) -> axum::response::Response;
    }
    impl IntoParts for ([(&'static str, &'static str); 1], String) {
        fn into_response_parts(self) -> axum::response::Response {
            use axum::response::IntoResponse;
            self.into_response()
        }
    }

    fn deployment(base_url: String) -> Deployment {
        Deployment {
            id: "dep_test0001".into(),
            family: ProviderFamily::OpenaiCompatible,
            upstream_model: "tiny".into(),
            base_url: Some(base_url),
            timeouts: Timeouts::default(),
            hints: DeploymentHints::default(),
            credential: None,
            extra_headers: Default::default(),
        }
    }

    fn request() -> CanonicalRequest {
        CanonicalRequest {
            id: "req_1".into(),
            model: "local".into(),
            system: None,
            messages: vec![Message {
                role: Role::User,
                content: vec![lgw_canonical::ContentBlock::Text {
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
                forwardable_headers: None,
                metadata: None,
                constraints: None,
                unknown_fields: None,
            },
            ext: None,
        }
    }

    #[tokio::test]
    async fn complete_and_stream_against_a_fake_server() {
        let sse_body = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Ci\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ao\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n\
data: [DONE]\n\n";
        let base = fake_server(sse_body).await;
        let adapter = OpenAiCompatibleAdapter::new();
        let d = deployment(base);

        let resp = adapter.complete(&d, request()).await.unwrap();
        assert_eq!(resp.usage.input_tokens, 5);
        assert_eq!(resp.choices[0].output.content.len(), 2, "reasoning + text");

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

    #[tokio::test]
    async fn connection_refused_is_a_retryable_connect_error() {
        let adapter = OpenAiCompatibleAdapter::new();
        let err = adapter
            .complete(&deployment("http://127.0.0.1:9".into()), request())
            .await
            .unwrap_err();
        assert!(err.retryable);
        assert_eq!(
            err.provider.unwrap().code.as_deref(),
            Some(lgw_adapter_common::CONNECT_ERROR)
        );
    }

    #[tokio::test]
    async fn the_egress_rules_apply_to_names_and_to_addresses() {
        use lgw_egress::{AllowEntry, Rules};
        let base = fake_server("").await;
        let port = base.rsplit(':').next().unwrap().to_string();
        let by_name = format!("http://localhost:{port}");
        let none = OpenAiCompatibleAdapter::with_egress(Rules::new(Vec::new().into(), "org_a"));
        for url in [base.clone(), by_name.clone()] {
            let err = none
                .complete(&deployment(url.clone()), request())
                .await
                .unwrap_err();
            assert!(err.retryable, "{url}");
            assert_eq!(err.message, "cannot connect to the provider", "{url}");
            assert_eq!(
                err.provider.unwrap().code.as_deref(),
                Some(lgw_adapter_common::EGRESS_DENIED),
                "{url}"
            );
        }
        let listed = OpenAiCompatibleAdapter::with_egress(Rules::new(
            vec![AllowEntry {
                cidr_or_host: "127.0.0.1/32".into(),
                ports: vec![port.parse().unwrap()],
                organization_ids: vec!["org_a".into()],
                note: None,
            }]
            .into(),
            "org_a",
        ));
        for url in [base, by_name] {
            let resp = listed.complete(&deployment(url), request()).await.unwrap();
            assert_eq!(resp.usage.output_tokens, 2);
        }
    }

    /// A provider cannot send the node somewhere else: its redirect is an answer like any
    /// other, and the place it names never gets the request, nor the credential in it.
    #[tokio::test]
    async fn a_redirect_is_never_followed() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use lgw_egress::{AllowEntry, Rules};

        static REACHED: AtomicUsize = AtomicUsize::new(0);
        async fn serve(app: Router) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            format!("http://{addr}")
        }
        let elsewhere = serve(Router::new().fallback(|| async {
            REACHED.fetch_add(1, Ordering::SeqCst);
            "not for the node"
        }))
        .await;
        let location = format!("{elsewhere}/v1/chat/completions");
        let provider = serve(Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let location = location.clone();
                // 307 asks to send the same request again, body and headers included.
                async move {
                    (
                        axum::http::StatusCode::TEMPORARY_REDIRECT,
                        [("location", location)],
                    )
                }
            }),
        ))
        .await;

        // Loopback is allowed on every port: only the redirect is in the way.
        let adapter = OpenAiCompatibleAdapter::with_egress(Rules::new(
            vec![AllowEntry {
                cidr_or_host: "127.0.0.1/32".into(),
                ports: Vec::new(),
                organization_ids: vec!["org_a".into()],
                note: None,
            }]
            .into(),
            "org_a",
        ));
        let err = adapter
            .complete(&deployment(provider.clone()), request())
            .await
            .unwrap_err();
        assert_eq!(err.provider.unwrap().http_status, Some(307));
        let mut streamed = request();
        streamed.stream = true;
        assert!(
            adapter
                .stream(&deployment(provider), streamed)
                .await
                .is_err()
        );
        assert_eq!(REACHED.load(Ordering::SeqCst), 0);
    }

    fn embedding_request(model: &str) -> EmbeddingRequest {
        serde_json::from_value(serde_json::json!({
            "id": "req_e1",
            "model": model,
            "inputs": [{"type": "text", "text": "uno"}, {"type": "text", "text": "due"}],
            "dimensions": 2,
            "client": {"dialect": "embeddings", "api_key_id": "key_1"},
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn embeddings_ask_base64_and_come_back_as_numbers() {
        let app = Router::new().route(
            "/v1/embeddings",
            post(
                |axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(
                        body,
                        serde_json::json!({
                            "model": "tiny",
                            "input": ["uno", "due"],
                            "dimensions": 2,
                            "encoding_format": "base64",
                        })
                    );
                    // 1.0, 0.5 and -2.0, 0.25 as little-endian float32.
                    axum::Json(serde_json::json!({
                        "object": "list",
                        "data": [
                            {"object": "embedding", "index": 1, "embedding": "AAAAwAAAgD4="},
                            {"object": "embedding", "index": 0, "embedding": "AACAPwAAAD8="},
                        ],
                        "usage": {"prompt_tokens": 2, "total_tokens": 2},
                    }))
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let adapter = OpenAiCompatibleAdapter::new();
        assert!(adapter.descriptor().supports_embeddings);
        let resp = adapter
            .embed(
                &deployment(format!("http://{addr}")),
                embedding_request("embed-local"),
            )
            .await
            .unwrap();
        let vectors: Vec<&[f32]> = resp
            .embeddings
            .iter()
            .map(|e| e.vector.as_slice())
            .collect();
        assert_eq!(vectors, [&[1.0, 0.5][..], &[-2.0, 0.25][..]]);
        assert_eq!(resp.model, "embed-local");
        assert_eq!(resp.usage.input_tokens, 2);
        assert_eq!(resp.deployment.unwrap().deployment, "dep_test0001");
    }

    #[tokio::test]
    async fn every_request_carries_the_credential_and_the_static_headers() {
        use axum::http::HeaderMap;
        // The static headers cannot replace the credential.
        fn check(h: &HeaderMap) {
            assert_eq!(h["authorization"], "Bearer vllm-token");
            assert_eq!(h["x-tenant"], "acme");
        }
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(|h: HeaderMap| async move {
                    check(&h);
                    axum::Json(serde_json::json!({"id": "x", "choices": [{"index": 0,
                        "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}}))
                }),
            )
            .route(
                "/v1/embeddings",
                post(|h: HeaderMap| async move {
                    check(&h);
                    axum::Json(serde_json::json!({"object": "list", "data": [
                        {"object": "embedding", "index": 0, "embedding": "AACAPwAAAD8="},
                        {"object": "embedding", "index": 1, "embedding": "AACAPwAAAD8="}],
                        "usage": {"prompt_tokens": 2, "total_tokens": 2}}))
                }),
            )
            .route(
                "/v1/models",
                axum::routing::get(|h: HeaderMap| async move {
                    check(&h);
                    axum::Json(serde_json::json!({"object": "list", "data": []}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let mut d = deployment(format!("http://{addr}"));
        d.credential = Some(lgw_spi::Credential::new("vllm-token"));
        d.extra_headers = [
            ("x-tenant".to_string(), "acme".to_string()),
            ("Authorization".to_string(), "Bearer not-this".to_string()),
        ]
        .into();
        let adapter = OpenAiCompatibleAdapter::new();
        adapter.complete(&d, request()).await.unwrap();
        adapter
            .embed(&d, embedding_request("embed-local"))
            .await
            .unwrap();
        assert_eq!(adapter.health(&d).await, Health::Healthy);

        d.extra_headers = [("bad header".to_string(), "x".to_string())].into();
        let err = adapter.complete(&d, request()).await.unwrap_err();
        assert_eq!(err.category, lgw_canonical::ErrorCategory::ProviderError);
        assert!(!err.message.contains("vllm-token"), "{}", err.message);
    }
}
