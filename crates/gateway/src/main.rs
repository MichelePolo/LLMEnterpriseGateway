//! `gateway`: data-plane node (Inference API, policy enforcement, filters, router,
//! adapters, metering). Stateless: it serves from the in-memory snapshot and never
//! queries a database on the hot path.

mod browser;
mod capability_tests;
mod capture;
mod chat;
mod constraints;
mod counters;
mod dry_run;
mod embeddings;
mod faithful;
mod guardrails;
mod limits;
mod mcp;
mod mcp_record;
mod messages;
mod metering;
mod metrics;
mod pipeline;
mod provider_tests;
mod reassemble;
mod receipt;
mod receipt_key;
mod redact;
mod responses;
mod retire;
mod runtime;
mod spool;
mod sync;
mod telemetry;
mod translated;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lgw_canonical::{CanonicalError, ErrorCategory};
use lgw_config::{
    ApiKey, Capabilities, GatewayBootstrap, KeyStatus, LogicalModel, OutboundParameters,
    ProcessEnv, Snapshot,
};
use lgw_egress::outbound::Outbound;
use serde_json::{Value, json};
use tower_http::trace::TraceLayer;

use crate::chat::error_response;
use crate::metering::{Metering, StdoutSink};
use crate::pipeline::no_snapshot;
use crate::runtime::Runtime;

/// Response header with the request id, the same as in traces and usage events.
pub const REQUEST_ID_HEADER: &str = "x-gateway-request-id";

/// Response header with the deployment that served the request, when its organization
/// discloses it (`disclose_deployment_header`).
pub const DEPLOYMENT_HEADER: &str = "x-gateway-deployment";
/// Set on Messages and Responses answers produced in translated mode: the answer is an
/// approximation of the client's dialect (docs/spec/inference-api.md#header-di-risposta).
pub const TRANSLATED_HEADER: &str = "x-gateway-translated";

/// Shared state of the node.
pub struct AppState {
    runtime: RwLock<Option<Arc<Runtime>>>,
    metering: Metering,
    limiter: Arc<limits::Limiter>,
    /// The key that signs the receipts (ADR-0061).
    receipt_keys: Arc<receipt_key::ReceiptKeys>,
    /// Sessions and protocols of the MCP servers, which outlive a snapshot.
    mcp: lgw_mcp_client::Caller,
    /// Set at the first shutdown signal: `/readyz` answers 503 from then on.
    retiring: Arc<AtomicBool>,
}

impl AppState {
    fn new(runtime: Option<Runtime>, metering: Metering) -> Self {
        Self {
            runtime: RwLock::new(runtime.map(Arc::new)),
            metering,
            limiter: Arc::new(limits::Limiter::new()),
            receipt_keys: Arc::default(),
            mcp: Default::default(),
            retiring: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Signs the receipts with the key of these, when it is registered.
    fn with_receipt_keys(mut self, keys: receipt_key::ReceiptKeys) -> Self {
        self.receipt_keys = Arc::new(keys);
        self
    }

    /// Swaps the snapshot in use; requests in flight keep the one they started with.
    pub fn replace(&self, runtime: Runtime) {
        let runtime = Arc::new(runtime);
        *self.runtime.write().expect("runtime lock poisoned") = Some(runtime.clone());
        self.mcp.follow(|id| runtime.mcp_upstream_of(id));
    }

    /// The snapshot in use, if any, even past the limit without contact. Cheap: a read
    /// lock and an `Arc` clone.
    pub fn current(&self) -> Option<Arc<Runtime>> {
        self.runtime.read().expect("runtime lock poisoned").clone()
    }

    /// The snapshot to serve requests with, or why there is none: no snapshot yet, or no
    /// contact with the control plane for longer than the installation allows (ADR-0031).
    pub fn serving(&self) -> Result<Arc<Runtime>, CanonicalError> {
        let rt = self.current().ok_or_else(no_snapshot)?;
        match rt.snapshot.max_disconnected() {
            Some(limit) if sync::past_limit(limit) => Err(pipeline::config_expired(limit)),
            _ => Ok(rt),
        }
    }
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Seconds since the Unix epoch, signed, as the limiter counts them.
pub fn unix_now_i64() -> i64 {
    i64::try_from(unix_now()).unwrap_or(i64::MAX)
}

/// Finds the calling key from `Authorization: Bearer` or `x-api-key`.
pub fn authenticate<'a>(
    runtime: &'a Runtime,
    headers: &HeaderMap,
) -> Result<&'a ApiKey, CanonicalError> {
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .map(str::trim);
    let unauthorized = |message: &str| CanonicalError {
        category: ErrorCategory::Authentication,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: None,
        provider: None,
        code: None,
    };
    let Some(presented) = presented.filter(|k| !k.is_empty()) else {
        return Err(unauthorized(
            "Chiave mancante: usa Authorization: Bearer oppure x-api-key",
        ));
    };
    match runtime.snapshot.key(presented) {
        Some(k) if k.is_usable() => Ok(k),
        _ => Err(unauthorized("Chiave non valida")),
    }
}

/// The caller of the two endpoints the console chat uses (`GET /v1/models`, `POST
/// /v1/messages`): a key, or a chat token as `Authorization: Bearer` (ADR-0036). A chat
/// request is a request of the token's project, through a key built for it: the project's
/// budgets, limits, policies and payload logging apply, and the events carry the user.
/// A refused token gets the same error as a wrong key; the reason goes only to the log.
pub fn authenticate_chat(runtime: &Runtime, headers: &HeaderMap) -> Result<ApiKey, CanonicalError> {
    let wrong_key = match authenticate(runtime, headers) {
        Ok(k) => return Ok(k.clone()),
        Err(e) => e,
    };
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| t.matches('.').count() == 2)
    else {
        return Err(wrong_key);
    };
    match lgw_config::chat_token::verify(token, &runtime.snapshot, unix_now_i64()) {
        Ok(c) => {
            let Some(project) = runtime.snapshot.project(&c.prj) else {
                return Err(wrong_key);
            };
            Ok(ApiKey {
                id: lgw_config::chat_token::chat_key_id(&c.sub),
                hash: String::new(),
                organization_id: c.org,
                project_id: c.prj,
                status: KeyStatus::Active,
                expires_at: None,
                allowed_models: None,
                logging: Some(project.logging.clone()),
                user_id: Some(c.sub),
            })
        }
        Err(reason) => {
            tracing::info!(reason = reason.as_str(), "console chat token refused");
            Err(wrong_key)
        }
    }
}

fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/v1/chat/completions", post(chat::chat_completions))
        .route(
            "/v1/messages",
            post(messages::messages).layer(axum::middleware::from_fn_with_state(
                state.clone(),
                browser::cors,
            )),
        )
        .route("/v1/messages/count_tokens", post(messages::count_tokens))
        .route("/v1/responses", post(responses::responses))
        .route("/v1/embeddings", post(embeddings::embeddings))
        .route(
            "/v1/models",
            get(list_models).layer(axum::middleware::from_fn_with_state(
                state.clone(),
                browser::cors,
            )),
        )
        .route("/v1/models/{model}", get(get_model))
        .route("/mcp/{server}", post(mcp::mcp))
        .layer(DefaultBodyLimit::max(browser::MAX_BODY_BYTES))
        .layer(axum::middleware::from_fn(browser::too_large))
        // Outside the 413 rewrite, so its answer gets the header too.
        .layer(axum::middleware::from_fn(browser::anthropic_request_id))
        .layer(TraceLayer::new_for_http())
        // Added after the layers, so the probes stay out of the request trace: the edge
        // asks every second, and a node without a snapshot or retiring answers 503 on
        // purpose, which the trace would log as a failed request.
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        // Outside the trace too: its line would not say which path, this one does.
        .fallback(no_such_path)
        .with_state(state)
}

/// Ready only with a snapshot and before the retirement: the edge must not send traffic to
/// a node that has no configuration or is about to stop (and, later, whose Bifrost
/// sidecar is down).
async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    if state.retiring.load(Ordering::Relaxed) {
        return (StatusCode::SERVICE_UNAVAILABLE, "retiring").into_response();
    }
    match state.serving() {
        Ok(_) => (StatusCode::OK, "ready").into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.message).into_response(),
    }
}

/// Capabilities and limits of a logical model, from the deployments of its route
/// (`ModelGatewayInfo` in the contract): a capability holds only when every chat target
/// has it, so it holds whichever target answers, fallback included.
fn gateway_info(snapshot: &Snapshot, m: &LogicalModel) -> Value {
    let caps: Vec<&Capabilities> = m
        .route
        .targets
        .iter()
        .filter_map(|t| snapshot.deployment(&t.deployment_id))
        .map(|d| &d.capabilities)
        .collect();
    let chat: Vec<&Capabilities> = caps.iter().copied().filter(|c| c.chat).collect();
    let every = |f: fn(&Capabilities) -> bool| !chat.is_empty() && chat.iter().all(|c| f(c));
    let smallest = |f: fn(&Capabilities) -> Option<u32>| {
        chat.iter()
            .map(|c| f(c))
            .collect::<Option<Vec<u32>>>()
            .and_then(|v| v.into_iter().min())
    };
    let mut v = json!({
        "chat": !chat.is_empty(),
        "embeddings": caps.iter().any(|c| c.embeddings),
        "vision": every(|c| c.vision),
        "documents": every(|c| c.documents),
        "reasoning": every(|c| c.reasoning),
        "tools": every(|c| c.tools),
    });
    if let Some(n) = smallest(|c| c.context_window) {
        v["context_window"] = json!(n);
    }
    if let Some(n) = smallest(|c| c.max_output_tokens) {
        v["max_output_tokens"] = json!(n);
    }
    v
}

/// One model in the shape both the OpenAI and the Anthropic SDKs read, with the gateway's
/// own `gateway` field.
fn model_entry(snapshot: &Snapshot, m: &LogicalModel) -> Value {
    let mut v = json!({
        "id": m.name,
        "object": "model",
        "created": 0,
        "owned_by": "lgw",
        "type": "model",
        "display_name": m.display_name.as_deref().unwrap_or(&m.name),
        "created_at": "1970-01-01T00:00:00Z",
    });
    if let Some(d) = &m.description {
        v["description"] = json!(d);
    }
    v["gateway"] = gateway_info(snapshot, m);
    v
}

async fn list_models(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let rt = match state.serving() {
        Ok(rt) => rt,
        Err(e) => return error_response("", &e),
    };
    let key = match authenticate_chat(&rt, &headers) {
        Ok(k) => k,
        Err(e) => return error_response("", &e),
    };
    let data: Vec<Value> = rt
        .snapshot
        .models_for(&key)
        .into_iter()
        .map(|m| model_entry(&rt.snapshot, m))
        .collect();
    let first = data.first().map(|m| m["id"].clone()).unwrap_or(Value::Null);
    let last = data.last().map(|m| m["id"].clone()).unwrap_or(Value::Null);
    Json(json!({"object": "list", "data": data, "has_more": false, "first_id": first, "last_id": last})).into_response()
}

async fn get_model(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(model): Path<String>,
) -> Response {
    let rt = match state.serving() {
        Ok(rt) => rt,
        Err(e) => return error_response("", &e),
    };
    let key = match authenticate(&rt, &headers) {
        Ok(k) => k,
        Err(e) => return error_response("", &e),
    };
    match rt
        .snapshot
        .models_for(key)
        .into_iter()
        .find(|m| m.name == model)
    {
        Some(m) => Json(model_entry(&rt.snapshot, m)).into_response(),
        None => error_response(
            "",
            &CanonicalError {
                category: ErrorCategory::NotFound,
                retryable: false,
                retry_after: None,
                message: format!("Il modello {model} non esiste"),
                field: Some("model".into()),
                provider: None,
                code: None,
            },
        ),
    }
}

/// Any path this node does not have, in the OpenAI error shape. The log line names it, so
/// that whoever runs the node finds the client to fix; without the query, where some clients
/// put a key, and cut short, because the path is written by whoever calls.
async fn no_such_path(method: Method, uri: Uri) -> Response {
    let path: String = uri.path().chars().take(200).collect();
    tracing::warn!(%method, ?path, "no such path: a client called an address this gateway does not have");
    let body = json!({"error": {
        "message": "not implemented yet",
        "type": "invalid_request_error",
        "code": "not_implemented"
    }});
    (StatusCode::NOT_IMPLEMENTED, Json(body)).into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Before the telemetry, whose exporter may need the proxy.
    let outbound = OutboundParameters::from_env(&ProcessEnv);
    Outbound::from_parameters(
        outbound.proxy.as_deref(),
        outbound.auth.as_ref().map(|a| a.expose()),
        outbound.ca_file.as_deref(),
    )
    .map_err(anyhow::Error::msg)?
    .install();
    let _telemetry = telemetry::init()?;
    if let Some(name) = outbound.ignored(&ProcessEnv) {
        tracing::warn!("{name} is ignored: the outbound proxy is GATEWAY_OUTBOUND_PROXY");
    }
    let boot = GatewayBootstrap::from_env(&ProcessEnv)?;
    // From now on SIGTERM and SIGINT retire the node in order, even during the start.
    let signals = retire::listen()?;
    // The disk buffers, for the last delivery when the node stops.
    let mut buffers = Vec::new();
    let source = format!(
        "/gateway/{}",
        std::env::var("HOSTNAME").unwrap_or_else(|_| "local".into())
    );
    let pull = sync::Source::from_bootstrap(&boot)?;
    // With a control plane the events go to its ledger through the disk buffer; without
    // one (development) they are printed on stdout.
    let metering = match (&pull, &boot.control_plane_url) {
        (Some(src), Some(base)) => {
            let buffer = spool::Spool::open(&boot.spool_dir, spool::MAX_BYTES).map_err(|e| {
                anyhow::anyhow!(
                    "cannot open the event buffer {}: {e}",
                    boot.spool_dir.display()
                )
            })?;
            tracing::info!(dir = %buffer.dir().display(), pending_bytes = buffer.pending_bytes(), "usage events buffered on disk for the control plane");
            buffers.push(buffer.clone());
            tokio::spawn(spool::ship(
                buffer.clone(),
                spool::Target {
                    url: format!("{}/distribution/v1/events", base.trim_end_matches('/')),
                    token: src.token.clone(),
                },
            ));
            // Recorded payloads: a second buffer, private to the node's user (ADR-0025).
            let payload_dir = boot.spool_dir.join("payloads");
            let payload_buffer = spool::Spool::open_private(
                &payload_dir,
                spool::MAX_BYTES,
                capture::BATCH,
                "payloads",
            )
            .map_err(|e| {
                anyhow::anyhow!(
                    "cannot open the payload buffer {}: {e}",
                    payload_dir.display()
                )
            })?;
            buffers.push(payload_buffer.clone());
            tokio::spawn(spool::ship(
                payload_buffer.clone(),
                spool::Target {
                    url: format!("{}/distribution/v1/payloads", base.trim_end_matches('/')),
                    token: src.token.clone(),
                },
            ));
            let payloads = capture::Payloads::start(
                source.clone(),
                Arc::new(spool::SpoolSink(payload_buffer)),
            );
            Metering::start(source, vec![Arc::new(spool::SpoolSink(buffer))])
                .with_payloads(payloads)
        }
        // Without a control plane there is no payload store: captures are discarded.
        _ => Metering::start(source, vec![Arc::new(StdoutSink)]),
    };
    let initial = sync::load_disk(&boot, pull.as_ref().map(|s| &s.key));
    let node_key = boot
        .node_token
        .as_ref()
        .map(|t| lgw_config::secrets::NodeKey::from_token(t.expose()));
    let mut state = AppState::new(initial.and_then(|s| {
        Runtime::new(s, node_key.as_ref())
            .map(|rt| rt.with_bifrost_url(boot.bifrost_url.as_deref()))
            .inspect_err(|e| tracing::error!(error = %e, "local snapshot refused: its access policies do not compile"))
            .ok()
    }), metering);
    // Without a control plane nobody could verify the receipts, and without a data directory
    // every start would register a new key.
    if let Some(path) = pull.as_ref().and_then(|src| src.path.as_deref()) {
        state = state.with_receipt_keys(receipt_key::ReceiptKeys::open(path));
    }
    let state = Arc::new(state);
    if let Some(url) = &boot.counter_store_url {
        // One try before serving, so that the first requests are already counted on the
        // sum of the nodes (ADR-0042). A node never waits longer for the store: it counts
        // on its own until it connects (ADR-0011), then shares its counts.
        let connect =
            |url: lgw_config::Secret| async move { counters::Valkey::connect(url.expose()).await };
        let first = tokio::time::timeout(std::time::Duration::from_secs(3), connect(url.clone()))
            .await
            .unwrap_or_else(|_| Err("no answer in time".to_string()));
        let serve = |state: Arc<AppState>, store: counters::Valkey| {
            tracing::info!("rate limits and budgets shared through the counter store");
            state.limiter.use_store(Arc::new(store));
            tokio::spawn(limits::run_store(state));
        };
        match first {
            Ok(store) => serve(state.clone(), store),
            Err(e) => {
                tracing::warn!(error = %e, "counter store unreachable: limits counted on this node only");
                let (url, st) = (url.clone(), state.clone());
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        if let Ok(store) = connect(url.clone()).await {
                            serve(st, store);
                            return;
                        }
                    }
                });
            }
        }
    }
    match pull {
        Some(src) => {
            if let Some(base) = &boot.control_plane_url {
                tokio::spawn(limits::run_baseline(
                    state.clone(),
                    format!("{}/distribution/v1/spend", base.trim_end_matches('/')),
                    src.token.expose().to_string(),
                ));
                // Connection tests for the control plane, with this node's network (ADR-0035).
                tokio::spawn(provider_tests::run(
                    state.clone(),
                    provider_tests::Channel {
                        base: base.clone(),
                        token: src.token.clone(),
                        key: src.node_key.clone(),
                    },
                ));
            }
            if let (Some(base), Some(_)) = (&boot.control_plane_url, &src.path) {
                tokio::spawn(receipt_key::run(
                    state.receipt_keys.clone(),
                    receipt_key::Target {
                        url: format!("{}/distribution/v1/receipt-key", base.trim_end_matches('/')),
                        token: src.token.clone(),
                    },
                ));
            }
            sync::start_contact_clock(src.path.as_deref());
            tokio::spawn(sync::run(state.clone(), src));
        }
        None => tracing::warn!("no control plane configured: serving the local snapshot file only"),
    }
    tokio::spawn(mcp::run_sessions(state.clone()));
    let listener = tokio::net::TcpListener::bind(boot.listen).await?;
    tracing::info!(addr = %boot.listen, spi = lgw_spi::SPI_VERSION, "gateway listening");
    let ended = retire::serve(
        listener,
        app(state.clone()),
        state.retiring.clone(),
        boot.shutdown_delay,
        signals,
    )
    .await?;
    if ended == retire::Ended::Drained {
        state.mcp.close().await;
    }
    // The events of the last requests go to disk; then, unless a second signal asked to
    // stop at once, one last delivery to the control plane.
    state.metering.flush(Duration::from_secs(5)).await;
    if ended == retire::Ended::Drained && !buffers.is_empty() {
        let left = spool::last_delivery(&buffers, Duration::from_secs(10)).await;
        if left > 0 {
            tracing::warn!(
                pending_bytes = left,
                "events not delivered before stopping: kept on disk for the next start"
            );
        } else {
            tracing::info!("every event delivered to the control plane before stopping");
        }
    }
    tracing::info!("stopped");
    Ok(())
}

#[cfg(test)]
mod tests;
