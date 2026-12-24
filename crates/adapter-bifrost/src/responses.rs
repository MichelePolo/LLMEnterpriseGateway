//! OpenAI through Bifrost's passthrough on `/v1/responses`, for translated requests that
//! ask for reasoning together with function tools: OpenAI refuses the pair on Chat
//! Completions (docs/spec/bifrost.md, rule 11). Translation in `lgw-dialect-responses`.

use std::time::Duration;

use futures::StreamExt;
use lgw_adapter_common::{HttpClients, Upstream, json_body, sse};
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ErrorCategory, ProviderFamily,
    StreamEvent, Warning,
};
use lgw_dialect_responses::egress::{self, StreamParser, Target};
use lgw_spi::{Deployment, EventStream};

use crate::{BifrostAdapter, with_warnings};

const FAMILY: ProviderFamily = ProviderFamily::Openai;

fn target(d: &Deployment) -> Target {
    Target {
        reasoning: d.hints.reasoning,
    }
}

async fn post(
    clients: &HttpClients,
    up: &Upstream,
    d: &Deployment,
    url: &str,
    body: &serde_json::Value,
) -> Result<reqwest::Response, CanonicalError> {
    let rb = clients.get(d.timeouts.connect_ms).post(url).json(body);
    up.send(rb, Duration::from_millis(d.timeouts.first_byte_ms), FAMILY)
        .await
}

/// The warnings `req` gets on Responses, without the call; `None` if the translation
/// fails.
pub(crate) fn request_warnings(d: &Deployment, req: &CanonicalRequest) -> Option<Vec<Warning>> {
    egress::build_request(req, &d.upstream_model, target(d))
        .ok()
        .map(|out| out.warnings)
}

/// Non-streaming call.
pub(crate) async fn complete(
    clients: &HttpClients,
    up: &Upstream,
    d: &Deployment,
    request: CanonicalRequest,
    url: &str,
) -> Result<CanonicalResponse, CanonicalError> {
    let mut req = request;
    req.stream = false;
    let out = egress::build_request(&req, &d.upstream_model, target(d))?;
    let resp = post(clients, up, d, url, &out.body).await?;
    let body = json_body(resp, Duration::from_millis(d.timeouts.total_ms), FAMILY).await?;
    let mut parsed = egress::parse_response(
        &body,
        req.id.clone(),
        req.model.clone(),
        BifrostAdapter::origin(d),
    )?;
    parsed.warnings = with_warnings(out.warnings, parsed.warnings);
    Ok(parsed)
}

/// Streaming call.
pub(crate) async fn stream(
    clients: &HttpClients,
    up: &Upstream,
    d: &Deployment,
    request: CanonicalRequest,
    url: &str,
) -> Result<EventStream, CanonicalError> {
    let mut req = request;
    req.stream = true;
    let out = egress::build_request(&req, &d.upstream_model, target(d))?;
    let resp = post(clients, up, d, url, &out.body).await?;
    let mut parser =
        StreamParser::new(req.id.clone(), req.model.clone(), BifrostAdapter::origin(d));
    let mut warnings = Some(out.warnings);
    let events = sse(
        resp,
        Duration::from_millis(d.timeouts.stream_idle_ms),
        Duration::from_millis(d.timeouts.total_ms),
        FAMILY,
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
                        Err(e) => {
                            parser.finish();
                            vec![Err(CanonicalError {
                                category: ErrorCategory::ProviderError,
                                retryable: false,
                                retry_after: None,
                                message: format!("invalid event from the provider: {e}"),
                                field: None,
                                provider: None,
                                code: None,
                            })]
                        }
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
