//! `control-plane`: Admin API, configuration store, snapshot compilation and
//! distribution. Out of the critical path: if it is down, nodes keep serving with the
//! last snapshot (invariant 5).

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{Method, Uri};
use axum::routing::{get, post, put};
use tower_http::trace::TraceLayer;

pub mod access;
pub mod api;
pub mod audit;
pub mod auth;
pub mod capability_tests;
pub mod compiler;
pub mod config_document;
pub mod console;
pub mod crypto;
pub mod directory;
pub mod distribution;
pub mod egress;
pub mod error;
pub mod health;
pub mod http;
pub mod idempotency;
pub mod ledger;
pub mod mcp_reads;
pub mod oidc;
pub mod payload_store;
pub mod provider_tests;
pub mod receipt_keys;
pub mod scim;
pub mod spend;
pub mod state;

pub use state::AppState;

/// Embedded migrations, applied at start.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The router of the binary: the APIs and, with the `console` feature, the console.
pub fn app(state: Arc<AppState>) -> Router {
    app_with_console(state, console::embedded())
}

/// The APIs, and the console made of `files` on every other path (ADR-0037).
pub fn app_with_console(state: Arc<AppState>, files: Option<console::Assets>) -> Router {
    let mut router = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest("/admin/v1", api::router())
        .nest("/scim/v2", scim::router())
        .route("/distribution/v1/snapshot", get(distribution::snapshot))
        .route("/distribution/v1/spend", get(spend::baseline))
        .route(
            "/distribution/v1/receipt-key",
            put(receipt_keys::register).layer(DefaultBodyLimit::max(receipt_keys::MAX_BODY)),
        )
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
        .route(
            "/distribution/v1/capability-tests/{test_id}/result",
            post(capability_tests::post_result)
                .layer(DefaultBodyLimit::max(capability_tests::MAX_RESULT)),
        )
        .route(
            "/distribution/v1/mcp-reads/{read_id}/result",
            post(mcp_reads::post_result).layer(DefaultBodyLimit::max(mcp_reads::MAX_RESULT)),
        );
    if let Some(files) = files {
        router = router.fallback(
            move |State(state): State<Arc<AppState>>, method: Method, uri: Uri| {
                console::serve(files, state, method, uri)
            },
        );
    }
    router
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            console::security_headers,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            access::client_address,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
