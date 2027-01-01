//! Snapshot synchronisation with the control plane (ADR-0014, ADR-0020): long-polling
//! pull, signature check, atomic swap in memory, copy on disk. If the control plane is
//! down or refuses the node, the node keeps serving with what it has (invariant 5).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use lgw_config::secrets::NodeKey;
use lgw_config::signing::{self, APPLIED_VERSION_HEADER, SIGNATURE_HEADER};
use lgw_config::{GatewayBootstrap, Secret, Snapshot};
use lgw_egress::outbound::OwnClient;
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, ETAG, IF_NONE_MATCH};

use crate::AppState;
use crate::receipt_key;
use crate::runtime::Runtime;

/// Where and how the node pulls its snapshots.
pub struct Source {
    pub url: String,
    pub token: Secret,
    pub key: VerifyingKey,
    pub path: Option<PathBuf>,
    /// Opens the provider credentials of the snapshots (ADR-0032), derived from the token.
    pub node_key: NodeKey,
    /// `GATEWAY_BIFROST_URL`: the node's own Bifrost, over the snapshot's.
    pub bifrost_url: Option<String>,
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
        check_control_plane_url(base)?;
        Ok(Some(Self {
            url: format!("{base}/distribution/v1/snapshot?wait=30"),
            node_key: NodeKey::from_token(token.expose()),
            token,
            key: signing::parse_public_key(key)?,
            path: boot.snapshot_path.clone(),
            bifrost_url: boot.bifrost_url.clone(),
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
    match Snapshot::from_disk_copy(&raw) {
        Ok(s) => {
            tracing::info!(path = %path.display(), version = s.version(), hash = %s.hash, counts = ?s.summary(), "snapshot loaded from disk");
            if s.document.schema_version != lgw_config::SNAPSHOT_SCHEMA_VERSION {
                // ADR-0031: the copy written before an upgrade, served until the control
                // plane publishes the schema of this release.
                tracing::warn!(schema_version = %s.document.schema_version, expected = lgw_config::SNAPSHOT_SCHEMA_VERSION, "local snapshot has the previous schema: serving it until the control plane publishes the new one");
            }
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

/// Last successful contact with the control plane, in unix seconds (ADR-0031): a
/// snapshot applied, or confirmed current. Read by the serving check and by the
/// `lgw.config.sync.age` metric; meaningful only once [`start_contact_clock`] ran.
static LAST_CONTACT: AtomicI64 = AtomicI64::new(0);
static SYNCING: AtomicBool = AtomicBool::new(false);
static CONTACT_WRITE_FAILED: AtomicBool = AtomicBool::new(false);

/// The file next to the disk copy where the node remembers its last contact, so that a
/// restart does not reset the count.
fn contact_path(snapshot: &Path) -> PathBuf {
    let mut p = snapshot.as_os_str().to_owned();
    p.push(".contact");
    PathBuf::from(p)
}

/// Where the count starts: the contact remembered on disk, otherwise the time the disk
/// copy was written, otherwise now. Never in the future.
fn initial_contact(snapshot: Option<&Path>, now: i64) -> i64 {
    let remembered = snapshot.and_then(|p| {
        std::fs::read_to_string(contact_path(p))
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .or_else(|| {
                let written = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
                let secs = written
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_secs();
                i64::try_from(secs).ok()
            })
    });
    remembered.map_or(now, |t| t.min(now))
}

/// The node pulls its snapshots from a control plane: from now on the time since the last
/// contact counts. Call it before serving.
pub fn start_contact_clock(snapshot: Option<&Path>) {
    let now = crate::unix_now_i64();
    LAST_CONTACT.store(initial_contact(snapshot, now), Ordering::Relaxed);
    SYNCING.store(true, Ordering::Relaxed);
}

fn contacted(snapshot: Option<&Path>) {
    let now = crate::unix_now_i64();
    LAST_CONTACT.store(now, Ordering::Relaxed);
    let Some(path) = snapshot else { return };
    let file = contact_path(path);
    let tmp = file.with_extension("contact.tmp");
    let written = std::fs::write(&tmp, now.to_string()).and_then(|()| std::fs::rename(&tmp, &file));
    match written {
        Ok(()) => CONTACT_WRITE_FAILED.store(false, Ordering::Relaxed),
        Err(e) => {
            if !CONTACT_WRITE_FAILED.swap(true, Ordering::Relaxed) {
                tracing::warn!(path = %file.display(), error = %e, "cannot remember the last contact on disk: a restart counts from the disk copy");
            }
        }
    }
}

/// Time since the last contact; `None` for a node without a control plane, which reads
/// its snapshot from disk only.
pub fn since_contact() -> Option<Duration> {
    SYNCING.load(Ordering::Relaxed).then(|| {
        let secs = crate::unix_now_i64() - LAST_CONTACT.load(Ordering::Relaxed);
        Duration::from_secs(u64::try_from(secs).unwrap_or(0))
    })
}

/// True when the node must stop serving: it syncs with a control plane and the last
/// contact is older than `limit`.
pub fn past_limit(limit: Duration) -> bool {
    exceeded(since_contact(), limit)
}

fn exceeded(since_contact: Option<Duration>, limit: Duration) -> bool {
    since_contact.is_some_and(|since| since > limit)
}

enum Outcome {
    Applied,
    Unchanged,
}

pub async fn run(state: Arc<AppState>, src: Source) {
    let clients = OwnClient::new(|b| {
        b.connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45))
    })
    .expect("static client configuration");
    let mut backoff = Duration::from_secs(1);
    loop {
        let client = clients.to(&src.url).await;
        // Nothing is lost by dropping a poll: a snapshot is applied after its last await.
        let polled = tokio::select! {
            polled = poll(&state, &src, client) => polled,
            () = state.receipt_keys.renamed() => continue,
        };
        match polled {
            Ok(_) => {
                contacted(src.path.as_deref());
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
    let current = state.current();
    let mut req = client
        .get(&src.url)
        .header(AUTHORIZATION, format!("Bearer {}", src.token.expose()));
    if let Some(rt) = &current {
        req = req
            .header(IF_NONE_MATCH, format!("\"{}\"", rt.snapshot.hash))
            .header(APPLIED_VERSION_HEADER, rt.snapshot.version());
    }
    // The key this node signs receipts with: the answer says how it is (ADR-0061).
    let named = state.receipt_keys.named();
    if let Some(kid) = &named {
        req = req.header(receipt_key::KEY_HEADER, kid);
    }
    let res = req.send().await?;
    match res.status() {
        StatusCode::NOT_MODIFIED | StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => {
            // The key of a revoked node is retired: what it signs from now on is not valid.
            state.receipt_keys.pause("the node token was refused");
            anyhow::bail!("control plane refused the node token (revoked?)")
        }
        s => anyhow::bail!("control plane answered {s}"),
    }
    if let Some(kid) = &named {
        let status = res.headers().get(receipt_key::STATUS_HEADER);
        state
            .receipt_keys
            .heard(kid, status.and_then(|v| v.to_str().ok()));
    }
    if res.status() == StatusCode::NOT_MODIFIED {
        return Ok(Outcome::Unchanged);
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
    // Compile the policies before anything else changes: a snapshot this node cannot
    // enforce is refused whole, and never becomes the copy a restart starts from.
    let runtime =
        Runtime::new(snapshot, Some(&src.node_key))?.with_bifrost_url(src.bifrost_url.as_deref());
    let s = &runtime.snapshot;
    tracing::info!(version = s.version(), hash = %s.hash, counts = ?s.summary(), "snapshot applied");
    if let Some(path) = &src.path
        && let Err(e) = save(path, &body, &signature)
    {
        // Serving the new configuration matters more than the local copy.
        tracing::error!(path = %path.display(), error = %e, "cannot write the local snapshot copy");
    }
    state.replace(runtime);
    Ok(Outcome::Applied)
}

/// The control plane is reached over HTTPS, or over plain HTTP only on loopback
/// (ADR-0038): `localhost`, `127.0.0.0/8` and `::1`. Signatures stop forged snapshots, not
/// a man in the middle that answers `304` to hold back updates, and over HTTP the node
/// token would travel in clear.
fn check_control_plane_url(base: &str) -> anyhow::Result<()> {
    let url = url::Url::parse(base)
        .map_err(|_| anyhow::anyhow!("GATEWAY_CONTROL_PLANE_URL is not a valid URL"))?;
    let loopback = match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        "http" => anyhow::bail!(
            "GATEWAY_CONTROL_PLANE_URL must use https:// (plain http:// only towards localhost, \
             127.0.0.0/8 or ::1): over HTTP the node token travels in clear and anyone in \
             between can hold back the snapshots"
        ),
        _ => anyhow::bail!("GATEWAY_CONTROL_PLANE_URL must be an https:// URL"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::Router;
    use axum::extract::State;
    use axum::http::HeaderMap;
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use ed25519_dalek::SigningKey;

    use super::*;
    use crate::metering::Metering;

    /// The token of the first node of the fixtures, which opens their credentials.
    const NODE_TOKEN: &str = "lgw_node_fixture-not-a-secret-0001";

    /// The example snapshot at a version of choice.
    fn document(version: u64) -> Vec<u8> {
        let mut doc: serde_json::Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/snapshot/0.13/example.json"
        ))
        .unwrap();
        doc["version"] = version.into();
        doc.to_string().into_bytes()
    }

    /// What the fake control plane answers: a body and its signature header, if any.
    type Served = Arc<Mutex<(Vec<u8>, Option<String>)>>;

    async fn serve_snapshot(State(served): State<Served>) -> Response {
        let (body, signature) = served.lock().unwrap().clone();
        let mut headers = HeaderMap::new();
        if let Some(signature) = signature {
            headers.insert(SIGNATURE_HEADER, signature.parse().unwrap());
        }
        (headers, body).into_response()
    }

    #[tokio::test]
    async fn a_node_applies_only_a_signed_snapshot_newer_than_its_own() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let someone_else = SigningKey::from_bytes(&[8; 32]);
        let served = Served::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/distribution/v1/snapshot", get(serve_snapshot))
            .with_state(served.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let path = scratch();
        let src = Source {
            url: format!("http://{addr}/distribution/v1/snapshot?wait=30"),
            token: Secret::new(NODE_TOKEN),
            key: key.verifying_key(),
            path: Some(path.clone()),
            node_key: NodeKey::from_token(NODE_TOKEN),
            bifrost_url: Some("http://127.0.0.1:47191".into()),
        };
        let state = AppState::new(None, Metering::start("/gateway/test".into(), vec![]));
        let client = reqwest::Client::new();
        let serve = |body: &[u8], signature: Option<String>| {
            *served.lock().unwrap() = (body.to_vec(), signature);
        };
        let in_use = || state.current().map(|rt| rt.snapshot.version());

        // Signed by someone else, not signed, changed after the signature: refused, and
        // nothing reaches the memory of the node or its disk.
        let v5 = document(5);
        serve(&v5, Some(signing::sign(&someone_else, &v5)));
        assert!(poll(&state, &src, &client).await.is_err());
        serve(&v5, None);
        assert!(poll(&state, &src, &client).await.is_err());
        serve(&document(6), Some(signing::sign(&key, &v5)));
        assert!(poll(&state, &src, &client).await.is_err());
        assert_eq!(in_use(), None);
        assert!(
            !path.exists(),
            "an unverified snapshot never becomes the disk copy"
        );

        // Signed with the key of the installation: applied, and kept with its signature.
        serve(&v5, Some(signing::sign(&key, &v5)));
        assert!(matches!(
            poll(&state, &src, &client).await,
            Ok(Outcome::Applied)
        ));
        assert_eq!(in_use(), Some(5));
        assert_eq!(std::fs::read(&path).unwrap(), v5);
        assert!(sig_path(&path).exists());
        // The node's own Bifrost: in the runtime, never in the signed copy on disk.
        let bifrost = state
            .current()
            .and_then(|rt| rt.bifrost_url().map(str::to_string));
        assert_eq!(bifrost.as_deref(), Some("http://127.0.0.1:47191"));

        // An older one, or the same again, signed as it should be: the version never
        // goes back, so a snapshot from before a revocation cannot be played again.
        for old in [4, 5] {
            let body = document(old);
            serve(&body, Some(signing::sign(&key, &body)));
            let refusal = poll(&state, &src, &client)
                .await
                .err()
                .expect("refused")
                .to_string();
            assert!(refusal.contains("not newer"), "{refusal}");
        }
        assert_eq!(in_use(), Some(5));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            v5,
            "the disk copy stays the one in use"
        );

        let v6 = document(6);
        serve(&v6, Some(signing::sign(&key, &v6)));
        assert!(matches!(
            poll(&state, &src, &client).await,
            Ok(Outcome::Applied)
        ));
        assert_eq!(in_use(), Some(6));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The node names its receipt key in every request, and follows what a `200` or a `304`
    /// says of it. When the control plane does not answer, it keeps signing.
    #[tokio::test]
    async fn every_answer_tells_how_the_receipt_key_is() {
        type Script = Arc<Mutex<(u16, Option<&'static str>, Vec<Option<String>>)>>;
        async fn answer(State(script): State<Script>, h: HeaderMap) -> Response {
            let mut s = script.lock().unwrap();
            let named = h.get(receipt_key::KEY_HEADER);
            s.2.push(named.map(|v| v.to_str().unwrap().to_string()));
            let mut out = StatusCode::from_u16(s.0).unwrap().into_response();
            if let Some(status) = s.1 {
                out.headers_mut()
                    .insert(receipt_key::STATUS_HEADER, status.parse().unwrap());
            }
            out
        }
        let script = Script::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/distribution/v1/snapshot", get(answer))
            .with_state(script.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let path = scratch();
        let key = lgw_config::signed_receipt::new_key();
        let file = path.with_extension("json.receipt-key");
        let jwk = lgw_config::signed_receipt::private_jwk(&key);
        std::fs::write(&file, jwk.to_string()).unwrap();
        let state = AppState::new(None, Metering::start("/gateway/test".into(), vec![]))
            .with_receipt_keys(receipt_key::ReceiptKeys::open(&path));
        let mut src = Source {
            url: format!("http://{addr}/distribution/v1/snapshot?wait=30"),
            token: Secret::new(NODE_TOKEN),
            key: SigningKey::from_bytes(&[7; 32]).verifying_key(),
            path: Some(path.clone()),
            node_key: NodeKey::from_token(NODE_TOKEN),
            bifrost_url: None,
        };
        let client = reqwest::Client::new();
        let signs = || state.receipt_keys.signing().is_some();
        assert!(signs(), "from the first moment");

        // A 200 whose snapshot is refused still says how the key is.
        for (code, status, expected) in [
            (304, Some("active"), true),
            (304, None, false),
            (200, Some("active"), true),
            (401, None, false),
            (304, Some("active"), true),
            (503, None, true),
        ] {
            script.lock().unwrap().0 = code;
            script.lock().unwrap().1 = status;
            let _ = poll(&state, &src, &client).await;
            assert_eq!(signs(), expected, "{code} {status:?}");
        }
        let url = std::mem::replace(&mut src.url, "http://127.0.0.1:9/".into());
        assert!(poll(&state, &src, &client).await.is_err());
        assert!(signs(), "nobody answers: the last thing known holds");
        src.url = url;

        script.lock().unwrap().0 = 304;
        script.lock().unwrap().1 = Some("retired");
        poll(&state, &src, &client).await.unwrap();
        assert!(!signs());
        assert!(!std::fs::read_to_string(&file).unwrap().contains("\"d\""));
        let kid = lgw_config::signed_receipt::thumbprint(&key.verifying_key());
        let named = script.lock().unwrap().2.clone();
        assert_eq!(named, vec![Some(kid); 7]);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The first key is registered while a request that names none is open: the node asks
    /// again at once, or it would hear of a rotation or a revocation 30 seconds later.
    #[tokio::test]
    async fn a_new_receipt_key_does_not_wait_for_the_open_request() {
        type Named = Arc<Mutex<Vec<Option<String>>>>;
        async fn hold(State(named): State<Named>, h: HeaderMap) -> Response {
            let kid = h.get(receipt_key::KEY_HEADER);
            let kid = kid.map(|v| v.to_str().unwrap().to_string());
            named.lock().unwrap().push(kid);
            std::future::pending().await
        }
        let named = Named::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/distribution/v1", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/distribution/v1/snapshot", get(hold))
            .route(
                "/distribution/v1/receipt-key",
                axum::routing::put(|| async { StatusCode::NO_CONTENT }),
            )
            .with_state(named.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let path = scratch();
        let state = AppState::new(None, Metering::start("/gateway/test".into(), vec![]))
            .with_receipt_keys(receipt_key::ReceiptKeys::open(&path));
        let state = Arc::new(state);
        let src = Source {
            url: format!("{base}/snapshot?wait=30"),
            token: Secret::new(NODE_TOKEN),
            key: SigningKey::from_bytes(&[7; 32]).verifying_key(),
            path: None,
            node_key: NodeKey::from_token(NODE_TOKEN),
            bifrost_url: None,
        };
        let asked = async |n: usize| {
            for _ in 0..500 {
                if named.lock().unwrap().len() >= n {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            named.lock().unwrap().clone()
        };
        let polling = tokio::spawn(run(state.clone(), src));
        assert_eq!(asked(1).await, [None]);
        let registering = tokio::spawn(receipt_key::run(
            state.receipt_keys.clone(),
            receipt_key::Target {
                url: format!("{base}/receipt-key"),
                token: Secret::new(NODE_TOKEN),
            },
        ));
        let seen = asked(2).await;
        let kid = state.receipt_keys.signing().unwrap().kid.clone();
        assert_eq!(seen, [None, Some(kid)]);
        polling.abort();
        registering.abort();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_disk_copy_is_read_only_with_the_signature_of_the_installation() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let someone_else = SigningKey::from_bytes(&[8; 32]);
        let path = scratch();
        let boot = GatewayBootstrap {
            control_plane_url: None,
            node_token: None,
            snapshot_public_key: None,
            listen: "127.0.0.1:0".parse().unwrap(),
            snapshot_path: Some(path.clone()),
            spool_dir: path.parent().unwrap().to_path_buf(),
            counter_store_url: None,
            shutdown_delay: std::time::Duration::ZERO,
            bifrost_url: None,
        };
        let verifying = key.verifying_key();
        let loaded = || load_disk(&boot, Some(&verifying)).map(|s| s.version());

        let body = document(5);
        save(&path, &body, &signing::sign(&key, &body)).unwrap();
        assert_eq!(loaded(), Some(5));

        // Edited on disk, with the signature of before.
        std::fs::write(&path, document(6)).unwrap();
        assert_eq!(loaded(), None);
        // Signed, but not by the installation.
        save(&path, &body, &signing::sign(&someone_else, &body)).unwrap();
        assert_eq!(loaded(), None);
        // Without its signature.
        save(&path, &body, &signing::sign(&key, &body)).unwrap();
        std::fs::remove_file(sig_path(&path)).unwrap();
        assert_eq!(loaded(), None);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_control_plane_is_reached_over_https_or_on_loopback() {
        for ok in [
            "https://cp.example.com",
            "https://10.0.0.5:9081",
            "http://127.0.0.1:9081",
            "http://127.0.0.2:9081",
            "http://localhost:9081",
            "http://LOCALHOST",
            "http://[::1]:9081",
        ] {
            assert!(check_control_plane_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://cp.example.com",
            "http://10.0.0.5:9081",
            "http://127.0.0.1.example.com",
            "http://localhost.example.com",
            "http://[::ffff:127.0.0.1]",
            "ftp://127.0.0.1",
            "not a url",
        ] {
            assert!(check_control_plane_url(bad).is_err(), "{bad}");
        }
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lgw-sync-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("snapshot.json")
    }

    #[test]
    fn only_a_node_with_a_control_plane_expires() {
        let limit = Duration::from_secs(300);
        assert!(!exceeded(None, limit), "no control plane, no limit");
        assert!(!exceeded(Some(Duration::from_secs(300)), limit));
        assert!(exceeded(Some(Duration::from_secs(301)), limit));
    }

    #[test]
    fn a_restart_keeps_counting_from_the_last_contact() {
        let snapshot = scratch();
        let now = 1_800_000_000;
        assert_eq!(
            initial_contact(Some(&snapshot), now),
            now,
            "nothing on disk"
        );
        assert_eq!(initial_contact(None, now), now, "no disk copy configured");

        std::fs::write(&snapshot, "{}").unwrap();
        let written = initial_contact(Some(&snapshot), i64::MAX);
        assert!(
            written > 1_700_000_000,
            "without a contact file, the copy's write time"
        );

        contacted(Some(&snapshot));
        let remembered: i64 = std::fs::read_to_string(contact_path(&snapshot))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(initial_contact(Some(&snapshot), i64::MAX), remembered);
        assert_eq!(
            initial_contact(Some(&snapshot), remembered - 10),
            remembered - 10,
            "never in the future"
        );
        std::fs::remove_dir_all(snapshot.parent().unwrap()).unwrap();
    }
}
