//! `gateway`: data-plane node (Inference API, policy enforcement, filters, router,
//! adapters, metering). Stateless: it serves from the in-memory snapshot and never
//! queries a database on the hot path.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lgw_config::{GatewayBootstrap, ProcessEnv};
use serde_json::json;
use tower_http::trace::TraceLayer;

/// Shared state of the node.
#[derive(Default)]
struct AppState {
    /// True once a valid configuration snapshot is loaded.
    snapshot_loaded: AtomicBool,
}

fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .fallback(not_implemented)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Ready only with a snapshot: the edge must not send traffic to a node that has no
/// configuration (and, later, whose Bifrost sidecar is down).
async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    if state.snapshot_loaded.load(Ordering::Relaxed) {
        (StatusCode::OK, "ready").into_response()
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "no configuration snapshot").into_response()
    }
}

/// Placeholder for the Inference API, in the OpenAI error shape.
async fn not_implemented() -> Response {
    let body = json!({"error": {
        "message": "not implemented yet",
        "type": "invalid_request_error",
        "code": "not_implemented"
    }});
    (StatusCode::NOT_IMPLEMENTED, Json(body)).into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let boot = GatewayBootstrap::from_env(&ProcessEnv)?;
    let listener = tokio::net::TcpListener::bind(boot.listen).await?;
    tracing::info!(addr = %boot.listen, spi = lgw_spi::SPI_VERSION, "gateway listening");
    axum::serve(listener, app(Arc::default()))
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    use super::*;

    async fn status(state: Arc<AppState>, uri: &str) -> StatusCode {
        app(state)
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn liveness_is_always_ok() {
        assert_eq!(status(Arc::default(), "/healthz").await, StatusCode::OK);
    }

    #[tokio::test]
    async fn readiness_needs_a_snapshot() {
        let state = Arc::new(AppState::default());
        assert_eq!(
            status(state.clone(), "/readyz").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        state.snapshot_loaded.store(true, Ordering::Relaxed);
        assert_eq!(status(state, "/readyz").await, StatusCode::OK);
    }

    #[tokio::test]
    async fn inference_routes_are_not_implemented_yet() {
        assert_eq!(
            status(Arc::default(), "/v1/models").await,
            StatusCode::NOT_IMPLEMENTED
        );
    }
}
