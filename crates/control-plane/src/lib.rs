//! `control-plane`: Admin API, configuration store, snapshot compilation and
//! distribution. Out of the critical path: if it is down, nodes keep serving with the
//! last snapshot (invariant 5).

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use tower_http::trace::TraceLayer;

pub mod access;
pub mod api;
pub mod audit;
pub mod auth;
pub mod compiler;
pub mod crypto;
pub mod distribution;
pub mod egress;
pub mod error;
pub mod health;
pub mod http;
pub mod idempotency;
pub mod ledger;
pub mod oidc;
pub mod payload_store;
pub mod provider_tests;
pub mod spend;
pub mod state;

pub use state::AppState;

/// Embedded migrations, applied at start.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest("/admin/v1", api::router())
        .route("/distribution/v1/snapshot", get(distribution::snapshot))
        .route("/distribution/v1/spend", get(spend::baseline))
        .route(
            "/distribution/v1/events",
            post(ledger::ingest).layer(DefaultBodyLimit::max(ledger::MAX_BODY)),
        )
        .route(
            "/distribution/v1/payloads",
            post(payload_store::ingest).layer(DefaultBodyLimit::max(payload_store::MAX_BODY)),
        )
        .route(
            "/distribution/v1/provider-tests",
            get(provider_tests::next_test),
        )
        .route(
            "/distribution/v1/provider-tests/{test_id}/result",
            post(provider_tests::post_result)
                .layer(DefaultBodyLimit::max(provider_tests::MAX_RESULT)),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            access::client_address,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
