//! Provider test (`POST .../providers/{id}/test`, docs/spec/admin-api.md#operazioni-speciali):
//! lists the models a provider offers, with what the server declares about them, to
//! prefill deployments. A connected node runs it with its own network, DNS and Bifrost;
//! without one the control plane runs it (ADR-0035). Self-hosted servers are called
//! directly; vendor families are listed through Bifrost: by Bifrost itself, or through the
//! provider's passthrough when the saved credential goes as a direct key (the knowledge of
//! its API is in `lgw-adapter-bifrost::catalog`, invariant 2).
//!
//! A self-hosted server is chosen by an organization admin, so the call is an SSRF
//! surface: the egress rules are checked again, the checked addresses are pinned (no
//! second DNS resolution), redirects are not followed, bodies are capped, and only parsed
//! fields go back to the caller, never the remote body or its error text. Like the
//! traffic, the test sends the provider's credential (ADR-0032): to a self-hosted server as
//! `Authorization: Bearer` with the static headers, to Bifrost as a direct key. Bifrost's
//! address comes from the installation (`GATEWAY_BIFROST_URL` on the control plane, the
//! snapshot on a node), not from an admin, so it is not an egress destination; the other
//! limits apply to it too.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

use serde_json::{Map, Value, json};

use lgw_adapter_bifrost::catalog as bifrost;

use crate::egress::outbound::{Outbound, ProxyFailure, proxy_failure};
use crate::egress::{self, AllowEntry, Refusal};

/// Largest body read from the server.
const MAX_BODY: usize = 4 << 20;
/// Models reported at most (and `/api/show` calls made at most).
const MAX_MODELS: usize = 200;
/// Timeout of one HTTP call, and of the whole test.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// Who runs the test: only the words of some failures change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    ControlPlane,
    Node,
}

/// How the test reaches the listing.
pub enum Via<'a> {
    /// A self-hosted server at its `base_url`, within the egress rules.
    Direct { base_url: &'a str },
    /// Bifrost at the installation's address, for the vendor families.
    Bifrost { address: &'a str },
}

/// What the test needs to know about the provider.
pub struct Target<'a> {
    pub runner: Runner,
    pub org_id: &'a str,
    pub family: &'a str,
    pub via: Via<'a>,
    pub connect_ms: u64,
    /// The credential to send, as the nodes do.
    pub credential: Option<&'a str>,
    /// Static headers of a self-hosted provider.
    pub extra_headers: &'a BTreeMap<String, String>,
}

/// Failure codes of `ProviderTestResult.error.code` in admin.yaml.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Unreachable,
    Dns,
    Tls,
    Unauthorized,
    NotFound,
    Timeout,
    Egress(String),
    Proxy(ProxyFailure),
    /// Bifrost itself refused, before any provider, with its reason.
    Refused(String),
    /// Bifrost listed with a key of its own instead of the saved credential.
    DirectKeysDisabled,
    Unexpected(&'static str),
}

impl Failure {
    fn code(&self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Dns => "dns_error",
            Self::Tls => "tls_error",
            Self::Unauthorized | Self::Refused(_) => "unauthorized",
            Self::NotFound => "not_found",
            Self::Timeout => "timeout",
            Self::Egress(_) => "egress_denied",
            Self::Proxy(ProxyFailure::Unreachable) => "proxy_unreachable",
            Self::Proxy(ProxyFailure::Refused) => "proxy_refused",
            Self::DirectKeysDisabled => "direct_keys_disabled",
            Self::Unexpected(_) => "unexpected_response",
        }
    }

    /// Fixed messages: our own words, never the server's (Bifrost's refusal reason is a
    /// token of the installation's own sidecar).
    fn message(&self, runner: Runner, via_bifrost: bool, credential: bool) -> String {
        match self {
            Self::Unreachable if via_bifrost && runner == Runner::Node => {
                "The node does not reach Bifrost at the address of its snapshot.".into()
            }
            Self::Unreachable if via_bifrost => {
                "The control plane does not reach Bifrost at GATEWAY_BIFROST_URL.".into()
            }
            Self::Unreachable => "The server does not accept connections.".into(),
            Self::Dns => "The host name does not resolve.".into(),
            Self::Tls => "The TLS handshake failed.".into(),
            Self::Unauthorized if credential => "The provider refused the credential.".into(),
            Self::Unauthorized if via_bifrost => {
                "The provider refused the key that Bifrost holds for it: save the provider's credential.".into()
            }
            Self::Unauthorized => {
                "The server asks for credentials: save the provider's credential.".into()
            }
            Self::Refused(reason) if reason == "provider_not_configured" => {
                "Bifrost has no key for this provider: save the provider's credential.".into()
            }
            Self::Refused(reason) => format!(
                "Bifrost refused the listing before the provider ({reason}): check its governance settings, for example its virtual keys."
            ),
            Self::DirectKeysDisabled => {
                "Bifrost listed the models with a key of its own, not the saved credential: turn on its direct keys (Allow Direct API Keys), or the nodes will refuse its answers.".into()
            }
            Self::NotFound => "The server has no model listing at this address.".into(),
            Self::Timeout => "The server did not answer in time.".into(),
            Self::Egress(why) => why.clone(),
            Self::Proxy(failure) => failure.to_string(),
            Self::Unexpected(what) => format!("Unexpected response: {what}."),
        }
    }
}

fn classify(e: &reqwest::Error) -> Failure {
    if let Some(failure) = proxy_failure(e) {
        return Failure::Proxy(failure);
    }
    if e.is_timeout() {
        return Failure::Timeout;
    }
    if e.is_connect() {
        let mut source = std::error::Error::source(e);
        while let Some(s) = source {
            let text = s.to_string().to_ascii_lowercase();
            if text.contains("certificate") || text.contains("tls") {
                return Failure::Tls;
            }
            source = s.source();
        }
        return Failure::Unreachable;
    }
    Failure::Unexpected("the connection broke")
}

/// One HTTP client (pinned to the checked addresses for a direct call), the headers every
/// call carries, plus the latency of the first call.
struct Probe {
    client: reqwest::Client,
    base: String,
    bifrost: bool,
    headers: HeaderMap,
    started: Instant,
    first_ms: Option<u64>,
}

/// The headers of every call: the credential in the form the node sends it, and the static
/// headers of a self-hosted server. Values that HTTP does not allow are never quoted.
fn headers(t: &Target<'_>) -> Result<HeaderMap, Failure> {
    let mut pairs: Vec<(&str, String, bool)> = Vec::new();
    match (&t.via, t.credential) {
        (Via::Direct { .. }, credential) => {
            pairs.extend(
                t.extra_headers
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone(), false)),
            );
            if let Some(c) = credential {
                pairs.push(("authorization", format!("Bearer {c}"), true));
            }
        }
        (Via::Bifrost { .. }, Some(c)) => {
            for (k, v) in bifrost::direct_key_headers(t.family, c)
                .into_iter()
                .flatten()
            {
                pairs.push((k, v, k != "x-bf-direct-key"));
            }
        }
        (Via::Bifrost { .. }, None) => {}
    }
    let mut out = HeaderMap::new();
    for (name, value, secret) in pairs {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Failure::Unexpected("a static header name that HTTP does not allow"))?;
        let mut value = HeaderValue::from_str(&value)
            .map_err(|_| Failure::Unexpected("a header value that HTTP does not allow"))?;
        value.set_sensitive(secret);
        out.insert(name, value);
    }
    Ok(out)
}

impl Probe {
    async fn new(allowlist: &[AllowEntry], t: &Target<'_>) -> Result<Self, Failure> {
        let (builder, base, bifrost) = match t.via {
            Via::Direct { base_url } => {
                let found = egress::resolve(allowlist, t.org_id, base_url)
                    .await
                    .map_err(|r| match r {
                        Refusal::Unresolved(_) => Failure::Dns,
                        Refusal::Denied(why) => Failure::Egress(why),
                        Refusal::Invalid(_) => Failure::Unexpected("the provider URL is not valid"),
                    })?;
                (found.client(), base_url, false)
            }
            Via::Bifrost { address } => (Outbound::installed().direct(), address, true),
        };
        let client = builder
            .connect_timeout(Duration::from_millis(t.connect_ms))
            .timeout(CALL_TIMEOUT)
            .build()
            .map_err(|_| Failure::Unexpected("the HTTP client could not start"))?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_string(),
            bifrost,
            headers: headers(t)?,
            started: Instant::now(),
            first_ms: None,
        })
    }

    async fn get(&mut self, path: &str) -> Result<Value, Failure> {
        self.get_with(path, &[]).await.map(|(body, _)| body)
    }

    /// A GET with headers of its own; the response headers come back with the body.
    async fn get_with(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
    ) -> Result<(Value, HeaderMap), Failure> {
        let mut request = self.client.get(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        self.send(request).await
    }

    async fn post(&mut self, path: &str, body: &Value) -> Result<Value, Failure> {
        let request = self.client.post(format!("{}{path}", self.base)).json(body);
        self.send(request).await.map(|(body, _)| body)
    }

    async fn send(
        &mut self,
        request: reqwest::RequestBuilder,
    ) -> Result<(Value, HeaderMap), Failure> {
        let request = request.headers(self.headers.clone());
        let mut resp = request.send().await.map_err(|e| classify(&e))?;
        let headers = resp.headers().clone();
        self.first_ms
            .get_or_insert(self.started.elapsed().as_millis() as u64);
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(Failure::Unexpected("a redirect, which is not followed"));
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| classify(&e))? {
            if body.len() + chunk.len() > MAX_BODY {
                return Err(Failure::Unexpected("a body larger than 4 MiB"));
            }
            body.extend_from_slice(&chunk);
        }
        let parsed = serde_json::from_slice::<Value>(&body);
        if !(200..300).contains(&status) {
            // Bifrost names its own refusals; the body of any other server stays unread.
            if self.bifrost
                && let Some(reason) = parsed.as_ref().ok().and_then(bifrost::refusal_reason)
            {
                return Err(Failure::Refused(reason));
            }
            return Err(match status {
                401 | 403 => Failure::Unauthorized,
                404 => Failure::NotFound,
                _ => Failure::Unexpected("an HTTP error status"),
            });
        }
        parsed
            .map(|body| (body, headers))
            .map_err(|_| Failure::Unexpected("a body that is not JSON"))
    }
}

/// Runs the test with the egress rules `allowlist`; the result is a `ProviderTestResult`
/// without `tested_from` (failures included).
pub async fn run(allowlist: &[AllowEntry], t: Target<'_>) -> Value {
    let mut latency = None;
    let outcome = match tokio::time::timeout(TOTAL_TIMEOUT, list(allowlist, &t, &mut latency)).await
    {
        Ok(outcome) => outcome,
        Err(_) => Err(Failure::Timeout),
    };
    let mut out = match outcome {
        Ok(Listing { catalog, observed }) => {
            let mut out = json!({
                "ok": true,
                "models": catalog.iter().map(|m| m["id"].clone()).collect::<Vec<_>>(),
                "catalog": catalog,
            });
            if let Some((value, model)) = observed {
                out["default_context_window"] = json!({"value": value, "model": model});
            }
            out
        }
        Err(f) => {
            let via_bifrost = matches!(t.via, Via::Bifrost { .. });
            let message = f.message(t.runner, via_bifrost, t.credential.is_some());
            json!({"ok": false, "error": {"code": f.code(), "message": message}})
        }
    };
    if let Some(ms) = latency {
        out["latency_ms"] = json!(ms);
    }
    out
}

/// The catalog, and the server's default context with the loaded model that shows it.
struct Listing {
    catalog: Vec<Value>,
    observed: Option<(u32, String)>,
}

impl From<Vec<Value>> for Listing {
    fn from(catalog: Vec<Value>) -> Self {
        Self {
            catalog,
            observed: None,
        }
    }
}

async fn list(
    allowlist: &[AllowEntry],
    t: &Target<'_>,
    latency: &mut Option<u64>,
) -> Result<Listing, Failure> {
    let mut probe = Probe::new(allowlist, t).await?;
    let result = match (&t.via, t.family) {
        (Via::Bifrost { .. }, family) => {
            let direct_key = t.credential.is_some();
            bifrost_models(&mut probe, family, direct_key)
                .await
                .map(Into::into)
        }
        (Via::Direct { .. }, "ollama") => ollama(&mut probe).await,
        (Via::Direct { .. }, _) => openai_models(&mut probe).await.map(Into::into),
    };
    *latency = probe.first_ms;
    result
}

/// Ollama: `/api/tags` lists the models, `/api/show` adds what the listing lacks
/// (capabilities on older servers, the `num_ctx` of the model file), `/api/ps` shows the
/// context of the loaded ones.
async fn ollama(probe: &mut Probe) -> Result<Listing, Failure> {
    let tags = probe.get("/api/tags").await?;
    let entries = tags["models"]
        .as_array()
        .ok_or(Failure::Unexpected("no model list"))?;
    let mut out = Vec::new();
    for tag in entries.iter().take(MAX_MODELS) {
        let Some(name) = tag["name"].as_str().or(tag["model"].as_str()) else {
            continue;
        };
        // One model that does not describe itself does not spoil the list.
        let show = match probe.post("/api/show", &json!({"model": name})).await {
            Ok(show) => show,
            Err(Failure::Timeout) => return Err(Failure::Timeout),
            Err(_) => Value::Null,
        };
        out.push(ollama_model(name, tag, &show));
    }
    // Older servers have no `/api/ps`, and an empty answer is the usual case (models
    // unload after a few minutes): either way the default stays unknown.
    let loaded = match probe.get("/api/ps").await {
        Ok(ps) => ps,
        Err(Failure::Timeout) => return Err(Failure::Timeout),
        Err(_) => Value::Null,
    };
    let observed = observed_default(&out, &loaded);
    Ok(Listing {
        catalog: out,
        observed,
    })
}

/// The server's default context as loaded models show it. A model whose file does not fix
/// `num_ctx` runs with the default, capped by its maximum: loaded below the maximum, it
/// shows exactly the default. Loaded models that disagree (a client can ask for its own
/// `num_ctx`) show nothing certain.
fn observed_default(catalog: &[Value], ps: &Value) -> Option<(u32, String)> {
    let mut seen: Option<(u32, String)> = None;
    for m in ps["models"].as_array().into_iter().flatten() {
        let Some(name) = m["name"].as_str().or(m["model"].as_str()) else {
            continue;
        };
        let Some(entry) = catalog.iter().find(|e| e["id"] == name) else {
            continue;
        };
        let caps = &entry["capabilities"];
        let (Some(loaded), Some(max)) = (
            m["context_length"].as_u64(),
            caps["max_context_window"].as_u64(),
        ) else {
            continue;
        };
        if caps.get("context_window").is_some() || loaded == 0 || loaded >= max {
            continue;
        }
        let loaded = u32::try_from(loaded).unwrap_or(u32::MAX);
        match &seen {
            Some((value, _)) if *value != loaded => return None,
            Some(_) => {}
            None => seen = Some((loaded, name.to_string())),
        }
    }
    seen
}

/// One catalog entry from the `/api/tags` entry and the `/api/show` answer of a model.
fn ollama_model(name: &str, tag: &Value, show: &Value) -> Value {
    let mut caps = Map::new();
    // The server lists everything the model can do, so what is missing is a "no".
    let listed = |v: &Value| {
        v["capabilities"]
            .as_array()
            .filter(|l| !l.is_empty())
            .cloned()
    };
    let declared = listed(show).or_else(|| listed(tag));
    if let Some(list) = declared {
        let has = |c: &str| list.iter().any(|v| v.as_str() == Some(c));
        caps.insert("chat".into(), json!(has("completion")));
        caps.insert("tools".into(), json!(has("tools")));
        caps.insert("vision".into(), json!(has("vision")));
        caps.insert("reasoning".into(), json!(has("thinking")));
        caps.insert("embeddings".into(), json!(has("embedding")));
    }
    let max = ollama_max_context(tag, show);
    if let Some(n) = ollama_context_window(show) {
        // Ollama does not go past the model's maximum, whatever `num_ctx` asks.
        caps.insert("context_window".into(), json!(max.map_or(n, |m| n.min(m))));
    }
    if let Some(m) = max {
        caps.insert("max_context_window".into(), json!(m));
    }
    let mut entry = json!({"id": name, "capabilities": caps});
    let details = &tag["details"];
    for (field, value) in [
        ("remote_host", tag["remote_host"].as_str()),
        ("parameter_size", details["parameter_size"].as_str()),
        ("quantization", details["quantization_level"].as_str()),
    ] {
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            entry[field] = json!(v);
        }
    }
    entry
}

/// The context window to propose for an Ollama model, or `None` to leave it empty.
///
/// The choice (Michele, 2026-12-15): what the server really uses, or nothing. On Ollama
/// 0.40 that is `serving_context_length` of `/api/show` when present, else the `num_ctx`
/// line of its `parameters` (the model file). Without either the server uses its own
/// default (`OLLAMA_CONTEXT_LENGTH`), which the API does not expose: the deployment then
/// takes the provider's `default_context_window`, and is not given a value that would
/// stay behind if the default changed. The trained maximum is not proposed: Ollama
/// silently truncates a prompt longer than what it serves.
fn ollama_context_window(show: &Value) -> Option<u32> {
    let serving = show["serving_context_length"].as_u64();
    let num_ctx = || {
        show["parameters"].as_str()?.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("num_ctx")).then(|| words.next()?.parse::<u64>().ok())?
        })
    };
    serving
        .or_else(num_ctx)
        .filter(|n| *n > 0)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// The trained maximum of an Ollama model: `details.context_length` of `/api/tags`, or
/// `model_info.<arch>.context_length` of `/api/show`.
fn ollama_max_context(tag: &Value, show: &Value) -> Option<u32> {
    let from_info = || {
        show["model_info"]
            .as_object()?
            .iter()
            .find(|(k, _)| k.ends_with(".context_length"))?
            .1
            .as_u64()
    };
    tag["details"]["context_length"]
        .as_u64()
        .or_else(from_info)
        .filter(|n| *n > 0)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// A result for a test that could not start, in our own words. `code` is one of the
/// failure codes of `ProviderTestResult.error.code`.
pub fn not_started(code: &'static str, message: &str) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message}})
}

/// Vendor families, listed through Bifrost: names and token limits; the other capabilities
/// keep the values of the family. With the saved credential the listing must say, like an
/// inference answer to a node, that Bifrost used it (rule 13).
async fn bifrost_models(
    probe: &mut Probe,
    family: &str,
    direct_key: bool,
) -> Result<Vec<Value>, Failure> {
    let listing = bifrost::listing(family, direct_key)
        .ok_or(Failure::Unexpected("a family Bifrost does not list"))?;
    let (body, headers) = probe.get_with(listing.path(), listing.headers()).await?;
    if direct_key
        && let Some((name, value)) = listing.direct_key_check()
        && headers.get(name).and_then(|v| v.to_str().ok()) != Some(value)
    {
        return Err(Failure::DirectKeysDisabled);
    }
    let models = listing
        .parse(&body)
        .ok_or(Failure::Unexpected("no model list"))?;
    Ok(models
        .into_iter()
        .take(MAX_MODELS)
        .map(|m| {
            let mut caps = Map::new();
            if let Some(n) = m.context_window {
                caps.insert("context_window".into(), json!(n));
            }
            if let Some(n) = m.max_output_tokens {
                caps.insert("max_output_tokens".into(), json!(n));
            }
            let mut entry = json!({"id": m.id, "capabilities": caps});
            if m.deprecated {
                entry["deprecated"] = json!(true);
            }
            entry
        })
        .collect())
}

/// OpenAI-compatible servers (vLLM, LM Studio, others): `/v1/models` gives the names, and
/// vLLM adds `max_model_len`.
async fn openai_models(probe: &mut Probe) -> Result<Vec<Value>, Failure> {
    let list = probe.get("/v1/models").await?;
    let data = list["data"]
        .as_array()
        .ok_or(Failure::Unexpected("no model list"))?;
    Ok(data
        .iter()
        .take(MAX_MODELS)
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let mut caps = Map::new();
            if let Some(n) = m["max_model_len"].as_u64().filter(|n| *n > 0) {
                caps.insert("context_window".into(), json!(n.min(u32::MAX as u64)));
            }
            Some(json!({"id": id, "capabilities": caps}))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Json;
    use axum::Router;
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};

    use super::*;

    /// Shapes seen on Ollama 0.40.22: a local model with `num_ctx`, an embedding model,
    /// a cloud model and a model that cannot chat.
    fn tags() -> Value {
        json!({"models": [
            {"name": "qwen4:64k", "model": "qwen4:64k",
             "details": {"parameter_size": "56.4B", "quantization_level": "Q4_K_M", "context_length": 1048576},
             "capabilities": ["completion", "vision", "tools", "thinking"]},
            {"name": "nomic-embed-text:latest", "model": "nomic-embed-text:latest",
             "details": {"parameter_size": "137M", "quantization_level": "F16", "context_length": 2048},
             "capabilities": ["embedding"]},
            {"name": "minimax-m3:cloud", "model": "minimax-m3:cloud",
             "remote_model": "minimax-m3", "remote_host": "https://ollama.com:443",
             "details": {"parameter_size": "", "context_length": 524288},
             "capabilities": ["completion", "tools", "thinking", "vision"]},
            {"name": "nimble:latest", "model": "nimble:latest", "details": {}, "capabilities": ["decision"]}
        ]})
    }

    async fn show(Json(body): Json<Value>) -> impl IntoResponse {
        match body["model"].as_str() {
            Some("qwen4:64k") => Json(json!({
                "capabilities": ["completion", "vision", "tools", "thinking"],
                "parameters": "num_ctx                        65536\ntemperature                    1",
                "model_info": {"qwen4exp.context_length": 1048576},
                "serving_context_length": 65536
            }))
            .into_response(),
            Some("nimble:latest") => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            _ => Json(json!({"capabilities": [], "model_info": {}})).into_response(),
        }
    }

    /// A fake server; `hits` counts the requests that reached it.
    async fn server(hits: Arc<AtomicUsize>) -> String {
        let count = move |r: axum::extract::Request, n: axum::middleware::Next| {
            let hits = hits.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                n.run(r).await
            }
        };
        let app = Router::new()
            .route("/ollama/api/tags", get(|| async { Json(tags()) }))
            .route("/ollama/api/show", post(show))
            .route(
                "/ollama/api/ps",
                get(|| async {
                    // qwen4:64k runs with its num_ctx; minimax with the server default.
                    Json(json!({"models": [
                        {"name": "qwen4:64k", "model": "qwen4:64k", "context_length": 65536},
                        {"name": "minimax-m3:cloud", "model": "minimax-m3:cloud", "context_length": 262144}
                    ]}))
                }),
            )
            .route(
                "/vllm/v1/models",
                get(|| async {
                    Json(json!({"object": "list", "data": [
                        {"id": "Qwen/Qwen3-8B", "object": "model", "max_model_len": 32768},
                        {"id": "no-length", "object": "model"}
                    ]}))
                }),
            )
            .route(
                "/redirect/v1/models",
                get(|| async {
                    (
                        StatusCode::FOUND,
                        [(header::LOCATION, "http://169.254.169.254/")],
                    )
                }),
            )
            .route(
                "/locked/v1/models",
                get(|| async { StatusCode::UNAUTHORIZED }),
            )
            .route(
                "/huge/v1/models",
                get(|| async { "x".repeat(MAX_BODY + 1) }),
            )
            .route(
                "/bifrost/v1/models",
                get(|| async {
                    Json(json!({"data": [
                        {"id": "openai/gpt-5.4-nano", "context_length": 272000, "max_output_tokens": 128000},
                        {"id": "openai/gpt-4-0613", "is_deprecated": true},
                        {"id": "anthropic/claude-haiku-5-5", "context_length": 1000000}
                    ], "extra_fields": {"request_type": "list_models"}}))
                }),
            )
            .route(
                "/governed/v1/models",
                get(|| async {
                    (StatusCode::UNAUTHORIZED, Json(json!({"type": "virtual_key_required",
                        "extra_fields": {"error_type": "policy_access_denied"}})))
                }),
            )
            .route(
                "/keyed/v1/models",
                get(|h: axum::http::HeaderMap| async move {
                    let ok = h.get("authorization").is_some_and(|v| v == "Bearer vllm-token")
                        && h.get("x-tenant").is_some_and(|v| v == "acme");
                    if ok {
                        Json(json!({"object": "list", "data": [{"id": "keyed", "object": "model"}]}))
                            .into_response()
                    } else {
                        StatusCode::UNAUTHORIZED.into_response()
                    }
                }),
            )
            .route(
                "/direct/v1/models",
                get(|| async {
                    // Bifrost without stored keys and no direct key.
                    (StatusCode::BAD_REQUEST, Json(json!({"type": "no_key_supports_model",
                        "error": {"type": "no_key_supports_model", "message": "no keys found"},
                        "extra_fields": {"provider": "openai"}})))
                }),
            )
            .route(
                "/direct/openai_passthrough/v1/models",
                get(|h: axum::http::HeaderMap| async move {
                    // With a direct key the listing goes through the passthrough, which
                    // names the key used: `sk-ignored` plays a Bifrost with direct keys off.
                    let direct = h.get("x-bf-direct-key").is_some_and(|v| v == "true");
                    let used = match h.get("authorization").and_then(|v| v.to_str().ok()) {
                        Some("Bearer sk-direct") if direct => "header-provided",
                        Some("Bearer sk-ignored") if direct => "stored-openai",
                        _ => return StatusCode::UNAUTHORIZED.into_response(),
                    };
                    (
                        [("x-bifrost-routing-info-key", used)],
                        Json(json!({"object": "list", "data": [
                            {"id": "gpt-5.4-nano", "object": "model", "owned_by": "system"}
                        ]})),
                    )
                        .into_response()
                }),
            )
            .layer(axum::middleware::from_fn(count));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn allow_loopback() -> Vec<AllowEntry> {
        vec![AllowEntry {
            cidr_or_host: "127.0.0.1/32".into(),
            ports: vec![],
            organization_ids: vec![],
            note: None,
        }]
    }

    async fn test(allowlist: &[AllowEntry], family: &str, base_url: &str) -> Value {
        let t = Target {
            runner: Runner::ControlPlane,
            org_id: "org_1",
            family,
            via: Via::Direct { base_url },
            connect_ms: 1_000,
            credential: None,
            extra_headers: &BTreeMap::new(),
        };
        run(allowlist, t).await
    }

    #[tokio::test]
    async fn ollama_models_come_with_what_the_server_declares() {
        let base = server(Arc::default()).await;
        let out = test(&allow_loopback(), "ollama", &format!("{base}/ollama")).await;
        assert_eq!(out["ok"], json!(true), "{out}");
        assert!(out["latency_ms"].is_u64());
        assert_eq!(
            out["models"],
            json!([
                "qwen4:64k",
                "nomic-embed-text:latest",
                "minimax-m3:cloud",
                "nimble:latest"
            ])
        );
        let catalog = out["catalog"].as_array().unwrap();
        assert_eq!(
            catalog[0]["capabilities"],
            json!({"chat": true, "tools": true, "vision": true, "reasoning": true,
                "embeddings": false, "context_window": 65536, "max_context_window": 1048576})
        );
        assert_eq!(
            out["default_context_window"],
            json!({"value": 262144, "model": "minimax-m3:cloud"})
        );
        assert_eq!(catalog[0]["parameter_size"], json!("56.4B"));
        assert_eq!(catalog[0]["quantization"], json!("Q4_K_M"));
        assert_eq!(catalog[1]["capabilities"]["chat"], json!(false));
        assert_eq!(catalog[1]["capabilities"]["embeddings"], json!(true));
        assert_eq!(
            catalog[1]["capabilities"]["max_context_window"],
            json!(2048)
        );
        assert!(catalog[1]["capabilities"].get("context_window").is_none());
        assert_eq!(catalog[2]["remote_host"], json!("https://ollama.com:443"));
        assert!(
            catalog[2].get("parameter_size").is_none(),
            "empty values are left out"
        );
        // `/api/show` failed for this one: the listing still says it cannot chat.
        assert_eq!(catalog[3]["capabilities"]["chat"], json!(false));
    }

    #[test]
    fn the_context_window_is_what_the_server_uses() {
        let show = |v: Value| ollama_context_window(&v);
        // The server says it: that wins, even over a larger num_ctx (nomic-embed-text).
        assert_eq!(
            show(json!({"serving_context_length": 2048, "parameters": "num_ctx 8192"})),
            Some(2048)
        );
        // Only the model file says it.
        assert_eq!(
            show(
                json!({"parameters": "temperature                    1\nnum_ctx                        65536"})
            ),
            Some(65536)
        );
        // Neither: the server default applies, which the API does not tell.
        assert_eq!(
            show(json!({"model_info": {"qwen4exp.context_length": 1048576}})),
            None
        );
        assert_eq!(show(json!({"parameters": "num_ctx abc"})), None);
    }

    #[test]
    fn num_ctx_does_not_go_past_the_model_maximum() {
        let tag = json!({"details": {"context_length": 2048}});
        let entry = ollama_model("nomic", &tag, &json!({"parameters": "num_ctx 8192"}));
        assert_eq!(
            entry["capabilities"],
            json!({"context_window": 2048, "max_context_window": 2048})
        );
        // Without the listing's details the maximum comes from `model_info`.
        let show = json!({"model_info": {"gemma4.context_length": 262144}});
        assert_eq!(ollama_max_context(&json!({}), &show), Some(262_144));
    }

    #[test]
    fn loaded_models_show_the_server_default_only_when_certain() {
        let entry = |id: &str, own: Option<u32>, max: u32| {
            let mut caps = json!({"max_context_window": max});
            if let Some(n) = own {
                caps["context_window"] = json!(n);
            }
            json!({"id": id, "capabilities": caps})
        };
        let catalog = [
            entry("gemma", None, 262_144),
            entry("qwen-1m", None, 1_048_576),
            entry("qwen-64k", Some(65_536), 1_048_576),
            entry("other-1m", None, 1_048_576),
        ];
        let ps = |loaded: Value| json!({"models": loaded});
        // At its maximum the model hides the default; with its own num_ctx it is not about
        // the default at all.
        let quiet = ps(json!([
            {"name": "gemma", "context_length": 262144},
            {"name": "qwen-64k", "context_length": 65536}
        ]));
        assert_eq!(observed_default(&catalog, &quiet), None);
        let clear = ps(json!([
            {"name": "gemma", "context_length": 262144},
            {"name": "qwen-1m", "context_length": 262144}
        ]));
        assert_eq!(
            observed_default(&catalog, &clear),
            Some((262_144, "qwen-1m".into()))
        );
        // Another client loaded a model with its own num_ctx: no certain answer.
        let mixed = ps(json!([
            {"name": "qwen-1m", "context_length": 262144},
            {"name": "other-1m", "context_length": 8192}
        ]));
        assert_eq!(observed_default(&catalog, &mixed), None);
        assert_eq!(observed_default(&catalog, &Value::Null), None);
    }

    #[tokio::test]
    async fn vllm_reports_its_context_window() {
        let base = server(Arc::default()).await;
        let out = test(&allow_loopback(), "vllm", &format!("{base}/vllm")).await;
        assert_eq!(out["ok"], json!(true), "{out}");
        assert_eq!(
            out["catalog"][0]["capabilities"],
            json!({"context_window": 32768})
        );
        assert_eq!(
            out["catalog"][1],
            json!({"id": "no-length", "capabilities": {}})
        );
    }

    #[tokio::test]
    async fn failures_have_a_code_and_our_own_words() {
        let base = server(Arc::default()).await;
        let settings = allow_loopback();
        for (path, code) in [
            ("/redirect", "unexpected_response"),
            ("/locked", "unauthorized"),
            ("/missing", "not_found"),
            ("/huge", "unexpected_response"),
        ] {
            let out = test(&settings, "lmstudio", &format!("{base}{path}")).await;
            assert_eq!(out["ok"], json!(false), "{path}");
            assert_eq!(out["error"]["code"], json!(code), "{path}: {out}");
            assert!(
                !out["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("169.254")
            );
        }
    }

    #[tokio::test]
    async fn egress_rules_stop_the_test_before_any_request() {
        let hits = Arc::new(AtomicUsize::new(0));
        let base = server(hits.clone()).await;
        let out = test(&[], "ollama", &format!("{base}/ollama")).await;
        assert_eq!(out["error"]["code"], json!("egress_denied"), "{out}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    async fn via_bifrost(address: &str) -> Value {
        via_bifrost_with(address, None).await
    }

    async fn via_bifrost_with(address: &str, credential: Option<&str>) -> Value {
        via_bifrost_from(Runner::ControlPlane, address, credential).await
    }

    async fn via_bifrost_from(runner: Runner, address: &str, credential: Option<&str>) -> Value {
        let t = Target {
            runner,
            org_id: "org_1",
            family: "openai",
            via: Via::Bifrost { address },
            connect_ms: 1_000,
            credential,
            extra_headers: &BTreeMap::new(),
        };
        // No egress entry: Bifrost's address is the installation's, not an admin's.
        run(&[], t).await
    }

    #[tokio::test]
    async fn the_test_sends_the_credential_as_the_node_does() {
        let base = server(Arc::default()).await;
        let headers = BTreeMap::from([("x-tenant".to_string(), "acme".to_string())]);
        let url = format!("{base}/keyed");
        let keyed = |credential| Target {
            runner: Runner::Node,
            org_id: "org_1",
            family: "vllm",
            via: Via::Direct { base_url: &url },
            connect_ms: 1_000,
            credential,
            extra_headers: &headers,
        };
        let out = run(&allow_loopback(), keyed(Some("vllm-token"))).await;
        assert_eq!(out["models"], json!(["keyed"]), "{out}");
        let out = run(&allow_loopback(), keyed(Some("wrong"))).await;
        assert_eq!(out["error"]["code"], json!("unauthorized"), "{out}");
        assert_eq!(
            out["error"]["message"],
            json!("The provider refused the credential.")
        );
        let out = run(&allow_loopback(), keyed(None)).await;
        assert!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("save the provider's credential"),
            "{out}"
        );

        let out = via_bifrost_with(&format!("{base}/direct"), Some("sk-direct")).await;
        assert_eq!(out["models"], json!(["gpt-5.4-nano"]), "{out}");
        let out = via_bifrost_with(&format!("{base}/direct"), Some("sk-ignored")).await;
        assert_eq!(out["error"]["code"], json!("direct_keys_disabled"), "{out}");
        assert!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Allow Direct API Keys"),
            "{out}"
        );
        let out = via_bifrost_with(&format!("{base}/direct"), Some("sk-wrong")).await;
        assert_eq!(
            out["error"]["message"],
            json!("The provider refused the credential.")
        );
        let out = via_bifrost(&format!("{base}/direct")).await;
        assert_eq!(out["error"]["code"], json!("unauthorized"), "{out}");
        assert!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Bifrost has no key"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn vendor_models_come_from_bifrost() {
        let base = server(Arc::default()).await;
        let out = via_bifrost(&format!("{base}/bifrost")).await;
        assert_eq!(out["ok"], json!(true), "{out}");
        assert_eq!(out["models"], json!(["gpt-4-0613", "gpt-5.4-nano"]));
        assert_eq!(out["catalog"][0]["deprecated"], json!(true));
        assert_eq!(
            out["catalog"][1]["capabilities"],
            json!({"context_window": 272000, "max_output_tokens": 128000})
        );
        let out = via_bifrost(&format!("{base}/governed")).await;
        assert_eq!(out["error"]["code"], json!("unauthorized"), "{out}");
        let message = out["error"]["message"].as_str().unwrap();
        assert!(message.contains("virtual_key_required"), "{message}");
    }

    #[tokio::test]
    async fn a_closed_port_is_unreachable() {
        // Bound and never listening, for the whole test: connections are refused, and no
        // test running beside it can take the port, as it could once a listener is dropped.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = socket.local_addr().unwrap();
        let out = test(&allow_loopback(), "vllm", &format!("http://{addr}")).await;
        assert_eq!(out["error"]["code"], json!("unreachable"), "{out}");
        // Bifrost's own address is the installation's: the words say whose it is.
        let bifrost = format!("http://{addr}");
        let out = via_bifrost_from(Runner::ControlPlane, &bifrost, None).await;
        assert!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("GATEWAY_BIFROST_URL")
        );
        let out = via_bifrost_from(Runner::Node, &bifrost, None).await;
        assert!(
            out["error"]["message"]
                .as_str()
                .unwrap()
                .contains("its snapshot"),
            "{out}"
        );
    }
}
