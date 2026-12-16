//! Snapshot synchronisation with the control plane (ADR-0014, ADR-0020): long-polling
//! pull, signature check, atomic swap in memory, copy on disk. If the control plane is
//! down or refuses the node, the node keeps serving with what it has (invariant 5).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use lgw_config::signing::{self, APPLIED_VERSION_HEADER, SIGNATURE_HEADER};
use lgw_config::{GatewayBootstrap, Secret, Snapshot};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, ETAG, IF_NONE_MATCH};

use crate::AppState;
use crate::runtime::Runtime;

/// Where and how the node pulls its snapshots.
pub struct Source {
    pub url: String,
    pub token: Secret,
    pub key: VerifyingKey,
    pub path: Option<PathBuf>,
}

impl Source {
    /// `None` without a control plane URL (development: local file only). With a URL,
    /// token and public key are mandatory: a node never applies an unverified snapshot.
    pub fn from_bootstrap(boot: &GatewayBootstrap) -> anyhow::Result<Option<Self>> {
        let Some(base) = &boot.control_plane_url else {
            return Ok(None);
        };
        let token = boot
            .node_token
            .clone()
            .ok_or_else(|| anyhow::anyhow!("GATEWAY_CONTROL_PLANE_URL needs GATEWAY_NODE_TOKEN"))?;
        let key = boot.snapshot_public_key.as_deref().ok_or_else(|| {
            anyhow::anyhow!("GATEWAY_CONTROL_PLANE_URL needs GATEWAY_SNAPSHOT_PUBLIC_KEY")
        })?;
        let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
            .iter()
            .any(|p| base.starts_with(p));
        if base.starts_with("http://") && !loopback {
            // Signatures stop forged snapshots, not a man in the middle that withholds
            // updates or replays an old snapshot to a node that has none.
            tracing::warn!(url = %base, "control plane reached over plain HTTP: use HTTPS outside development");
        }
        Ok(Some(Self {
            url: format!("{base}/distribution/v1/snapshot?wait=30"),
            token,
            key: signing::parse_public_key(key)?,
            path: boot.snapshot_path.clone(),
        }))
    }
}

fn sig_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".sig");
    PathBuf::from(p)
}

/// The on-disk copy, verified again at every start when a public key is configured.
pub fn load_disk(boot: &GatewayBootstrap, key: Option<&VerifyingKey>) -> Option<Snapshot> {
    let Some(path) = &boot.snapshot_path else {
        tracing::warn!("GATEWAY_SNAPSHOT_PATH is not set: no local copy of the snapshot");
        return None;
    };
    let raw = match std::fs::read(path) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "no local snapshot: waiting for the control plane");
            return None;
        }
    };
    if let Some(key) = key {
        let verified = std::fs::read_to_string(sig_path(path))
            .map_err(|e| e.to_string())
            .and_then(|sig| signing::verify(key, &raw, &sig).map_err(|e| e.to_string()));
        if let Err(e) = verified {
            tracing::error!(path = %path.display(), error = %e, "local snapshot not verified: ignored");
            return None;
        }
    }
    match Snapshot::from_json(&raw) {
        Ok(s) => {
            tracing::info!(path = %path.display(), version = s.version(), hash = %s.hash, counts = ?s.summary(), "snapshot loaded from disk");
            Some(s)
        }
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "local snapshot refused");
            None
        }
    }
}

/// Body and signature replaced together: write both aside, then rename.
fn save(path: &Path, body: &[u8], signature: &str) -> std::io::Result<()> {
    let tmp_body = path.with_extension("tmp");
    let sig = sig_path(path);
    let tmp_sig = sig.with_extension("sig.tmp");
    std::fs::write(&tmp_body, body)?;
    std::fs::write(&tmp_sig, signature)?;
    std::fs::rename(&tmp_sig, &sig)?;
    std::fs::rename(&tmp_body, path)
}

enum Outcome {
    Applied,
    Unchanged,
}

pub async fn run(state: Arc<AppState>, src: Source) {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(45))
        .build()
        .expect("static client configuration");
    let mut backoff = Duration::from_secs(1);
    crate::metrics::sync_started();
    loop {
        match poll(&state, &src, &client).await {
            Ok(_) => {
                crate::metrics::config_synced();
                backoff = Duration::from_secs(1);
            }
            Err(e) => {
                tracing::warn!(error = %e, retry_in_s = backoff.as_secs(), "snapshot pull failed: serving with the current snapshot");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn poll(state: &AppState, src: &Source, client: &reqwest::Client) -> anyhow::Result<Outcome> {
    let current = state.runtime();
    let mut req = client
        .get(&src.url)
        .header(AUTHORIZATION, format!("Bearer {}", src.token.expose()));
    if let Some(rt) = &current {
        req = req
            .header(IF_NONE_MATCH, format!("\"{}\"", rt.snapshot.hash))
            .header(APPLIED_VERSION_HEADER, rt.snapshot.version());
    }
    let res = req.send().await?;
    match res.status() {
        StatusCode::NOT_MODIFIED => return Ok(Outcome::Unchanged),
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => {
            anyhow::bail!("control plane refused the node token (revoked?)")
        }
        s => anyhow::bail!("control plane answered {s}"),
    }
    let signature = res
        .headers()
        .get(SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .ok_or_else(|| anyhow::anyhow!("snapshot without signature"))?;
    let etag = res
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = res.bytes().await?;
    signing::verify(&src.key, &body, &signature)?;
    if etag.is_some_and(|e| e != signing::etag(&body)) {
        anyhow::bail!("ETag does not match the body");
    }
    let snapshot = Snapshot::from_json(&body)?;
    if let Some(rt) = &current
        && snapshot.version() <= rt.snapshot.version()
    {
        anyhow::bail!(
            "refused snapshot version {} not newer than {} in use",
            snapshot.version(),
            rt.snapshot.version()
        );
    }
    if let Some(path) = &src.path
        && let Err(e) = save(path, &body, &signature)
    {
        // Serving the new configuration matters more than the local copy.
        tracing::error!(path = %path.display(), error = %e, "cannot write the local snapshot copy");
    }
    tracing::info!(version = snapshot.version(), hash = %snapshot.hash, counts = ?snapshot.summary(), "snapshot applied");
    // Compile the policies before anything else changes: a snapshot this node cannot
    // enforce is refused whole.
    let runtime = Runtime::new(snapshot)?;
    state.replace(runtime);
    Ok(Outcome::Applied)
}
