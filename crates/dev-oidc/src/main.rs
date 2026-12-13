//! `dev-oidc`: development OpenID provider on the loopback interface.
//!
//! - `DEV_OIDC_LISTEN` (default `127.0.0.1:9000`): loopback only.
//! - `DEV_OIDC_CLIENT_ID`, `DEV_OIDC_CLIENT_SECRET` (default `lgw-dev`, `lgw-dev-secret`).
//! - `DEV_OIDC_USERS`: comma-separated emails (default `admin@example.com`); the `sub`
//!   of each person is derived from the email, so it stays the same across restarts.

use std::net::SocketAddr;

use lgw_dev_oidc::{Config, DevOidc, User};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_string());
    let addr: SocketAddr = env("DEV_OIDC_LISTEN", "127.0.0.1:9000").parse()?;
    anyhow::ensure!(
        addr.ip().is_loopback(),
        "dev-oidc logs anyone in without a password: loopback addresses only"
    );
    let users = env("DEV_OIDC_USERS", "admin@example.com")
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|email| User {
            sub: format!("dev-{}", email.replace(['@', '.'], "-")),
            email: email.to_string(),
            email_verified: true,
            name: Some(email.split('@').next().unwrap_or(email).to_string()),
            groups: Vec::new(),
        })
        .collect();
    let config = Config {
        client_id: env("DEV_OIDC_CLIENT_ID", "lgw-dev"),
        client_secret: env("DEV_OIDC_CLIENT_SECRET", "lgw-dev-secret"),
        users,
    };
    let idp = DevOidc::start(addr, config).await?;
    tracing::info!(issuer = %idp.issuer, "dev-oidc ready");
    tokio::signal::ctrl_c().await?;
    Ok(())
}
