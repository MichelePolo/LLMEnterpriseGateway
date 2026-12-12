//! `control-plane`: Admin API, config store, identity, credentials and snapshot
//! distribution. Out of the critical path: if it is down, nodes keep serving with the
//! last snapshot.

use axum::Router;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use lgw_config::{ControlPlaneBootstrap, ProcessEnv};
use serde_json::json;
use tower_http::trace::TraceLayer;

fn app() -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest("/admin/v1", Router::new().fallback(not_implemented))
        .layer(TraceLayer::new_for_http())
}

/// Placeholder for the Admin API, as RFC 9457 Problem Details.
async fn not_implemented() -> Response {
    let body = json!({
        "type": "about:blank",
        "title": "Not Implemented",
        "status": 501,
        "detail": "The Admin API is not implemented yet."
    });
    (
        StatusCode::NOT_IMPLEMENTED,
        [(header::CONTENT_TYPE, "application/problem+json")],
        body.to_string(),
    )
        .into_response()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let boot = ControlPlaneBootstrap::from_env(&ProcessEnv)?;
    let listener = tokio::net::TcpListener::bind(boot.listen).await?;
    tracing::info!(addr = %boot.listen, public_url = %boot.public_url, "control-plane listening");
    axum::serve(listener, app())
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

    #[tokio::test]
    async fn admin_api_answers_with_problem_details() {
        let res = app()
            .oneshot(Request::get("/admin/v1/me").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }
}
