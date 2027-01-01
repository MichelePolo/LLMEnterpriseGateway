//! The calls of a node to the servers (docs/spec/mcp.md, «Verso il server»). A server of the
//! new protocol gets one request. An older one also needs a handshake, whose session is kept
//! for the next calls of the same key: two keys never share the state of a server.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use lgw_mcp::{Call, Delivery, Protocol, Server, Stop, deliver, legacy_request, outbound};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::time::{Instant, timeout};

use crate::VERSION;
use crate::handshake::{Found, Legacy, NEW_ERRORS, discover, found};
use crate::transport::{Failure, Reply, Upstream};

/// Largest answer of a server, notifications of progress included.
pub const MAX_ANSWER: usize = 5 << 20;
/// Sessions open at the same time, and how long one stays without calls.
pub const MAX_SESSIONS: usize = 1000;
pub const SESSION_IDLE: Duration = Duration::from_secs(600);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(2);

/// Receives the notifications of progress for the client.
pub type Progress<'a> = &'a mut (dyn FnMut(Value) + Send);

/// How a call ended.
#[derive(Debug)]
pub struct Called {
    /// The protocol spoken with the server, when it is known.
    pub protocol: Option<Protocol>,
    pub outcome: Result<Delivery, Stop>,
    /// What went wrong, for the log of the node: never the words of the server.
    pub failure: Option<Failure>,
}

/// What a node remembers between the calls.
#[derive(Default)]
pub struct Caller {
    /// By server and key of the gateway.
    sessions: Mutex<HashMap<(String, String), Arc<Session>>>,
    /// Servers that no longer speak the protocol of their catalog, by id.
    protocols: Mutex<HashMap<String, Negotiated>>,
}

struct Negotiated {
    server: Upstream,
    /// What the catalog said: when a new reading changes it, the reading wins.
    catalog: Option<Protocol>,
    protocol: Protocol,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("lock poisoned")
}

/// Runs `work` on its own, if there is still a runtime.
fn detach(work: impl Future<Output = ()> + Send + 'static) {
    if let Ok(handle) = Handle::try_current() {
        handle.spawn(work);
    }
}

/// The handshake with a server for one key. When nobody uses it any more it closes.
struct Session {
    server: Upstream,
    agreed: Mutex<Option<Arc<Legacy>>>,
    last_used: Mutex<Instant>,
    /// Ids of the requests: two calls in progress never have the same.
    next_id: AtomicU64,
}

impl Session {
    fn new(server: Upstream) -> Self {
        Self {
            server,
            agreed: Mutex::default(),
            last_used: Mutex::new(Instant::now()),
            next_id: AtomicU64::new(2),
        }
    }

    fn touch(&self) {
        *lock(&self.last_used) = Instant::now();
    }

    /// The handshake in force, made now if there is none. Two calls may make it together:
    /// the one that ends second takes the session of the first and closes its own.
    async fn open(&self) -> Result<Arc<Legacy>, Failure> {
        if let Some(agreed) = lock(&self.agreed).clone() {
            return Ok(agreed);
        }
        let mut mine = Legacy::default();
        let hello = mine.open(&self.server, MAX_ANSWER).await;
        let server = self.server.clone();
        if let Err(failure) = hello {
            detach(async move { mine.close(&server).await });
            return Err(failure);
        }
        let mut agreed = lock(&self.agreed);
        if let Some(first) = agreed.clone() {
            detach(async move { mine.close(&server).await });
            return Ok(first);
        }
        Ok(agreed.insert(Arc::new(mine)).clone())
    }

    /// The server does not know this session any more.
    fn forget(&self, expired: &Arc<Legacy>) {
        let mut agreed = lock(&self.agreed);
        if agreed.as_ref().is_some_and(|a| Arc::ptr_eq(a, expired)) {
            *agreed = None;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let agreed = self.agreed.get_mut().ok().and_then(Option::take);
        if let Some(agreed) = agreed {
            let server = self.server.clone();
            detach(async move { agreed.close(&server).await });
        }
    }
}

/// Tells an older server that nobody waits for a request any more, when dropped before its
/// answer: the client left, or the time is over. For the new protocol closing the connection
/// is enough.
struct Cancel<'a> {
    server: &'a Upstream,
    agreed: &'a Legacy,
    id: u64,
    waiting: bool,
}

impl Drop for Cancel<'_> {
    fn drop(&mut self) {
        if !self.waiting {
            return;
        }
        let (server, headers) = (self.server.clone(), self.agreed.headers());
        let params = json!({"requestId": self.id});
        let body = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params});
        detach(async move {
            let _ = timeout(CANCEL_TIMEOUT, server.post(&headers, &body, 0)).await;
        });
    }
}

/// The outcome of one attempt.
enum Attempt {
    Answered(Reply),
    Failed(Failure),
    /// The handshake failed: the call did not leave.
    NoHandshake(Failure),
}

impl Attempt {
    fn status(&self) -> Option<u16> {
        match self {
            Self::Answered(reply) => Some(reply.status),
            Self::Failed(Failure::Status(status)) => Some(*status),
            _ => None,
        }
    }

    /// Whether the server refused the request without reading it as a call, as one does that
    /// speaks another generation of the protocol.
    fn refused(&self, legacy: bool) -> bool {
        if legacy {
            return matches!(
                self,
                Self::NoHandshake(Failure::Status(400..=499) | Failure::Unexpected(_))
            );
        }
        let of_the_new = match self {
            Self::Answered(reply) => match &reply.result {
                Ok(_) => return false,
                Err(error) => NEW_ERRORS.contains(&error.code),
            },
            _ => false,
        };
        !of_the_new && matches!(self.status(), Some(400 | 404 | 405))
    }
}

fn stop(failure: &Failure) -> Stop {
    match failure {
        Failure::Unauthorized => Stop::ServerUnauthorized,
        Failure::TooLarge => Stop::ResponseTooLarge,
        // The client has a timeout for the connection only.
        Failure::Unreachable
        | Failure::Dns
        | Failure::Tls
        | Failure::Timeout
        | Failure::Broken
        | Failure::Egress(_)
        | Failure::Proxy(_)
        | Failure::Status(429 | 500..=599) => Stop::ServerUnavailable,
        Failure::Status(_) | Failure::Unexpected(_) => Stop::ServerInvalidResponse,
    }
}

impl Caller {
    /// Makes a call the node admitted, within the time the server has. Dropping it cancels
    /// the call. `key_id` is the key of the gateway.
    pub async fn call(
        &self,
        server: &Server,
        key_id: &str,
        upstream: &Upstream,
        call: &Call,
        progress: Progress<'_>,
    ) -> Called {
        let mut protocol = self.protocol(server, upstream);
        let limit = Duration::from_millis(server.timeout_ms);
        let work = self.negotiate(server, key_id, upstream, call, progress, &mut protocol);
        let done = timeout(limit, work).await;
        let (outcome, failure) = match done {
            Err(_) => (Err(Stop::Timeout), None),
            Ok(Err(failure)) => (Err(stop(&failure)), Some(failure)),
            Ok(Ok(reply)) => {
                let result = reply.result.map_err(|e| (e.code, e.message));
                let spoken = protocol.unwrap_or(Protocol::V2026_07_28);
                (deliver(server, spoken, call, result), None)
            }
        };
        Called {
            protocol,
            outcome,
            failure,
        }
    }

    /// The protocol of the last negotiation, or of the catalog.
    fn protocol(&self, server: &Server, upstream: &Upstream) -> Option<Protocol> {
        let protocols = lock(&self.protocols);
        let negotiated = protocols
            .get(&server.id)
            .filter(|n| n.catalog == server.protocol && n.server.same_as(upstream));
        negotiated.map(|n| n.protocol).or(server.protocol)
    }

    /// Makes the call. When the server refuses the protocol, asks which one it speaks and, if
    /// it is the other, makes the call again: the refused one was not executed.
    async fn negotiate(
        &self,
        server: &Server,
        key_id: &str,
        upstream: &Upstream,
        call: &Call,
        progress: Progress<'_>,
        protocol: &mut Option<Protocol>,
    ) -> Result<Reply, Failure> {
        let mut first = None;
        if let Some(known) = *protocol {
            let legacy = known.is_legacy();
            let attempt = self
                .attempt(server, key_id, upstream, call, progress, protocol)
                .await;
            if !attempt.refused(legacy) {
                return attempt.into_reply();
            }
            first = Some((legacy, attempt));
        }
        let legacy = match found(discover(upstream, MAX_ANSWER).await) {
            Ok(Found::New(_)) => false,
            Ok(Found::Older) => true,
            Err(failure) => return first.map_or(Err(failure), |(_, a)| a.into_reply()),
        };
        if let Some((was_legacy, attempt)) = first
            && was_legacy == legacy
        {
            return attempt.into_reply();
        }
        let now = match legacy {
            true => Protocol::V2025_11_25,
            false => Protocol::V2026_07_28,
        };
        *protocol = Some(now);
        let attempt = self
            .attempt(server, key_id, upstream, call, progress, protocol)
            .await;
        if !attempt.refused(legacy) {
            let negotiated = Negotiated {
                server: upstream.clone(),
                catalog: server.protocol,
                protocol: now,
            };
            lock(&self.protocols).insert(server.id.clone(), negotiated);
        }
        attempt.into_reply()
    }

    async fn attempt(
        &self,
        server: &Server,
        key_id: &str,
        upstream: &Upstream,
        call: &Call,
        progress: Progress<'_>,
        protocol: &mut Option<Protocol>,
    ) -> Attempt {
        let mut notify = |params: &_| {
            if let Some(notification) = call.progress(params) {
                progress(notification);
            }
        };
        if !protocol.is_some_and(Protocol::is_legacy) {
            let own = outbound(server, call, VERSION);
            let reply = upstream
                .exchange(&own.headers, &own.body, MAX_ANSWER, false, &mut notify)
                .await;
            return reply.map_or_else(Attempt::Failed, Attempt::Answered);
        }
        let session = self.session(&server.id, key_id, upstream);
        let mut reopened = false;
        loop {
            let agreed = match session.open().await {
                Ok(agreed) => agreed,
                Err(failure) => return Attempt::NoHandshake(failure),
            };
            *protocol = agreed.version;
            let id = session.next_id.fetch_add(1, Ordering::Relaxed);
            let body = legacy_request(call, id);
            let mut cancel = Cancel {
                server: upstream,
                agreed: &agreed,
                id,
                waiting: true,
            };
            let reply = upstream
                .exchange(&agreed.headers(), &body, MAX_ANSWER, true, &mut notify)
                .await;
            // Too large, or not of the protocol: the server may still be working.
            cancel.waiting = matches!(reply, Err(Failure::TooLarge | Failure::Unexpected(_)));
            drop(cancel);
            session.touch();
            let attempt = reply.map_or_else(Attempt::Failed, Attempt::Answered);
            if agreed.session.is_none() || attempt.status() != Some(404) {
                return attempt;
            }
            session.forget(&agreed);
            if reopened {
                return attempt;
            }
            reopened = true;
        }
    }

    /// The session of a key with a server, new when the address or the credential changed.
    fn session(&self, server_id: &str, key_id: &str, upstream: &Upstream) -> Arc<Session> {
        let mut sessions = lock(&self.sessions);
        let key = (server_id.to_string(), key_id.to_string());
        if let Some(session) = sessions.get(&key)
            && session.server.same_as(upstream)
        {
            session.touch();
            return session.clone();
        }
        if sessions.len() >= MAX_SESSIONS && !sessions.contains_key(&key) {
            let least_used = sessions
                .iter()
                .min_by_key(|(_, s)| (Arc::strong_count(s) > 1, *lock(&s.last_used)))
                .map(|(key, _)| key.clone());
            if let Some(least_used) = least_used {
                sessions.remove(&least_used);
            }
        }
        let session = Arc::new(Session::new(upstream.clone()));
        sessions.insert(key, session.clone());
        session
    }

    /// Closes the sessions without calls for [`SESSION_IDLE`].
    pub fn close_idle(&self) {
        lock(&self.sessions)
            .retain(|_, s| Arc::strong_count(s) > 1 || lock(&s.last_used).elapsed() < SESSION_IDLE);
    }

    /// Closes the sessions of the servers that changed address or credential, or that are not
    /// there any more. `now` gives a server as the snapshot in use has it.
    pub fn follow(&self, now: impl Fn(&str) -> Option<Upstream>) {
        let mut current: HashMap<String, Option<Upstream>> = HashMap::new();
        let mut same = |id: &str, server: &Upstream| {
            let current = current.entry(id.into()).or_insert_with(|| now(id));
            current.as_ref().is_some_and(|c| c.same_as(server))
        };
        lock(&self.sessions).retain(|(id, _), s| same(id, &s.server));
        lock(&self.protocols).retain(|id, n| same(id, &n.server));
    }

    /// Closes every session, before the node stops.
    pub async fn close(&self) {
        let sessions: Vec<_> = lock(&self.sessions).drain().map(|(_, s)| s).collect();
        let mut closing = tokio::task::JoinSet::new();
        for session in sessions {
            let agreed = lock(&session.agreed).take();
            if let Some(agreed) = agreed {
                let server = session.server.clone();
                closing.spawn(async move { agreed.close(&server).await });
            }
        }
        closing.join_all().await;
    }
}

impl Attempt {
    fn into_reply(self) -> Result<Reply, Failure> {
        match self {
            Self::Answered(reply) => Ok(reply),
            Self::Failed(failure) | Self::NoHandshake(failure) => Err(failure),
        }
    }
}
