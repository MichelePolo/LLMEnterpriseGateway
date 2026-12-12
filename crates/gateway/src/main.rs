//! `gateway`: data-plane node (Inference API, policy enforcement, filters, router,
//! adapters, metering). Stateless: it serves from the in-memory snapshot and never
//! queries a database on the hot path.

mod chat;
mod metering;
mod runtime;
mod telemetry;

use std::sync::{Arc, RwLock};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lgw_canonical::{CanonicalError, ErrorCategory};
use lgw_config::{ApiKey, GatewayBootstrap, LogicalModel, ProcessEnv, Snapshot};
use serde_json::{Value, json};
use tower_http::trace::TraceLayer;

use crate::chat::error_response;
use crate::metering::{Metering, StdoutSink};
use crate::runtime::Runtime;

/// Response header with the request id, the same as in traces and usage events.
pub const REQUEST_ID_HEADER: &str = "x-gateway-request-id";

/// Shared state of the node.
pub struct AppState {
    runtime: RwLock<Option<Arc<Runtime>>>,
    metering: Metering,
}

impl AppState {
    fn new(runtime: Option<Runtime>, metering: Metering) -> Self {
        Self {
            runtime: RwLock::new(runtime.map(Arc::new)),
            metering,
        }
    }

    /// The snapshot in use, if any. Cheap: a read lock and an `Arc` clone.
    pub fn runtime(&self) -> Option<Arc<Runtime>> {
        self.runtime.read().expect("runtime lock poisoned").clone()
    }
}

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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

fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .route("/v1/chat/completions", post(chat::chat_completions))
        .route("/v1/models", get(list_models))
        .route("/v1/models/{model}", get(get_model))
        .fallback(not_implemented)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Ready only with a snapshot: the edge must not send traffic to a node that has no
/// configuration (and, later, whose Bifrost sidecar is down).
async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    match state.runtime() {
        Some(_) => (StatusCode::OK, "ready").into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, "no configuration snapshot").into_response(),
    }
}

/// One model in the shape both the OpenAI and the Anthropic SDKs read.
fn model_entry(m: &LogicalModel) -> Value {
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
    v
}

fn no_snapshot() -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::ProviderOverloaded,
        retryable: true,
        retry_after: Some(5),
        message: "the node has no configuration snapshot yet".into(),
        field: None,
        provider: None,
    }
}

async fn list_models(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let Some(rt) = state.runtime() else {
        return error_response("", &no_snapshot());
    };
    let key = match authenticate(&rt, &headers) {
        Ok(k) => k,
        Err(e) => return error_response("", &e),
    };
    let data: Vec<Value> = rt
        .snapshot
        .models_for(key)
        .into_iter()
        .map(model_entry)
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
    let Some(rt) = state.runtime() else {
        return error_response("", &no_snapshot());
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
        Some(m) => Json(model_entry(m)).into_response(),
        None => error_response(
            "",
            &CanonicalError {
                category: ErrorCategory::NotFound,
                retryable: false,
                retry_after: None,
                message: format!("Il modello {model} non esiste"),
                field: Some("model".into()),
                provider: None,
            },
        ),
    }
}

/// Placeholder for the parts of the Inference API not built yet, in the OpenAI error shape.
async fn not_implemented() -> Response {
    let body = json!({"error": {
        "message": "not implemented yet",
        "type": "invalid_request_error",
        "code": "not_implemented"
    }});
    (StatusCode::NOT_IMPLEMENTED, Json(body)).into_response()
}

fn load_snapshot(boot: &GatewayBootstrap) -> Option<Runtime> {
    let Some(path) = &boot.snapshot_path else {
        tracing::warn!("GATEWAY_SNAPSHOT_PATH is not set: the node stays not ready");
        return None;
    };
    let loaded = std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|raw| Snapshot::from_json(&raw).map_err(|e| e.to_string()));
    match loaded {
        Ok(s) => {
            tracing::info!(path = %path.display(), version = s.version(), hash = %s.hash, counts = ?s.summary(), "snapshot loaded");
            Some(Runtime::new(s))
        }
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "snapshot refused: the node stays not ready");
            None
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _telemetry = telemetry::init()?;
    let boot = GatewayBootstrap::from_env(&ProcessEnv)?;
    let source = format!(
        "/gateway/{}",
        std::env::var("HOSTNAME").unwrap_or_else(|_| "local".into())
    );
    let metering = Metering::start(source, vec![Arc::new(StdoutSink)]);
    let state = Arc::new(AppState::new(load_snapshot(&boot), metering));
    let listener = tokio::net::TcpListener::bind(boot.listen).await?;
    tracing::info!(addr = %boot.listen, spi = lgw_spi::SPI_VERSION, "gateway listening");
    axum::serve(listener, app(state))
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
