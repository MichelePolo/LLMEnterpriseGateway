//! Shared state of the control plane.

use std::sync::Arc;

use bytes::Bytes;
use sqlx::PgPool;
use tokio::sync::{Notify, watch};

use crate::crypto::Vault;

/// A signed snapshot ready to be served to nodes.
#[derive(Debug, Clone)]
pub struct Published {
    pub version: i64,
    pub body: Bytes,
    /// `"sha256:<hex>"`, quotes included.
    pub etag: String,
    /// `ed25519=<base64>`.
    pub signature: String,
}

pub struct AppState {
    pub pool: PgPool,
    pub vault: Vault,
    /// Wakes the snapshot compiler after a committed configuration change.
    pub compile: Arc<Notify>,
    /// Last published snapshot; distribution waits on changes of this channel.
    pub published: watch::Receiver<Option<Arc<Published>>>,
    /// Address of the Bifrost sidecar written into snapshots (same on every node).
    pub bifrost_url: String,
    /// Public URL of the installation (bootstrap parameter): base of the OIDC callback.
    pub public_url: String,
    /// OpenID provider metadata and keys, by issuer.
    pub oidc: crate::oidc::Cache,
    /// Turns true when the process starts shutting down; see [`AppState::stopping`].
    pub shutdown: watch::Receiver<bool>,
    /// Connection tests waiting for a node (ADR-0035), in memory only.
    pub tests: crate::provider_tests::TestHub,
    /// Trusted proxies and access limits of anonymous callers (ADR-0040), in memory only.
    pub access: crate::access::Access,
    /// The Content-Security-Policy of the console (ADR-0037), in memory only.
    pub console: crate::console::Policy,
    /// Months of ledger kept, from the installation settings.
    pub retention: crate::ledger::Retention,
}

impl AppState {
    /// Asks the compiler for a new snapshot. Cheap; repeated calls coalesce.
    pub fn config_changed(&self) {
        self.compile.notify_one();
    }

    /// Resolves once the process starts shutting down, at once if it already has. The
    /// graceful shutdown waits for the requests in progress, so a long poll must end here
    /// rather than at its deadline. Never resolves when nobody can stop the process (the
    /// sender is gone, as in tests that do not keep it).
    pub async fn stopping(&self) {
        let mut rx = self.shutdown.clone();
        if rx.wait_for(|stopping| *stopping).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Callback URL to register at every identity provider.
    pub fn redirect_uri(&self) -> String {
        format!(
            "{}/admin/v1/auth/callback",
            self.public_url.trim_end_matches('/')
        )
    }

    /// The address the company directory calls (docs/spec/scim.md).
    pub fn scim_url(&self) -> String {
        format!("{}/scim/v2", self.public_url.trim_end_matches('/'))
    }

    /// Whether cookies can carry `Secure`: https, or a loopback host, which browsers treat
    /// as a secure context.
    pub fn secure_cookies(&self) -> bool {
        url::Url::parse(&self.public_url).is_ok_and(|u| {
            u.scheme() == "https"
                || matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        })
    }
}
