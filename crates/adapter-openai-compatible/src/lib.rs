//! `ProviderAdapter` for OpenAI-compatible servers (Ollama, vLLM, LM Studio).
//!
//! Local models do not go through Bifrost (ADR-0018): this adapter calls
//! `{base_url}/v1/chat/completions` directly and translates with `lgw-dialect-chat`.
//! What a server does not support (for example `n > 1` on Ollama) is declared in the
//! deployment's capabilities and refused before the call. The [`chat`] module is shared
//! with the Bifrost adapter, which sends the same format to OpenAI.

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use lgw_adapter_common::{HttpClients, json_body, send, sse};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ProviderFamily, ProviderOrigin,
    StreamEvent, Warning,
};
use lgw_dialect_chat::egress::{self, StreamParser, Target};
use lgw_spi::{AdapterDescriptor, Deployment, EventStream, Health, ProviderAdapter};

/// The adapter. Stateless apart from pooled HTTP clients.
#[derive(Debug, Default)]
pub struct OpenAiCompatibleAdapter {
    clients: HttpClients,
}

impl OpenAiCompatibleAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    fn url(d: &Deployment, path: &str) -> Result<String, CanonicalError> {
        let base = d
            .base_url
            .as_deref()
            .ok_or_else(|| lgw_spi::unsupported("openai-compatible deployment without base_url"))?;
        Ok(format!("{}{path}", base.trim_end_matches('/')))
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiCompatibleAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "openai_compatible".into(),
            families: vec![ProviderFamily::OpenaiCompatible],
            supports_streaming: true,
            supports_embeddings: false,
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
            d,
            request,
            &url,
            &d.upstream_model,
            ProviderFamily::OpenaiCompatible,
        )
        .await
    }

    async fn health(&self, d: &Deployment) -> Health {
        let Ok(url) = Self::url(d, "/v1/models") else {
            return Health::Unhealthy;
        };
        let rb = self.clients.get(d.timeouts.connect_ms).get(url);
        match send(rb, Duration::from_secs(5), ProviderFamily::OpenaiCompatible).await {
            Ok(_) => Health::Healthy,
            Err(_) => Health::Unhealthy,
        }
    }
}

/// One Chat Completions call, translated with `lgw-dialect-chat`. Shared with the Bifrost
/// adapter, which sends the same format to `/openai_passthrough/v1/chat/completions`.
pub mod chat {
    use super::*;

    fn origin(d: &Deployment, family: ProviderFamily) -> ProviderOrigin {
        ProviderOrigin {
            family,
            deployment: d.id.clone(),
            model: Some(d.upstream_model.clone()),
        }
    }

    /// What each family takes on Chat Completions, beyond the deployment's capabilities
    /// (docs/spec/bifrost.md, rules 11 and 12).
    fn target(d: &Deployment, family: ProviderFamily) -> Target {
        use ProviderFamily::{Google, Openai, Xai};
        Target {
            reasoning: d.hints.reasoning,
            // Bifrost asks Gemini for `candidateCount` but returns the first candidate only.
            supports_n: d.hints.supports_n && family != Google,
            max_completion_tokens: matches!(family, Openai | Xai),
            no_reasoning_with_tools: family == Openai,
            no_minimal_effort: family == Xai,
            no_penalties: family == Xai,
            no_stop_with_reasoning: family == Xai,
            no_seed_or_parallel: family == Google,
        }
    }

    /// True when Chat Completions would lose the reasoning of `req` to rule 11 on this
    /// deployment (docs/spec/bifrost.md): the Bifrost adapter then uses Responses.
    pub fn drops_reasoning(d: &Deployment, req: &CanonicalRequest, family: ProviderFamily) -> bool {
        egress::drops_reasoning_for_tools(req, target(d, family))
    }

    async fn post(
        clients: &HttpClients,
        d: &Deployment,
        url: &str,
        family: ProviderFamily,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response, CanonicalError> {
        let rb = clients.get(d.timeouts.connect_ms).post(url).json(body);
        send(rb, Duration::from_millis(d.timeouts.first_byte_ms), family).await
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
        d: &Deployment,
        request: CanonicalRequest,
        url: &str,
        model: &str,
        family: ProviderFamily,
    ) -> Result<CanonicalResponse, CanonicalError> {
        let mut req = request;
        req.stream = false;
        let out = egress::build_request(&req, model, target(d, family))?;
        let resp = post(clients, d, url, family, &out.body).await?;
        let body = json_body(resp, Duration::from_millis(d.timeouts.total_ms), family).await?;
        let mut parsed = egress::parse_response(
            &body,
            req.id.clone(),
            req.model.clone(),
            origin(d, family),
            &out.freeform_tools,
        )?;
        parsed.warnings = with_warnings(out.warnings, parsed.warnings);
        Ok(parsed)
    }

    /// Streaming call to `url` for `model`, as [`complete`].
    pub async fn stream(
        clients: &HttpClients,
        d: &Deployment,
        request: CanonicalRequest,
        url: &str,
        model: &str,
        family: ProviderFamily,
    ) -> Result<EventStream, CanonicalError> {
        let mut req = request;
        req.stream = true;
        let out = egress::build_request(&req, model, target(d, family))?;
        let resp = post(clients, d, url, family, &out.body).await?;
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
            out.freeform_tools,
        );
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
}
