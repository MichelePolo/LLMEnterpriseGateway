//! Connection tests run by a node (ADR-0035). The Admin API hands a test to a connected
//! node, which takes it with a long poll like the snapshot, runs it with its own network,
//! DNS and Bifrost, and hands back the result. Tests waiting for a node live in memory
//! only, like the snapshot long poll: they are never stored and create no configuration
//! version. Without a suitable node, or when the node does not take the test within 5
//! seconds, the control plane runs it itself.
//!
//! The same long poll carries the capability tests (ADR-0056, [`crate::capability_tests`])
//! and the readings of MCP catalogs (ADR-0064, [`crate::mcp_reads`]), each only to the polls
//! of a node that says it can do them.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use lgw_config::secrets::{Jwe, NodeKey};
use lgw_provider_probe::{ProviderTestRequest, Runner};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::Row;
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;

use crate::api::installation::node_key_context;
use crate::auth::Principal;
use crate::crypto::new_id;
use crate::distribution::authenticate_node;
use crate::error::{ApiError, ApiResult};
use crate::http::ts;
use crate::state::AppState;

/// Largest result a node may hand back.
pub const MAX_RESULT: usize = 4 << 20;
/// A node qualifies when it asked for tests this recently.
const RECENT: Duration = Duration::from_secs(35);
/// How long a test waits for its node to take it.
const PICKUP: Duration = Duration::from_secs(5);
/// How long the Admin API call waits in all.
const DEADLINE: Duration = Duration::from_secs(45);
/// Longest wait of one long poll, in seconds.
const MAX_WAIT_S: u64 = 30;

/// What a node can be asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Every node that asks can run it.
    Connection,
    Capability,
    McpRead,
}

/// What a long poll says the node can do, besides the connection tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Accepts {
    capability: bool,
    mcp: bool,
}

impl Accepts {
    fn takes(self, kind: Kind) -> bool {
        match kind {
            Kind::Connection => true,
            Kind::Capability => self.capability,
            Kind::McpRead => self.mcp,
        }
    }
}

/// The tests waiting for nodes, and the nodes that ask for them.
#[derive(Default)]
pub struct TestHub {
    inner: Mutex<Inner>,
    /// Wakes the dispatcher of the capability tests: a test launched, a node free.
    pub(crate) work: Notify,
    /// The times of the capability tests.
    pub capability: crate::capability_tests::Timing,
}

impl TestHub {
    /// A hub whose capability tests run on `timing` (the tests of the control plane).
    pub fn with_timing(timing: crate::capability_tests::Timing) -> Self {
        Self {
            capability: timing,
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct Inner {
    nodes: HashMap<String, Slot>,
    /// Tests handed to a node and not answered yet, by test id.
    running: HashMap<String, Running>,
}

/// The long polls of one node that take one kind of test.
#[derive(Clone, Copy, Default)]
struct Asking {
    /// Open now.
    polls: usize,
    /// When one was last opened or closed.
    heard: Option<Instant>,
}

/// What the hub knows about one node.
#[derive(Default)]
struct Slot {
    /// By [`Kind`].
    asking: [Asking; 3],
    /// Number of the newest long poll. A node keeps one open at a time, so an older one
    /// is left behind by a node that restarted: it must not take tests, whose answer
    /// would reach nobody.
    latest: u64,
    queue: VecDeque<Queued>,
    notify: Arc<Notify>,
}

impl Slot {
    /// A long poll that takes `accepts` opens or closes.
    fn heard(&mut self, accepts: Accepts, opens: bool) {
        let now = Instant::now();
        for kind in [Kind::Connection, Kind::Capability, Kind::McpRead] {
            if accepts.takes(kind) {
                let asking = &mut self.asking[kind as usize];
                asking.heard = Some(now);
                asking.polls = if opens {
                    asking.polls + 1
                } else {
                    asking.polls.saturating_sub(1)
                };
            }
        }
    }
}

struct Queued {
    id: String,
    job: Value,
    kind: Kind,
    taken: oneshot::Sender<()>,
}

/// What a long poll finds when it looks at the queue.
enum Found {
    Job(Value),
    Nothing,
    /// A newer long poll of the same node is open.
    Superseded,
}

struct Running {
    node_id: String,
    kind: Kind,
    reply: oneshot::Sender<Value>,
}

/// A test offered to a node. Dropping it takes the test back, whatever happened: the
/// node no longer finds it, and a late result gets `404`.
pub struct Offer<'a> {
    hub: &'a TestHub,
    node_id: String,
    id: String,
    taken: oneshot::Receiver<()>,
    reply: oneshot::Receiver<Value>,
}

impl Offer<'_> {
    /// Takes the test back if the node has not taken it yet; false if it has.
    fn withdraw(&self) -> bool {
        self.hub.withdraw(&self.node_id, &self.id)
    }
}

impl Drop for Offer<'_> {
    fn drop(&mut self) {
        self.hub.withdraw(&self.node_id, &self.id);
        self.hub.lock().running.remove(&self.id);
    }
}

/// Counts a long poll as open while it lasts, even when the node goes away mid-poll.
struct PollGuard<'a> {
    hub: &'a TestHub,
    node_id: &'a str,
    accepts: Accepts,
}

impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        if let Some(slot) = self.hub.lock().nodes.get_mut(self.node_id) {
            slot.heard(self.accepts, false);
        }
    }
}

impl Inner {
    fn queue(&mut self, node_id: &str, id: &str, kind: Kind, job: Value) -> oneshot::Receiver<()> {
        let (taken_tx, taken) = oneshot::channel();
        let slot = self.nodes.entry(node_id.to_string()).or_default();
        slot.queue.push_back(Queued {
            id: id.to_string(),
            job,
            kind,
            taken: taken_tx,
        });
        // Every waiting poll looks; only the newest takes it.
        slot.notify.notify_waiters();
        taken
    }
}

impl TestHub {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("test hub lock poisoned")
    }

    /// The nodes that asked for this kind of test within the last 35 seconds, with when each
    /// was last heard from: now for a node that is waiting.
    pub(crate) fn recent(&self, kind: Kind) -> Vec<(String, Instant)> {
        let now = Instant::now();
        self.lock()
            .nodes
            .iter()
            .filter_map(|(id, slot)| {
                let asking = slot.asking[kind as usize];
                let heard = if asking.polls > 0 { now } else { asking.heard? };
                (now.duration_since(heard) <= RECENT).then(|| (id.clone(), heard))
            })
            .collect()
    }

    /// Queues capability test `id` for `node_id` and wakes its long poll. The receiver
    /// hears when a poll takes it; dropping the receiver leaves the test to no poll.
    pub(crate) fn offer_capability(
        &self,
        node_id: &str,
        id: &str,
        job: Value,
    ) -> oneshot::Receiver<()> {
        self.lock().queue(node_id, id, Kind::Capability, job)
    }

    /// Queues test `id`, whose result comes back here, for `node_id` and wakes its long poll.
    fn offer(&self, node_id: &str, id: &str, kind: Kind, job: Value) -> Offer<'_> {
        let (reply_tx, reply) = oneshot::channel();
        let mut inner = self.lock();
        inner.running.insert(
            id.to_string(),
            Running {
                node_id: node_id.to_string(),
                kind,
                reply: reply_tx,
            },
        );
        let taken = inner.queue(node_id, id, kind, job);
        Offer {
            hub: self,
            node_id: node_id.to_string(),
            id: id.to_string(),
            taken,
            reply,
        }
    }

    /// Removes test `id` from the queue of `node_id`; false when it is not there (taken).
    pub(crate) fn withdraw(&self, node_id: &str, id: &str) -> bool {
        let mut inner = self.lock();
        let withdrawn = inner.nodes.get_mut(node_id).is_some_and(|slot| {
            let before = slot.queue.len();
            slot.queue.retain(|q| q.id != id);
            slot.queue.len() != before
        });
        if withdrawn {
            inner.running.remove(id);
        }
        withdrawn
    }

    /// For long poll number `poll`: the first queued test whose caller still waits,
    /// marked as taken. What the poll does not accept stays where it is.
    fn take(&self, node_id: &str, poll: u64, accepts: Accepts) -> Found {
        let mut inner = self.lock();
        let Some(slot) = inner.nodes.get_mut(node_id) else {
            return Found::Nothing;
        };
        if slot.latest != poll {
            return Found::Superseded;
        }
        let mut i = 0;
        while i < slot.queue.len() {
            if !accepts.takes(slot.queue[i].kind) {
                i += 1;
                continue;
            }
            let q = slot.queue.remove(i).expect("index in range");
            if q.taken.send(()).is_ok() {
                return Found::Job(q.job);
            }
        }
        Found::Nothing
    }

    /// The long poll of `node_id`: its next test, or `None` after `wait` or when the
    /// control plane stops.
    async fn next(
        &self,
        node_id: &str,
        wait: Duration,
        accepts: Accepts,
        stopping: impl Future<Output = ()>,
    ) -> Option<Value> {
        let (poll, notify) = {
            let mut inner = self.lock();
            let slot = inner.nodes.entry(node_id.to_string()).or_default();
            slot.heard(accepts, true);
            slot.latest += 1;
            // A poll left behind ends now instead of at its deadline.
            slot.notify.notify_waiters();
            (slot.latest, slot.notify.clone())
        };
        if accepts.capability {
            // A node free for a capability test: the dispatcher may have one for it.
            self.work.notify_one();
        }
        let _open = PollGuard {
            hub: self,
            node_id,
            accepts,
        };
        let deadline = Instant::now() + wait;
        tokio::pin!(stopping);
        loop {
            // Registered before looking at the queue, so a test queued in between still
            // wakes this poll.
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.take(node_id, poll, accepts) {
                Found::Job(job) => return Some(job),
                Found::Superseded => return None,
                Found::Nothing => {}
            }
            tokio::select! {
                () = &mut notified => {}
                () = tokio::time::sleep_until(deadline) => return None,
                () = &mut stopping => return None,
            }
        }
    }

    /// Hands the result of test `id` to its caller; false when no caller waits for a test
    /// of that kind from that node.
    pub(crate) fn deliver(&self, node_id: &str, id: &str, kind: Kind, outcome: Value) -> bool {
        let mut inner = self.lock();
        let waited = |r: &Running| r.node_id == node_id && r.kind == kind;
        if !inner.running.get(id).is_some_and(waited) {
            return false;
        }
        let running = inner.running.remove(id).expect("checked above");
        running.reply.send(outcome).is_ok()
    }
}

/// Failure codes of `ProviderTestOutcome.error.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ErrorCode {
    Unreachable,
    DnsError,
    TlsError,
    Unauthorized,
    NotFound,
    Timeout,
    EgressDenied,
    ProxyUnreachable,
    ProxyRefused,
    DirectKeysDisabled,
    UnexpectedResponse,
}

#[derive(Debug, Serialize, Deserialize)]
struct OutcomeError {
    code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ObservedDefault {
    value: u32,
    model: String,
}

/// `ProviderTestOutcome` of distribution.yaml, as a node hands it back. Only these fields
/// reach the Admin API: anything else the node sends is dropped.
#[derive(Debug, Serialize, Deserialize)]
pub struct Outcome {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog: Option<Vec<Map<String, Value>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_context_window: Option<ObservedDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<OutcomeError>,
}

impl Outcome {
    fn failed(code: ErrorCode, message: &str) -> Self {
        Self {
            ok: false,
            latency_ms: None,
            models: None,
            catalog: None,
            default_context_window: None,
            error: Some(OutcomeError {
                code,
                message: Some(message.to_string()),
            }),
        }
    }

    /// The limits of the schema that serde does not check: the JSON pointer of the first
    /// field outside them.
    fn check(&self) -> Result<(), &'static str> {
        if self.models.as_ref().is_some_and(|m| m.len() > 200) {
            return Err("/models");
        }
        if self.catalog.as_ref().is_some_and(|c| c.len() > 200) {
            return Err("/catalog");
        }
        if self
            .default_context_window
            .as_ref()
            .is_some_and(|d| d.value == 0)
        {
            return Err("/default_context_window/value");
        }
        let message = self.error.as_ref().and_then(|e| e.message.as_deref());
        if message.is_some_and(|m| m.chars().count() > 500) {
            return Err("/error/message");
        }
        Ok(())
    }
}

/// `ProviderTestResult` with where the test ran.
fn with_origin(mut result: Value, tested_from: Value) -> Value {
    result["tested_from"] = tested_from;
    result
}

/// The node chosen for a test.
pub(crate) struct Chosen {
    pub(crate) id: String,
    pub(crate) name: String,
    key: NodeKey,
}

/// `tested_from` of a test run on `node`: its id and name only for the installation admin,
/// who can list the nodes.
fn on_node(who: &Principal, node: &Chosen) -> Value {
    if who.installation_admin {
        json!({"kind": "node", "node_id": node.id, "node_name": node.name})
    } else {
        json!({"kind": "node"})
    }
}

/// Among `recent`, the nodes that read credentials (not revoked, with a key that opens),
/// heard from most recently first.
pub(crate) async fn readers(
    state: &AppState,
    mut recent: Vec<(String, Instant)>,
) -> ApiResult<Vec<Chosen>> {
    let mut out = Vec::new();
    if recent.is_empty() {
        return Ok(out);
    }
    let ids: Vec<String> = recent.iter().map(|(id, _)| id.clone()).collect();
    let rows = sqlx::query(
        "SELECT id, name, secrets_key_enc FROM nodes
         WHERE revoked_at IS NULL AND secrets_key_enc IS NOT NULL AND id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&state.pool)
    .await?;
    recent.sort_by_key(|(_, heard)| std::cmp::Reverse(*heard));
    for (id, _) in recent {
        let Some(row) = rows.iter().find(|r| r.get::<String, _>("id") == id) else {
            continue;
        };
        let sealed: Vec<u8> = row.try_get("secrets_key_enc")?;
        let Some(raw) = state
            .vault
            .open(&node_key_context(&id), &sealed)
            .ok()
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
        else {
            tracing::error!(node = %id, "node key does not decrypt: the node cannot run tests");
            continue;
        };
        out.push(Chosen {
            name: row.try_get("name")?,
            id,
            key: NodeKey::from_bytes(raw),
        });
    }
    Ok(out)
}

async fn on_control_plane(state: &AppState, request: &ProviderTestRequest) -> Value {
    let result = request
        .run(Runner::ControlPlane, Some(&state.bifrost_url))
        .await;
    with_origin(result, json!({"kind": "control_plane"}))
}

/// What became of a test offered to a node.
pub(crate) enum Handed {
    /// No node can run it.
    NoNode,
    /// The node did not take it within 5 seconds.
    NotTaken(Chosen),
    /// Its result, `None` when it did not come in time.
    Answered(Chosen, Option<Value>),
}

/// Offers a test to the node that ADR-0035 says: among those that asked for this `kind` in the
/// last 35 seconds and read credentials (not revoked, with a key that opens), the one heard
/// from most recently. `only` asks for one node, and is an error when that one cannot.
/// `request` is the test encrypted for the node chosen.
pub(crate) async fn hand_to_a_node(
    state: &AppState,
    kind: Kind,
    only: Option<&str>,
    request: impl FnOnce(&str, &NodeKey) -> Jwe,
) -> ApiResult<Handed> {
    let mut recent = state.tests.recent(kind);
    if let Some(id) = only {
        recent.retain(|(node, _)| node == id);
    }
    let Some(chosen) = readers(state, recent).await?.into_iter().next() else {
        return match only {
            None => Ok(Handed::NoNode),
            // The same answer for an id that is not a node: the parameter does not tell
            // which ids exist.
            Some(_) => Err(ApiError::conflict(
                "node_not_connected",
                "The node does not read credentials, or has not asked for tests in the last 35 seconds.",
            )),
        };
    };
    let started = Instant::now();
    let id = new_id(match kind {
        Kind::McpRead => "mread",
        _ => "ptest",
    });
    let mut job = json!({
        "id": id,
        "expires_at": ts(time::OffsetDateTime::now_utc() + DEADLINE),
        "request": request(&chosen.id, &chosen.key),
    });
    if kind == Kind::McpRead {
        job["kind"] = "mcp_read".into();
    }
    let mut offer = state.tests.offer(&chosen.id, &id, kind, job);
    let taken = tokio::time::timeout(PICKUP, &mut offer.taken)
        .await
        .is_ok_and(|r| r.is_ok());
    if !taken && offer.withdraw() {
        return Ok(Handed::NotTaken(chosen));
    }
    let answer = tokio::select! {
        r = tokio::time::timeout_at(started + DEADLINE, &mut offer.reply) => r.ok().and_then(Result::ok),
        () = state.stopping() => None,
    };
    drop(offer);
    Ok(Handed::Answered(chosen, answer))
}

/// Our words for a node that was asked for by name and did not take the test.
pub(crate) const NOT_TAKEN: &str = "The node did not take the test within 5 seconds.";
/// Our words for a node that took the test and did not answer.
pub(crate) const NO_ANSWER: &str = "The node did not answer in time.";

/// Runs a connection test where ADR-0035 says: on a connected node, or on the control
/// plane when no node can. `node_id` (installation admin only) asks for one node, with no
/// fallback. The result is a `ProviderTestResult` with `tested_from`.
pub async fn run(
    state: &AppState,
    who: &Principal,
    request: ProviderTestRequest,
    node_id: Option<&str>,
) -> ApiResult<Value> {
    if node_id.is_some() {
        who.require_installation_admin()?;
    }
    let seal = |id: &str, key: &NodeKey| request.seal(id, key);
    let late = |message| json!(Outcome::failed(ErrorCode::Timeout, message));
    match hand_to_a_node(state, Kind::Connection, node_id, seal).await? {
        Handed::Answered(node, outcome) => Ok(with_origin(
            outcome.unwrap_or_else(|| late(NO_ANSWER)),
            on_node(who, &node),
        )),
        Handed::NotTaken(node) if node_id.is_some() => {
            Ok(with_origin(late(NOT_TAKEN), on_node(who, &node)))
        }
        Handed::NotTaken(node) => {
            tracing::warn!(node = %node.id, "node did not take a connection test within 5 seconds: the control plane runs it");
            Ok(on_control_plane(state, &request).await)
        }
        Handed::NoNode => Ok(on_control_plane(state, &request).await),
    }
}

#[derive(Deserialize)]
pub struct WaitQuery {
    wait: Option<u64>,
    capability_suite: Option<String>,
    #[serde(default)]
    mcp: bool,
}

/// `GET /distribution/v1/provider-tests`: the next test for this node, or `204` after the
/// wait. A node that declares the capability suite of this control plane also receives
/// capability tests, which become `running` before the node has them; one that says it can
/// read MCP catalogs receives those readings.
pub async fn next_test(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<WaitQuery>,
) -> ApiResult<Response> {
    let node_id = authenticate_node(&state, &headers).await?;
    let wait = q.wait.unwrap_or(MAX_WAIT_S);
    if wait > MAX_WAIT_S {
        return Err(ApiError::validation("/wait", "between 0 and 30 seconds"));
    }
    let capability = match q.capability_suite.as_deref() {
        None => false,
        Some(v) if crate::capability_tests::valid_suite(v) => {
            v == crate::capability_tests::suite_version()
        }
        Some(_) => {
            return Err(ApiError::validation(
                "/capability_suite",
                "a suite version such as 0.1",
            ));
        }
    };
    let job = state
        .tests
        .next(
            &node_id,
            Duration::from_secs(wait),
            Accepts {
                capability,
                mcp: q.mcp,
            },
            state.stopping(),
        )
        .await;
    let job = match job {
        Some(job) if job["kind"] == "capability" => {
            crate::capability_tests::hand_over(&state, &node_id, job).await?
        }
        other => other,
    };
    Ok(match job {
        Some(job) => Json(job).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// `POST /distribution/v1/provider-tests/{test_id}/result`: the result of a test this node
/// took. `404` when nobody waits for it any more, or it was handed to another node.
pub async fn post_result(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(test_id): Path<String>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let node_id = authenticate_node(&state, &headers).await?;
    // `422` as distribution.yaml says; the error never quotes the body, which may carry
    // what the remote server said.
    let invalid = |pointer: &str| {
        ApiError::unprocessable(
            "invalid_result",
            "The result does not follow ProviderTestOutcome.",
        )
        .field(pointer, "outside the schema or its limits")
    };
    let outcome: Outcome = serde_json::from_slice(&body).map_err(|_| invalid(""))?;
    outcome.check().map_err(invalid)?;
    if state
        .tests
        .deliver(&node_id, &test_id, Kind::Connection, json!(outcome))
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a poll accepts when it says nothing.
    const PLAIN: Accepts = Accepts {
        capability: false,
        mcp: false,
    };

    fn outcome() -> Value {
        json!({"ok": true, "models": ["m"]})
    }

    fn connection<'a>(hub: &'a TestHub, id: &str, job: Value) -> Offer<'a> {
        hub.offer("node_a", id, Kind::Connection, job)
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_node_takes_a_test_and_answers_it() {
        let hub = TestHub::default();
        let poll = hub.next(
            "node_a",
            Duration::from_secs(30),
            PLAIN,
            std::future::pending(),
        );
        tokio::pin!(poll);
        // The node is waiting: it is heard from now.
        tokio::select! {
            _ = &mut poll => panic!("no test yet"),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        assert_eq!(hub.recent(Kind::Connection).len(), 1);
        let mut offer = connection(&hub, "ptest_1", json!({"id": "ptest_1"}));
        assert_eq!(poll.await, Some(json!({"id": "ptest_1"})));
        assert!((&mut offer.taken).await.is_ok());
        assert!(!offer.withdraw(), "taken: it cannot be withdrawn");
        // Only the node it was handed to can answer it, once.
        assert!(!hub.deliver("node_b", "ptest_1", Kind::Connection, outcome()));
        assert!(hub.deliver("node_a", "ptest_1", Kind::Connection, outcome()));
        assert!((&mut offer.reply).await.unwrap()["ok"] == true);
        assert!(!hub.deliver("node_a", "ptest_1", Kind::Connection, outcome()));
    }

    #[tokio::test(start_paused = true)]
    async fn capability_tests_go_only_to_polls_that_declare_the_suite() {
        let hub = TestHub::default();
        let pending = std::future::pending::<()>;
        let capable = Accepts {
            capability: true,
            mcp: false,
        };
        let taken = hub.offer_capability("node_a", "ctest_1", json!({"kind": "capability"}));
        let _connection = connection(&hub, "ptest_1", json!({"id": "ptest_1"}));
        // A busy node asks without the suite: it takes the connection test queued behind
        // the capability test, and does not count as asking with the suite.
        let job = hub
            .next("node_a", Duration::from_secs(1), PLAIN, pending())
            .await;
        assert_eq!(job, Some(json!({"id": "ptest_1"})));
        assert!(
            hub.next("node_a", Duration::from_secs(1), PLAIN, pending())
                .await
                .is_none()
        );
        assert!(hub.recent(Kind::Capability).is_empty());
        assert_eq!(hub.recent(Kind::Connection).len(), 1);
        // Free again, it asks with the suite and takes the capability test.
        let job = hub
            .next("node_a", Duration::from_secs(1), capable, pending())
            .await;
        assert_eq!(job, Some(json!({"kind": "capability"})));
        assert!(taken.await.is_ok());
        assert_eq!(hub.recent(Kind::Capability).len(), 1);
        tokio::time::sleep(RECENT + Duration::from_secs(1)).await;
        assert!(hub.recent(Kind::Capability).is_empty());
        // A capability test whose dispatcher gave up reaches no poll.
        drop(hub.offer_capability("node_a", "ctest_2", json!({"kind": "capability"})));
        assert!(
            hub.next("node_a", Duration::from_secs(1), capable, pending())
                .await
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_goes_only_to_a_node_that_can_and_is_answered_as_such() {
        let hub = TestHub::default();
        let pending = std::future::pending::<()>;
        let second = Duration::from_secs(1);
        let mut offer = hub.offer("node_a", "mread_1", Kind::McpRead, json!(1));
        assert_eq!(hub.next("node_a", second, PLAIN, pending()).await, None);
        assert!(hub.recent(Kind::McpRead).is_empty());
        let reads = Accepts {
            capability: false,
            mcp: true,
        };
        let job = hub.next("node_a", second, reads, pending()).await;
        assert_eq!(job, Some(json!(1)));
        assert_eq!(hub.recent(Kind::McpRead).len(), 1);
        assert!(hub.recent(Kind::Capability).is_empty());
        // The result of another kind of test is not the result of this one.
        assert!(!hub.deliver("node_a", "mread_1", Kind::Connection, outcome()));
        assert!(hub.deliver("node_a", "mread_1", Kind::McpRead, outcome()));
        assert!((&mut offer.reply).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_poll_left_behind_by_a_restarted_node_takes_no_test() {
        let hub = TestHub::default();
        let wait = || {
            hub.next(
                "node_a",
                Duration::from_secs(30),
                PLAIN,
                std::future::pending(),
            )
        };
        let old = wait();
        tokio::pin!(old);
        tokio::select! {
            _ = &mut old => panic!("no test yet"),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        // The node restarted and asks again: the old poll ends at once...
        let new = wait();
        tokio::pin!(new);
        tokio::select! {
            _ = &mut new => panic!("no test yet"),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        assert_eq!(old.await, None);
        // ...and the test goes to the poll that can answer it.
        let mut offer = connection(&hub, "ptest_1", json!(1));
        assert_eq!(new.await, Some(json!(1)));
        assert!((&mut offer.taken).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_queued_before_the_poll_is_not_lost() {
        let hub = TestHub::default();
        let _offer = connection(&hub, "ptest_1", json!(1));
        let job = hub
            .next(
                "node_a",
                Duration::from_secs(30),
                PLAIN,
                std::future::pending(),
            )
            .await;
        assert_eq!(job, Some(json!(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_withdrawn_or_abandoned_never_reaches_the_node() {
        let hub = TestHub::default();
        let offer = connection(&hub, "ptest_1", json!(1));
        assert!(offer.withdraw());
        drop(offer);
        // The caller went away (dropped): the queue is clean and a late result is refused.
        drop(connection(&hub, "ptest_2", json!(2)));
        let job = hub
            .next(
                "node_a",
                Duration::from_secs(1),
                PLAIN,
                std::future::pending(),
            )
            .await;
        assert_eq!(job, None);
        assert!(!hub.deliver("node_a", "ptest_2", Kind::Connection, outcome()));
        assert!(hub.lock().running.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_node_counts_as_connected_for_35_seconds_after_its_last_poll() {
        let hub = TestHub::default();
        assert!(hub.recent(Kind::Connection).is_empty());
        let job = hub
            .next(
                "node_a",
                Duration::from_secs(30),
                PLAIN,
                std::future::pending(),
            )
            .await;
        assert_eq!(job, None, "204 after the wait");
        tokio::time::advance(Duration::from_secs(35)).await;
        assert_eq!(hub.recent(Kind::Connection).len(), 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(hub.recent(Kind::Connection).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_poll_ends_when_the_control_plane_stops() {
        let hub = TestHub::default();
        let job = hub
            .next(
                "node_a",
                Duration::from_secs(30),
                PLAIN,
                std::future::ready(()),
            )
            .await;
        assert_eq!(job, None);
        assert_eq!(hub.lock().nodes["node_a"].asking[0].polls, 0);
    }

    #[test]
    fn a_result_keeps_only_the_fields_of_the_schema_within_its_limits() {
        let parsed: Outcome = serde_json::from_value(json!({
            "ok": false,
            "error": {"code": "dns_error", "message": "The host name does not resolve."},
            "tested_from": {"kind": "node", "node_id": "node_forged"},
            "body": "what the server said"
        }))
        .unwrap();
        assert_eq!(parsed.check(), Ok(()));
        assert_eq!(
            json!(parsed),
            json!({"ok": false, "error": {"code": "dns_error", "message": "The host name does not resolve."}})
        );
        let unknown_code =
            serde_json::from_value::<Outcome>(json!({"ok": false, "error": {"code": "teapot"}}));
        assert!(unknown_code.is_err());
        let too_long: Outcome = serde_json::from_value(
            json!({"ok": false, "error": {"code": "timeout", "message": "x".repeat(501)}}),
        )
        .unwrap();
        assert_eq!(too_long.check(), Err("/error/message"));
        let many: Outcome =
            serde_json::from_value(json!({"ok": true, "models": vec!["m"; 201]})).unwrap();
        assert_eq!(many.check(), Err("/models"));
        let zero: Outcome = serde_json::from_value(
            json!({"ok": true, "default_context_window": {"value": 0, "model": "m"}}),
        )
        .unwrap();
        assert_eq!(zero.check(), Err("/default_context_window/value"));
    }
}
