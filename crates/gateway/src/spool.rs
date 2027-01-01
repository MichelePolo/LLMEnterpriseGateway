//! Disk buffer of the usage events and their delivery to the control plane (ADR-0013).
//!
//! The metering task hands each batch to [`SpoolSink`], which writes it as one segment
//! file (written aside, then renamed, so a crash never leaves half a segment). The
//! shipper sends the oldest segments to `POST /distribution/v1/events`, at most
//! [`MAX_EVENTS`] per call, and deletes them once the control plane confirms. If the
//! control plane is down the segments wait on disk, up to [`MAX_BYTES`]; past that, new
//! events are dropped and logged. A batch the control plane refuses as invalid is moved
//! to `rejected/` for inspection instead of being retried forever.
//!
//! Recorded payloads (ADR-0025) use a second buffer of the same kind, in the `payloads/`
//! directory below, readable only by the node's user, delivered to
//! `POST /distribution/v1/payloads` in smaller batches.
//!
//! When the node retires, [`last_delivery`] cuts the shipper's wait between attempts and
//! gives it a few seconds to empty the buffers; what is left waits for the next start.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use lgw_config::Secret;
use lgw_egress::outbound::OwnClient;
use lgw_spi::{CloudEvent, EventSink, SinkError};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use tokio::sync::Notify;

/// Events per delivery, the limit of the distribution API.
pub const MAX_EVENTS: usize = 1000;
/// Space the buffer may take before new events are dropped.
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const SEGMENT_PREFIX: &str = "seg-";
const SEGMENT_SUFFIX: &str = ".jsonl";

/// The buffer directory, shared by the sink and the shipper.
pub struct Spool {
    dir: PathBuf,
    bytes: AtomicU64,
    seq: AtomicU64,
    wake: Notify,
    /// Set when the node retires: the shipper stops waiting long between attempts.
    closing: AtomicBool,
    closed: Notify,
    max_bytes: u64,
    /// Events per delivery.
    max_events: usize,
    /// What the buffer holds, for the logs.
    what: &'static str,
}

impl Spool {
    /// Opens (and creates) the usage event buffer and counts what is already waiting there.
    pub fn open(dir: impl Into<PathBuf>, max_bytes: u64) -> std::io::Result<Arc<Self>> {
        Self::open_for(dir, max_bytes, MAX_EVENTS, "usage events")
    }

    /// Opens (and creates) a buffer whose directory only the node's user can read, for
    /// recorded payloads.
    pub fn open_private(
        dir: impl Into<PathBuf>,
        max_bytes: u64,
        max_events: usize,
        what: &'static str,
    ) -> std::io::Result<Arc<Self>> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Self::open_for(dir, max_bytes, max_events, what)
    }

    fn open_for(
        dir: impl Into<PathBuf>,
        max_bytes: u64,
        max_events: usize,
        what: &'static str,
    ) -> std::io::Result<Arc<Self>> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        let mut bytes = 0;
        for (path, _) in segments(&dir)? {
            bytes += std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        }
        Ok(Arc::new(Self {
            dir,
            bytes: AtomicU64::new(bytes),
            seq: AtomicU64::new(0),
            wake: Notify::new(),
            closing: AtomicBool::new(false),
            closed: Notify::new(),
            max_bytes,
            max_events,
            what,
        }))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Bytes waiting to be delivered.
    pub fn pending_bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    fn release(&self, len: u64) {
        // A compare-exchange loop instead of `fetch_update`, which newer toolchains
        // deprecate in favour of `try_update`, so both old and new compilers accept it.
        let mut current = self.bytes.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_sub(len);
            match self.bytes.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }

    fn write(&self, batch: &[CloudEvent]) -> Result<(), SinkError> {
        let mut body = Vec::with_capacity(batch.len() * 1024);
        for e in batch {
            serde_json::to_writer(&mut body, e).map_err(|err| SinkError {
                retryable: false,
                message: err.to_string(),
            })?;
            body.push(b'\n');
        }
        let len = body.len() as u64;
        if self.pending_bytes() + len > self.max_bytes {
            return Err(SinkError {
                retryable: false,
                message: format!(
                    "{} buffer full ({} bytes in {}): is the control plane reachable?",
                    self.what,
                    self.pending_bytes(),
                    self.dir.display()
                ),
            });
        }
        // Name order is time order: milliseconds, then a counter within the process.
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let name = format!("{SEGMENT_PREFIX}{millis:016}-{seq:08}{SEGMENT_SUFFIX}");
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let io = |err: std::io::Error| SinkError {
            retryable: true,
            message: err.to_string(),
        };
        std::fs::write(&tmp, &body).map_err(io)?;
        std::fs::rename(&tmp, self.dir.join(&name)).map_err(io)?;
        self.bytes.fetch_add(len, Ordering::Relaxed);
        self.wake.notify_one();
        Ok(())
    }
}

/// Segment files, oldest first, with their number of events unknown until read.
fn segments(dir: &Path) -> std::io::Result<Vec<(PathBuf, String)>> {
    let mut out: Vec<(PathBuf, String)> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with(SEGMENT_PREFIX) && name.ends_with(SEGMENT_SUFFIX))
                .then(|| (e.path(), name))
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(out)
}

/// The `EventSink` that writes to the buffer.
pub struct SpoolSink(pub Arc<Spool>);

#[async_trait]
impl EventSink for SpoolSink {
    fn name(&self) -> &str {
        "spool"
    }

    async fn deliver(&self, batch: &[CloudEvent]) -> Result<(), SinkError> {
        let spool = self.0.clone();
        let batch = batch.to_vec();
        tokio::task::spawn_blocking(move || spool.write(&batch))
            .await
            .map_err(|e| SinkError {
                retryable: true,
                message: e.to_string(),
            })?
    }
}

/// Segments read for one delivery.
struct Chunk {
    files: Vec<(PathBuf, u64)>,
    events: Vec<serde_json::Value>,
}

/// Reads the oldest segments, whole, up to the buffer's events per delivery. A file that
/// does not parse is set aside.
fn next_chunk(spool: &Spool) -> std::io::Result<Chunk> {
    let mut chunk = Chunk {
        files: Vec::new(),
        events: Vec::new(),
    };
    for (path, _) in segments(&spool.dir)? {
        let raw = std::fs::read(&path)?;
        let parsed: Result<Vec<serde_json::Value>, _> = raw
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(serde_json::from_slice)
            .collect();
        let events = match parsed {
            Ok(e) => e,
            Err(e) => {
                tracing::error!(file = %path.display(), error = %e, what = spool.what, "unreadable segment set aside");
                set_aside(spool, &[(path, raw.len() as u64)]);
                continue;
            }
        };
        if !chunk.events.is_empty() && chunk.events.len() + events.len() > spool.max_events {
            break;
        }
        chunk.files.push((path, raw.len() as u64));
        chunk.events.extend(events);
        if chunk.events.len() >= spool.max_events {
            break;
        }
    }
    Ok(chunk)
}

fn forget(spool: &Spool, files: &[(PathBuf, u64)]) {
    for (path, len) in files {
        if std::fs::remove_file(path).is_ok() {
            spool.release(*len);
        }
    }
}

fn set_aside(spool: &Spool, files: &[(PathBuf, u64)]) {
    let rejected = spool.dir.join("rejected");
    let _ = std::fs::create_dir_all(&rejected);
    for (path, len) in files {
        if let Some(name) = path.file_name()
            && std::fs::rename(path, rejected.join(name)).is_ok()
        {
            spool.release(*len);
        }
    }
}

/// Where the shipper delivers.
pub struct Target {
    pub url: String,
    pub token: Secret,
}

enum Sent {
    Delivered { accepted: u64, duplicates: u64 },
    Rejected(String),
}

async fn send(
    client: &reqwest::Client,
    to: &Target,
    events: &[serde_json::Value],
) -> anyhow::Result<Sent> {
    let res = client
        .post(&to.url)
        .header(AUTHORIZATION, format!("Bearer {}", to.token.expose()))
        .header(CONTENT_TYPE, "application/cloudevents-batch+json")
        .body(serde_json::to_vec(events)?)
        .send()
        .await?;
    match res.status() {
        StatusCode::OK => {
            let v: serde_json::Value = res.json().await.unwrap_or_default();
            Ok(Sent::Delivered {
                accepted: v["accepted"].as_u64().unwrap_or(0),
                duplicates: v["duplicates"].as_u64().unwrap_or(0),
            })
        }
        StatusCode::UNPROCESSABLE_ENTITY
        | StatusCode::BAD_REQUEST
        | StatusCode::PAYLOAD_TOO_LARGE => Ok(Sent::Rejected(res.text().await.unwrap_or_default())),
        StatusCode::UNAUTHORIZED => {
            anyhow::bail!("control plane refused the node token (revoked?)")
        }
        s => anyhow::bail!("control plane answered {s}"),
    }
}

/// Runs forever: delivers the buffer, oldest first.
pub async fn ship(spool: Arc<Spool>, to: Target) {
    let clients = OwnClient::new(|b| {
        b.connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
    })
    .expect("static client configuration");
    let mut backoff = Duration::from_secs(1);
    loop {
        let reader = spool.clone();
        let chunk = match tokio::task::spawn_blocking(move || next_chunk(&reader)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::error!(dir = %spool.dir.display(), error = %e, what = spool.what, "cannot read the buffer");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            Err(_) => continue,
        };
        if chunk.events.is_empty() {
            // New segments wake us; the timeout also picks up files left by a restart.
            let _ = tokio::time::timeout(Duration::from_secs(1), spool.wake.notified()).await;
            continue;
        }
        match send(clients.to(&to.url).await, &to, &chunk.events).await {
            Ok(Sent::Delivered {
                accepted,
                duplicates,
            }) => {
                tracing::debug!(accepted, duplicates, what = spool.what, "delivered");
                forget(&spool, &chunk.files);
                backoff = Duration::from_secs(1);
            }
            Ok(Sent::Rejected(why)) => {
                tracing::error!(events = chunk.events.len(), reason = %why, what = spool.what, dir = %spool.dir.join("rejected").display(), "control plane refused a batch: set aside");
                set_aside(&spool, &chunk.files);
            }
            Err(e) => {
                tracing::warn!(error = %e, what = spool.what, pending_bytes = spool.pending_bytes(), retry_in_s = backoff.as_secs(), "not delivered: kept on disk");
                // A retiring node has only seconds left: it tries again sooner, and stops
                // waiting as soon as the retirement starts.
                let pause = if spool.closing.load(Ordering::Relaxed) {
                    backoff.min(CLOSING_PAUSE)
                } else {
                    backoff
                };
                tokio::select! {
                    () = tokio::time::sleep(pause) => {}
                    () = spool.closed.notified() => {}
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

/// Pause between attempts of a retiring node.
const CLOSING_PAUSE: Duration = Duration::from_millis(500);

/// Last delivery before the node stops: the shippers try again at once and the node waits
/// up to `max` for the buffers to empty. Returns the bytes still waiting, which the next
/// start with the same directory delivers.
pub async fn last_delivery(buffers: &[Arc<Spool>], max: Duration) -> u64 {
    for b in buffers {
        b.closing.store(true, Ordering::Relaxed);
        b.closed.notify_waiters();
    }
    let left = || buffers.iter().map(|b| b.pending_bytes()).sum::<u64>();
    let deadline = tokio::time::Instant::now() + max;
    while left() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    left()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metering::tests::record;

    fn temp_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("lgw-spool-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn events(n: usize) -> Vec<CloudEvent> {
        (0..n).map(|_| record().to_event("/gateway/test")).collect()
    }

    #[test]
    fn segments_are_read_whole_and_in_order() {
        let dir = temp_dir();
        let spool = Spool::open(&dir, MAX_BYTES).unwrap();
        spool.write(&events(600)).unwrap();
        spool.write(&events(600)).unwrap();
        spool.write(&events(10)).unwrap();
        assert!(spool.pending_bytes() > 0);
        // 600 + 600 would pass the limit: the first delivery takes one segment.
        let first = next_chunk(&spool).unwrap();
        assert_eq!((first.files.len(), first.events.len()), (1, 600));
        forget(&spool, &first.files);
        let second = next_chunk(&spool).unwrap();
        assert_eq!((second.files.len(), second.events.len()), (2, 610));
        forget(&spool, &second.files);
        assert_eq!(spool.pending_bytes(), 0);
        // Reopening counts what is left on disk.
        spool.write(&events(3)).unwrap();
        let again = Spool::open(&dir, MAX_BYTES).unwrap();
        assert_eq!(again.pending_bytes(), spool.pending_bytes());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The control plane refuses the first delivery: the shipper waits a second before the
    /// next one, but the retirement does not wait for it.
    #[tokio::test]
    async fn the_last_delivery_does_not_wait_for_the_backoff() {
        use axum::http::StatusCode as Status;
        let calls = Arc::new(AtomicU64::new(0));
        let seen = calls.clone();
        let app = axum::Router::new().route(
            "/events",
            axum::routing::post(move || {
                let n = seen.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        (Status::SERVICE_UNAVAILABLE, String::new())
                    } else {
                        (Status::OK, r#"{"accepted":3,"duplicates":0}"#.to_string())
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/events", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = temp_dir();
        let spool = Spool::open(&dir, MAX_BYTES).unwrap();
        spool.write(&events(3)).unwrap();
        tokio::spawn(ship(
            spool.clone(),
            Target {
                url,
                token: Secret::new("lgw_node_test"),
            },
        ));
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let started = std::time::Instant::now();
        let left = last_delivery(std::slice::from_ref(&spool), Duration::from_secs(5)).await;
        assert_eq!(left, 0);
        assert!(
            started.elapsed() < Duration::from_millis(800),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_full_buffer_drops_new_events() {
        let dir = temp_dir();
        let spool = Spool::open(&dir, 2000).unwrap();
        spool.write(&events(1)).unwrap();
        let err = spool.write(&events(5)).unwrap_err();
        assert!(!err.retryable);
        std::fs::write(
            dir.join("seg-0000000000000000-00000000.jsonl"),
            b"not json\n",
        )
        .unwrap();
        let chunk = next_chunk(&spool).unwrap();
        assert_eq!(chunk.events.len(), 1);
        assert!(
            dir.join("rejected/seg-0000000000000000-00000000.jsonl")
                .exists()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
