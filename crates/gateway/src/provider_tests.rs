//! Connection tests for the control plane (ADR-0035): a second long poll next to the
//! snapshot one. The node takes one test at a time, opens the request encrypted for it,
//! runs the test with its own network, DNS and the Bifrost of its snapshot, and hands back
//! only the fields it read. It runs outside the request path: serving never waits for it.
//!
//! The same poll brings the capability tests (ADR-0056) when the node declares the suite
//! it knows. One of them runs in a task of its own, for up to 15 minutes; meanwhile the
//! node asks for connection tests only, with a short wait, so that it asks for the next
//! capability test soon after this one ends.
//!
//! It also brings the readings of MCP catalogs (ADR-0064), run like a connection test.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lgw_config::Secret;
use lgw_config::secrets::{Jwe, NodeKey};
use lgw_egress::outbound::OwnClient;
use lgw_mcp_client::read::ErrorCode;
use lgw_mcp_client::{Outcome, ReadRequest};
use lgw_provider_probe::probe::not_started;
use lgw_provider_probe::{ProviderTestRequest, Runner};
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::AppState;
use crate::capability_tests;

/// How often a node asks again a control plane that does not know the operation.
const OLD_CONTROL_PLANE_RETRY: Duration = Duration::from_secs(300);

/// How long a poll waits, in seconds, when the node asks for capability tests too.
const WAIT_FREE: u64 = 30;

/// How long a poll waits when the node cannot take a capability test (no snapshot yet, or
/// one running): short, so that it asks with the suite soon after it can, well within the
/// 30 seconds a test waits to be taken.
const WAIT_NOT_FREE: u64 = 5;

/// Where the node asks for tests.
pub struct Channel {
    pub base: String,
    pub token: Secret,
    pub key: NodeKey,
}

/// The jobs whose request is encrypted for this node, run one at a time in the poll itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Errand {
    /// `ProviderTestJob` of distribution.yaml.
    Connection,
    /// `McpReadJob`.
    McpRead,
}

impl Errand {
    fn id_prefix(self) -> &'static str {
        match self {
            Self::Connection => "ptest_",
            Self::McpRead => "mread_",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Connection => "provider-tests",
            Self::McpRead => "mcp-reads",
        }
    }

    /// The result of a job that did not run, in our own words.
    fn not_run(self, timeout: bool, message: &str) -> Value {
        match self {
            Self::Connection if timeout => not_started("timeout", message),
            Self::Connection => not_started("unexpected_response", message),
            Self::McpRead => {
                let code = match timeout {
                    true => ErrorCode::Timeout,
                    false => ErrorCode::UnexpectedResponse,
                };
                json!(Outcome::failed(code, message))
            }
        }
    }
}

/// The members that the two jobs share.
#[derive(Deserialize)]
struct Job {
    id: String,
    expires_at: String,
    request: Jwe,
}

enum Poll {
    /// A connection test, or what its `kind` says.
    Job(Value),
    Idle,
    /// `404`: the control plane is older than ADR-0035.
    Unknown,
}

/// Set while a capability test runs; cleared when its task ends, even by a panic.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub async fn run(state: Arc<AppState>, channel: Channel) {
    let clients = OwnClient::new(|b| {
        b.connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45))
    })
    .expect("static client configuration");
    let channel = Arc::new(channel);
    let endpoint = format!(
        "{}/distribution/v1/provider-tests",
        channel.base.trim_end_matches('/')
    );
    let with_suite = format!(
        "{endpoint}?wait={WAIT_FREE}&mcp=true&capability_suite={}",
        lgw_capability_tests::Suite::get().version()
    );
    let without_suite = format!("{endpoint}?wait={WAIT_NOT_FREE}&mcp=true");
    let busy = Arc::new(AtomicBool::new(false));
    let mut backoff = Duration::from_secs(1);
    let mut told_old = false;
    loop {
        // Capability tests only with a snapshot to run them on, and one at a time.
        let free = !busy.load(Ordering::Acquire) && state.current().is_some();
        let url = if free { &with_suite } else { &without_suite };
        let client = clients.to(url).await;
        match poll(client, url, &channel.token).await {
            Ok(Poll::Job(job)) if job["kind"] == "capability" => {
                backoff = Duration::from_secs(1);
                take_capability_test(&state, client, &channel, &busy, job);
            }
            Ok(Poll::Job(job)) => {
                backoff = Duration::from_secs(1);
                let errand = match job["kind"].as_str() {
                    Some("mcp_read") => Errand::McpRead,
                    _ => Errand::Connection,
                };
                match serde_json::from_value::<Job>(job) {
                    Ok(job) => handle(&state, client, &channel, errand, job).await,
                    Err(e) => {
                        tracing::warn!(error = %e, "connection test not as the contract says: dropped")
                    }
                }
            }
            Ok(Poll::Idle) => backoff = Duration::from_secs(1),
            Ok(Poll::Unknown) => {
                if !told_old {
                    tracing::info!(
                        "the control plane does not hand out connection tests (older than ADR-0035): asking again every 5 minutes"
                    );
                    told_old = true;
                }
                tokio::time::sleep(OLD_CONTROL_PLANE_RETRY).await;
            }
            Err(e) => {
                // The snapshot loop already reports a control plane that is down.
                tracing::debug!(error = %e, retry_in_s = backoff.as_secs(), "connection test poll failed");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn poll(client: &reqwest::Client, url: &str, token: &Secret) -> anyhow::Result<Poll> {
    let res = client
        .get(url)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .send()
        .await?;
    match res.status() {
        StatusCode::OK => Ok(Poll::Job(res.json().await?)),
        StatusCode::NO_CONTENT => Ok(Poll::Idle),
        StatusCode::NOT_FOUND => Ok(Poll::Unknown),
        s => anyhow::bail!("control plane answered {s}"),
    }
}

/// Starts a capability test in a task of its own, which hands the result back. A job that
/// is not what the contract says is dropped: without a valid id there is nowhere to answer.
fn take_capability_test(
    state: &Arc<AppState>,
    client: &reqwest::Client,
    channel: &Arc<Channel>,
    busy: &Arc<AtomicBool>,
    job: Value,
) {
    let job = match serde_json::from_value::<capability_tests::Job>(job) {
        Ok(job) => job,
        Err(e) => {
            tracing::warn!(error = %e, "capability test not as the contract says: dropped");
            return;
        }
    };
    if let Err(why) = job.check() {
        tracing::warn!(test = %job.id, why, "capability test dropped");
        return;
    }
    if busy.swap(true, Ordering::AcqRel) {
        // The node did not ask for one: the control plane gives them only to who asks.
        tracing::warn!(test = %job.id, "capability test while another runs: dropped");
        return;
    }
    let busy = Busy(busy.clone());
    let (state, client, channel) = (state.clone(), client.clone(), channel.clone());
    tokio::spawn(async move {
        let _busy = busy;
        let (_, late) = job.deadlines();
        let Some(outcome) = capability_tests::run(&state, &job).await else {
            return;
        };
        hand_back_capability(&client, &channel, &job.id, &outcome, late).await;
    });
}

/// Hands a capability test result back, trying again while the control plane can still
/// accept it (`expires_at` + 60 s). It keeps the first result it gets: a repeat after a
/// lost answer changes nothing.
async fn hand_back_capability(
    client: &reqwest::Client,
    channel: &Channel,
    id: &str,
    outcome: &capability_tests::TestOutcome,
    until: tokio::time::Instant,
) {
    let url = format!(
        "{}/distribution/v1/capability-tests/{id}/result",
        channel.base.trim_end_matches('/')
    );
    let mut backoff = Duration::from_secs(1);
    loop {
        let res = client
            .post(&url)
            .header(AUTHORIZATION, format!("Bearer {}", channel.token.expose()))
            .json(outcome)
            .send()
            .await;
        let error = match res.map(|r| r.status()) {
            Ok(s) if s.is_success() => {
                tracing::info!(test = %id, "capability test result handed back");
                return;
            }
            Ok(s @ (StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY)) => {
                // Too late, or a result the control plane refuses: trying again changes nothing.
                tracing::warn!(test = %id, status = %s, "capability test result not accepted");
                return;
            }
            Ok(s) => format!("control plane answered {s}"),
            Err(e) => e.to_string(),
        };
        if tokio::time::Instant::now() + backoff >= until {
            tracing::warn!(test = %id, error = %error, "capability test result lost: the control plane no longer accepts it");
            return;
        }
        tracing::debug!(test = %id, error = %error, retry_in_s = backoff.as_secs(), "capability test result not handed back yet");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// The test id goes into a URL path: only the shape distribution.yaml allows.
fn valid_id(errand: Errand, id: &str) -> bool {
    id.strip_prefix(errand.id_prefix()).is_some_and(|rest| {
        (8..=40).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Whether the control plane no longer waits for this test. A date that does not parse
/// counts as expired: the job is not what the contract says.
fn expired(expires_at: &str, now: OffsetDateTime) -> bool {
    OffsetDateTime::parse(expires_at, &Rfc3339).map_or(true, |t| t <= now)
}

async fn handle(
    state: &AppState,
    client: &reqwest::Client,
    channel: &Channel,
    errand: Errand,
    job: Job,
) {
    if !valid_id(errand, &job.id) {
        tracing::warn!("connection test with a malformed id: dropped");
        return;
    }
    let outcome = if expired(&job.expires_at, OffsetDateTime::now_utc()) {
        // Not run; answered at once, so that a control plane still waiting (a clock of
        // this node ahead of its own) does not wait in vain. A late answer gets 404.
        tracing::warn!(test = %job.id, "connection test already expired by this node's clock: not run");
        errand.not_run(
            true,
            "The test expired before the node could run it: check that the clocks of the node and the control plane agree.",
        )
    } else {
        match errand {
            Errand::Connection => run_test(state, channel, &job).await,
            Errand::McpRead => read_catalog(channel, &job).await,
        }
    };
    if let Err(e) = hand_back(client, channel, errand, &job.id, &outcome).await {
        tracing::warn!(test = %job.id, error = %e, "cannot hand back the connection test result");
    }
}

/// Opens the request and runs the test, with the Bifrost this node calls.
async fn run_test(state: &AppState, channel: &Channel, job: &Job) -> Value {
    match ProviderTestRequest::open(&job.request, &channel.key) {
        Ok(request) => {
            tracing::info!(test = %job.id, family = %request.family, "running a connection test for the control plane");
            let bifrost = state
                .current()
                .and_then(|rt| rt.bifrost_url().map(str::to_string));
            request.run(Runner::Node, bifrost.as_deref()).await
        }
        Err(e) => {
            tracing::warn!(test = %job.id, error = %e, "connection test request refused");
            Errand::Connection.not_run(false, "The node could not open the test request.")
        }
    }
}

/// Opens the request and reads the catalog of the MCP server.
async fn read_catalog(channel: &Channel, job: &Job) -> Value {
    match ReadRequest::open(&job.request, &channel.key) {
        Ok(request) => {
            tracing::info!(read = %job.id, server = %request.server_id, "reading an MCP catalog for the control plane");
            json!(request.run().await)
        }
        Err(e) => {
            tracing::warn!(read = %job.id, error = %e, "request to read an MCP catalog refused");
            Errand::McpRead.not_run(false, "The node could not open the request.")
        }
    }
}

async fn hand_back(
    client: &reqwest::Client,
    channel: &Channel,
    errand: Errand,
    id: &str,
    outcome: &Value,
) -> anyhow::Result<()> {
    let url = format!(
        "{}/distribution/v1/{}/{id}/result",
        channel.base.trim_end_matches('/'),
        errand.path()
    );
    let res = client
        .post(url)
        .header(AUTHORIZATION, format!("Bearer {}", channel.token.expose()))
        .json(outcome)
        .send()
        .await?;
    match res.status() {
        s if s.is_success() => Ok(()),
        // The admin call gave up waiting: nothing to do.
        StatusCode::NOT_FOUND => {
            tracing::info!(test = %id, "connection test result arrived after the control plane stopped waiting");
            Ok(())
        }
        s => anyhow::bail!("control plane answered {s}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_test_ids_of_the_contract_go_into_the_url() {
        assert!(valid_id(Errand::Connection, "ptest_0190f3a2b4c5d6e7"));
        assert!(valid_id(Errand::McpRead, "mread_0190f3a2b4c5d6e7"));
        assert!(!valid_id(Errand::McpRead, "ptest_0190f3a2b4c5d6e7"));
        for bad in [
            "ptest_short",
            "ptest_../../snapshot",
            "ptest_0190f3a2b4c5d6e7?x=1",
            "node_0190f3a2b4c5d6e7",
            &format!("ptest_{}", "a".repeat(41)),
        ] {
            assert!(!valid_id(Errand::Connection, bad), "{bad}");
        }
    }

    #[test]
    fn a_test_past_its_expiry_or_without_one_is_dropped() {
        let now = OffsetDateTime::parse("2026-12-18T10:00:00Z", &Rfc3339).unwrap();
        assert!(!expired("2026-12-18T10:00:40Z", now));
        assert!(expired("2026-12-18T10:00:00Z", now));
        assert!(expired("2026-12-18T09:59:00+00:00", now));
        assert!(expired("tomorrow", now));
    }
}
