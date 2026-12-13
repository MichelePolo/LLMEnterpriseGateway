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
}

impl AppState {
    /// Asks the compiler for a new snapshot. Cheap; repeated calls coalesce.
    pub fn config_changed(&self) {
        self.compile.notify_one();
    }
}
