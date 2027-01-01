//! `control-plane` binary: reads the bootstrap parameters, migrates the database, starts
//! the snapshot compiler and serves the Admin API and the distribution endpoint.

use std::net::SocketAddr;
use std::sync::Arc;

use lgw_config::{ControlPlaneBootstrap, Env, OutboundParameters, ProcessEnv};
use lgw_control_plane::crypto::Vault;
use lgw_control_plane::{AppState, MIGRATOR, app, compiler};
use lgw_provider_probe::egress::outbound::Outbound;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::{Notify, watch};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let outbound = OutboundParameters::from_env(&ProcessEnv);
    if let Some(name) = outbound.ignored(&ProcessEnv) {
        tracing::warn!("{name} is ignored: the outbound proxy is GATEWAY_OUTBOUND_PROXY");
    }
    Outbound::from_parameters(
        outbound.proxy.as_deref(),
        outbound.auth.as_ref().map(|a| a.expose()),
        outbound.ca_file.as_deref(),
    )
    .map_err(anyhow::Error::msg)?
    .install();
    let boot = ControlPlaneBootstrap::from_env(&ProcessEnv)?;
    if boot.master_key.expose().len() < 32 {
        tracing::warn!(
            "GATEWAY_MASTER_KEY is shorter than 32 characters: acceptable only in development"
        );
    }
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(boot.database_url.expose())
        .await?;
    MIGRATOR.run(&pool).await?;
    let vault = Vault::new(&boot.master_key);
    if let Some(token) = compiler::ensure_installation(&pool, &vault).await? {
        match &boot.setup_token_file {
            // Installed by `lgw`: the token goes to a private file, never to the log, which
            // an agent may open for a diagnosis (ADR-0044).
            Some(path) => {
                lgw_config::secret_file::write(path, &token).map_err(|e| {
                    anyhow::anyhow!(
                        "cannot write the setup token to GATEWAY_SETUP_TOKEN_FILE {}: {e}",
                        path.display()
                    )
                })?;
                tracing::warn!(file = %path.display(), "first-run setup pending: POST /admin/v1/setup with the bearer token in this file");
            }
            // Development: the one-time setup token is meant to be read in these logs
            // (ADR-0009).
            None => {
                tracing::warn!(setup_token = %token, "first-run setup pending: POST /admin/v1/setup with this bearer token")
            }
        }
    }
    lgw_control_plane::config_document::ensure_current(&pool)
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "cannot keep the content of the current versions: {}",
                e.detail
            )
        })?;
    let (publish, published) = watch::channel(compiler::latest(&pool).await?.map(Arc::new));
    let (stop, shutdown) = watch::channel(false);
    let state = Arc::new(AppState {
        pool,
        vault,
        compile: Arc::new(Notify::new()),
        published,
        bifrost_url: ProcessEnv
            .get("GATEWAY_BIFROST_URL")
            .unwrap_or_else(|| "http://127.0.0.1:8090".into()),
        public_url: boot.public_url.clone(),
        oidc: Default::default(),
        shutdown,
        tests: Default::default(),
        access: Default::default(),
        console: Default::default(),
        retention: Default::default(),
    });
    let settings = lgw_control_plane::api::installation::load_settings(&state)
        .await
        .map_err(|e| anyhow::anyhow!("cannot read the installation settings: {}", e.detail))?;
    state.access.set_proxies(&settings);
    state.console.set_gateway(&settings);
    state.retention.set(settings.retention_months());
    tokio::spawn(compiler::run(state.clone(), publish));
    tokio::spawn(lgw_control_plane::capability_tests::run(state.clone()));
    tokio::spawn(lgw_control_plane::mcp_reads::run_daily(state.clone()));
    tokio::spawn(lgw_control_plane::ledger::run_retention(state.clone()));
    tokio::spawn(lgw_control_plane::payload_store::run_retention(
        state.pool.clone(),
    ));

    let listener = tokio::net::TcpListener::bind(boot.listen).await?;
    tracing::info!(
        addr = %boot.listen,
        public_url = %boot.public_url,
        console = lgw_control_plane::console::embedded().is_some(),
        "control-plane listening"
    );
    axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        // The long polls of the nodes end now instead of holding the shutdown up to 30 s.
        stop.send_replace(true);
    })
    .await?;
    Ok(())
}

/// SIGINT (the systemd units, Ctrl-C) or SIGTERM (containers): stop accepting connections
/// and finish the requests in progress.
async fn shutdown_signal() {
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminate => {}
    }
    tracing::info!("shutting down: finishing the requests in progress");
}
