//! Provider test (`POST .../providers/{id}/test`, docs/spec/admin-api.md#operazioni-speciali):
//! the control plane lists the models a provider offers, with what the server declares
//! about them, to prefill deployments. Self-hosted servers are called directly; vendor
//! families are listed by Bifrost, which holds their keys (the knowledge of its API is in
//! `lgw-adapter-bifrost::catalog`, invariant 2).
//!
//! A self-hosted server is chosen by an organization admin, so the call is an SSRF
//! surface: the egress rules are checked again, the checked addresses are pinned (no
//! second DNS resolution), redirects are not followed, bodies are capped, and only parsed
//! fields go back to the caller, never the remote body or its error text. Like the node,
//! the test sends no credential and no extra header: the snapshot does not carry them.
//! Bifrost's address comes from the installation (`GATEWAY_BIFROST_URL`), not from an
//! admin, so it is not an egress destination; the other limits apply to it too.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use lgw_adapter_bifrost::catalog as bifrost;

use crate::egress::{self, InstallationSettings, Refusal};

/// Largest body read from the server.
const MAX_BODY: usize = 4 << 20;
/// Models reported at most (and `/api/show` calls made at most).
const MAX_MODELS: usize = 200;
/// Timeout of one HTTP call, and of the whole test.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// How the control plane reaches the listing.
pub enum Via<'a> {
    /// A self-hosted server at its `base_url`, within the egress rules.
    Direct { base_url: &'a str },
    /// Bifrost at the installation's address, for the vendor families.
    Bifrost { address: &'a str },
}

/// What the test needs to know about the provider.
pub struct Target<'a> {
    pub org_id: &'a str,
    pub family: &'a str,
    pub via: Via<'a>,
    pub connect_ms: u64,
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
    /// Bifrost itself refused, before any provider, with its reason.
    Refused(String),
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
            Self::Unexpected(_) => "unexpected_response",
        }
    }

    /// Fixed messages: our own words, never the server's (Bifrost's refusal reason is a
    /// token of the installation's own sidecar).
    fn message(&self, via_bifrost: bool) -> String {
        match self {
            Self::Unreachable if via_bifrost => {
                "The control plane does not reach Bifrost at GATEWAY_BIFROST_URL.".into()
            }
            Self::Unreachable => "The server does not accept connections.".into(),
            Self::Dns => "The host name does not resolve.".into(),
            Self::Tls => "The TLS handshake failed.".into(),
            Self::Unauthorized if via_bifrost => {
                "The provider refused the key that Bifrost holds for it.".into()
            }
            Self::Unauthorized => {
                "The server asks for credentials; nodes do not send any to self-hosted providers."
                    .into()
            }
            Self::Refused(reason) => format!(
                "Bifrost refused the listing before the provider ({reason}): check its governance settings, for example its virtual keys."
            ),
            Self::NotFound => "The server has no model listing at this address.".into(),
            Self::Timeout => "The server did not answer in time.".into(),
            Self::Egress(why) => why.clone(),
            Self::Unexpected(what) => format!("Unexpected response: {what}."),
        }
    }
}

fn classify(e: &reqwest::Error) -> Failure {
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

/// One HTTP client (pinned to the checked addresses for a direct call), plus the latency
/// of the first call.
struct Probe {
    client: reqwest::Client,
    base: String,
    bifrost: bool,
    started: Instant,
    first_ms: Option<u64>,
}

impl Probe {
    async fn new(settings: &InstallationSettings, t: &Target<'_>) -> Result<Self, Failure> {
        let builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_millis(t.connect_ms))
            .timeout(CALL_TIMEOUT);
        let (builder, base, bifrost) = match t.via {
            Via::Direct { base_url } => {
                let (host, addrs) = egress::resolve(settings, t.org_id, base_url)
                    .await
                    .map_err(|r| match r {
                        Refusal::Unresolved(_) => Failure::Dns,
                        Refusal::Denied(why) => Failure::Egress(why),
                        Refusal::Invalid(_) => Failure::Unexpected("the provider URL is not valid"),
                    })?;
                (builder.resolve_to_addrs(&host, &addrs), base_url, false)
            }
            Via::Bifrost { address } => (builder, address, true),
        };
        let client = builder
            .build()
            .map_err(|_| Failure::Unexpected("the HTTP client could not start"))?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_string(),
            bifrost,
            started: Instant::now(),
            first_ms: None,
        })
    }

    async fn get(&mut self, path: &str) -> Result<Value, Failure> {
        let request = self.client.get(format!("{}{path}", self.base));
        self.send(request).await
    }

    async fn post(&mut self, path: &str, body: &Value) -> Result<Value, Failure> {
        let request = self.client.post(format!("{}{path}", self.base)).json(body);
        self.send(request).await
    }

    async fn send(&mut self, request: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let mut resp = request.send().await.map_err(|e| classify(&e))?;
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
        parsed.map_err(|_| Failure::Unexpected("a body that is not JSON"))
    }
}

/// Runs the test; the result is a `ProviderTestResult` (failures included).
pub async fn run(settings: &InstallationSettings, t: Target<'_>) -> Value {
    let mut latency = None;
    let outcome = match tokio::time::timeout(TOTAL_TIMEOUT, list(settings, &t, &mut latency)).await
    {
        Ok(outcome) => outcome,
        Err(_) => Err(Failure::Timeout),
    };
    let mut out = match outcome {
        Ok(catalog) => json!({
            "ok": true,
            "models": catalog.iter().map(|m| m["id"].clone()).collect::<Vec<_>>(),
            "catalog": catalog,
        }),
        Err(f) => {
            let via_bifrost = matches!(t.via, Via::Bifrost { .. });
            json!({"ok": false, "error": {"code": f.code(), "message": f.message(via_bifrost)}})
        }
    };
    if let Some(ms) = latency {
        out["latency_ms"] = json!(ms);
    }
    out
}

async fn list(
    settings: &InstallationSettings,
    t: &Target<'_>,
    latency: &mut Option<u64>,
) -> Result<Vec<Value>, Failure> {
    let mut probe = Probe::new(settings, t).await?;
    let result = match (&t.via, t.family) {
        (Via::Bifrost { .. }, family) => bifrost_models(&mut probe, family).await,
        (Via::Direct { .. }, "ollama") => ollama(&mut probe).await,
        (Via::Direct { .. }, _) => openai_models(&mut probe).await,
    };
    *latency = probe.first_ms;
    result
}

/// Ollama: `/api/tags` lists the models, `/api/show` adds what the listing lacks
/// (capabilities on older servers, the `num_ctx` of the model file).
async fn ollama(probe: &mut Probe) -> Result<Vec<Value>, Failure> {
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
    Ok(out)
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
    if let Some(n) = ollama_context_window(show) {
        caps.insert("context_window".into(), json!(n));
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
/// default (`OLLAMA_CONTEXT_LENGTH`), which the API does not expose. The trained maximum
/// (`details.context_length` of `/api/tags`, `model_info.<arch>.context_length`) is not
/// proposed: Ollama silently truncates a prompt longer than what it serves.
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

/// Vendor families, listed by Bifrost: names and token limits; the other capabilities
/// keep the values of the family.
async fn bifrost_models(probe: &mut Probe, family: &str) -> Result<Vec<Value>, Failure> {
    let path =
        bifrost::list_path(family).ok_or(Failure::Unexpected("a family Bifrost does not list"))?;
    let body = probe.get(&path).await?;
    let models = bifrost::parse(family, &body).ok_or(Failure::Unexpected("no model list"))?;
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
    use crate::egress::AllowEntry;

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
            .layer(axum::middleware::from_fn(count));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn allow_loopback() -> InstallationSettings {
        InstallationSettings {
            egress_allowlist: vec![AllowEntry {
                cidr_or_host: "127.0.0.1/32".into(),
                ports: vec![],
                organization_ids: vec![],
                note: None,
            }],
        }
    }

    async fn test(settings: &InstallationSettings, family: &str, base_url: &str) -> Value {
        let t = Target {
            org_id: "org_1",
            family,
            via: Via::Direct { base_url },
            connect_ms: 1_000,
        };
        run(settings, t).await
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
                "embeddings": false, "context_window": 65536})
        );
        assert_eq!(catalog[0]["parameter_size"], json!("56.4B"));
        assert_eq!(catalog[0]["quantization"], json!("Q4_K_M"));
        assert_eq!(catalog[1]["capabilities"]["chat"], json!(false));
        assert_eq!(catalog[1]["capabilities"]["embeddings"], json!(true));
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
        let out = test(
            &InstallationSettings::default(),
            "ollama",
            &format!("{base}/ollama"),
        )
        .await;
        assert_eq!(out["error"]["code"], json!("egress_denied"), "{out}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    async fn via_bifrost(address: &str) -> Value {
        let t = Target {
            org_id: "org_1",
            family: "openai",
            via: Via::Bifrost { address },
            connect_ms: 1_000,
        };
        // No egress entry: Bifrost's address is the installation's, not an admin's.
        run(&InstallationSettings::default(), t).await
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
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let out = test(&allow_loopback(), "vllm", &format!("http://{addr}")).await;
        assert_eq!(out["error"]["code"], json!("unreachable"), "{out}");
    }
}
