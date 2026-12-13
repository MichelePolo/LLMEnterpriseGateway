//! `control-plane`: Admin API, configuration store, snapshot compilation and
//! distribution. Out of the critical path: if it is down, nodes keep serving with the
//! last snapshot (invariant 5).

use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use tower_http::trace::TraceLayer;

pub mod api;
pub mod audit;
pub mod auth;
pub mod compiler;
pub mod crypto;
pub mod distribution;
pub mod egress;
pub mod error;
pub mod http;
pub mod idempotency;
pub mod oidc;
pub mod state;

pub use state::AppState;

/// Embedded migrations, applied at start.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest("/admin/v1", api::router())
        .route("/distribution/v1/snapshot", get(distribution::snapshot))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
