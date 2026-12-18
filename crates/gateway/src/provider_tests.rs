//! Connection tests for the control plane (ADR-0035): a second long poll next to the
//! snapshot one. The node takes one test at a time, opens the request encrypted for it,
//! runs the test with its own network, DNS and the Bifrost of its snapshot, and hands back
//! only the fields it read. It runs outside the request path: serving never waits for it.

use std::sync::Arc;
use std::time::Duration;

use lgw_config::Secret;
use lgw_config::secrets::{Jwe, NodeKey};
use lgw_provider_probe::probe::not_started;
use lgw_provider_probe::{ProviderTestRequest, Runner};
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::AppState;

/// How often a node asks again a control plane that does not know the operation.
const OLD_CONTROL_PLANE_RETRY: Duration = Duration::from_secs(300);

/// Where the node asks for tests.
pub struct Channel {
    pub base: String,
    pub token: Secret,
    pub key: NodeKey,
}

/// `ProviderTestJob` of distribution.yaml.
#[derive(Deserialize)]
struct Job {
    id: String,
    expires_at: String,
    request: Jwe,
}

enum Poll {
    Job(Job),
    Idle,
    /// `404`: the control plane is older than ADR-0035.
    Unknown,
}

pub async fn run(state: Arc<AppState>, channel: Channel) {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(45))
        .build()
        .expect("static client configuration");
    let url = format!(
        "{}/distribution/v1/provider-tests?wait=30",
        channel.base.trim_end_matches('/')
    );
    let mut backoff = Duration::from_secs(1);
    let mut told_old = false;
    loop {
        match poll(&client, &url, &channel.token).await {
            Ok(Poll::Job(job)) => {
                backoff = Duration::from_secs(1);
                handle(&state, &client, &channel, job).await;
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

/// The test id goes into a URL path: only the shape distribution.yaml allows.
fn valid_id(id: &str) -> bool {
    id.strip_prefix("ptest_").is_some_and(|rest| {
        (8..=40).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Whether the control plane no longer waits for this test. A date that does not parse
/// counts as expired: the job is not what the contract says.
fn expired(expires_at: &str, now: OffsetDateTime) -> bool {
    OffsetDateTime::parse(expires_at, &Rfc3339).map_or(true, |t| t <= now)
}

async fn handle(state: &AppState, client: &reqwest::Client, channel: &Channel, job: Job) {
    if !valid_id(&job.id) {
        tracing::warn!("connection test with a malformed id: dropped");
        return;
    }
    let outcome = if expired(&job.expires_at, OffsetDateTime::now_utc()) {
        // Not run; answered at once, so that a control plane still waiting (a clock of
        // this node ahead of its own) does not wait in vain. A late answer gets 404.
        tracing::warn!(test = %job.id, "connection test already expired by this node's clock: not run");
        not_started(
            "timeout",
            "The test expired before the node could run it: check that the clocks of the node and the control plane agree.",
        )
    } else {
        run_test(state, channel, &job).await
    };
    if let Err(e) = hand_back(client, channel, &job.id, &outcome).await {
        tracing::warn!(test = %job.id, error = %e, "cannot hand back the connection test result");
    }
}

/// Opens the request and runs the test, with the Bifrost of the snapshot in use.
async fn run_test(state: &AppState, channel: &Channel, job: &Job) -> Value {
    match ProviderTestRequest::open(&job.request, &channel.key) {
        Ok(request) => {
            tracing::info!(test = %job.id, family = %request.family, "running a connection test for the control plane");
            let bifrost = state.current().and_then(|rt| {
                rt.snapshot
                    .document
                    .sidecars
                    .bifrost
                    .as_ref()
                    .map(|s| s.base_url.clone())
            });
            request.run(Runner::Node, bifrost.as_deref()).await
        }
        Err(e) => {
            tracing::warn!(test = %job.id, error = %e, "connection test request refused");
            not_started(
                "unexpected_response",
                "The node could not open the test request.",
            )
        }
    }
}

async fn hand_back(
    client: &reqwest::Client,
    channel: &Channel,
    id: &str,
    outcome: &Value,
) -> anyhow::Result<()> {
    let url = format!(
        "{}/distribution/v1/provider-tests/{id}/result",
        channel.base.trim_end_matches('/')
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
        assert!(valid_id("ptest_0190f3a2b4c5d6e7"));
        for bad in [
            "ptest_short",
            "ptest_../../snapshot",
            "ptest_0190f3a2b4c5d6e7?x=1",
            "node_0190f3a2b4c5d6e7",
            &format!("ptest_{}", "a".repeat(41)),
        ] {
            assert!(!valid_id(bad), "{bad}");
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
