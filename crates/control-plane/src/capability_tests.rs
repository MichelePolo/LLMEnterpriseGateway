//! Capability tests on the control plane (ADR-0056, docs/spec/capability-tests.md). The
//! Admin API stores a test per deployment, `queued`; the dispatcher here offers each one
//! to a connected node that knows the suite, one test at a time per node, on the long poll
//! of the connection tests ([`crate::provider_tests`]). The poll that takes it makes it
//! `running` before the node has it, so a result can never arrive before its state. The
//! node hands back outcomes, codes and numbers; the latest outcome of each capability that
//! reached the provider becomes an observed capability of the deployment. The control
//! plane never runs a test itself.
//!
//! Tests live in the database, so a restart loses only the offers in flight: the
//! dispatcher offers the `queued` tests again, and expires the `running` ones whose node
//! never answers.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use lgw_capability_tests::{Code, Outcome, ProbeName, Suite};
use lgw_config::money;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;
use tokio::sync::oneshot::{self, error::TryRecvError};
use tokio::time::Instant;

use crate::auth::Principal;
use crate::distribution::authenticate_node;
use crate::error::{ApiError, ApiResult};
use crate::http::{ts, ts_opt};
use crate::provider_tests::{Chosen, Kind, readers};
use crate::state::AppState;

/// Largest result a node may hand back: five probes of numbers and codes.
pub const MAX_RESULT: usize = 64 << 10;

/// The times of the capability tests (docs/spec/capability-tests.md#dove-girano). The
/// tests of the control plane shorten them.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long a test waits for a node once its turn comes.
    pub pickup: Duration,
    /// How long a node has once it takes a test: `expires_at`.
    pub run: Duration,
    /// How long after `expires_at` a result is still accepted.
    pub late: Duration,
    /// How often the dispatcher looks, besides when something wakes it.
    pub tick: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            pickup: Duration::from_secs(30),
            run: Duration::from_secs(15 * 60),
            late: Duration::from_secs(60),
            tick: Duration::from_secs(1),
        }
    }
}

/// The version of the suite compiled into this control plane.
pub fn suite_version() -> &'static str {
    Suite::get().version()
}

/// Whether `v` has the shape of a suite version (`0.1`).
pub fn valid_suite(v: &str) -> bool {
    v.split_once('.').is_some_and(|(major, minor)| {
        [major, minor]
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The nodes that can run a capability test now, heard from most recently first: those
/// that asked with the suite of this control plane in the last 35 seconds, and those
/// running one of its tests (a busy node asks without the suite) that still ask for
/// connection tests. Among them, only those that read credentials.
pub(crate) async fn nodes(state: &AppState) -> ApiResult<Vec<Chosen>> {
    let mut recent = state.tests.recent(Kind::Capability);
    let busy: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT node_id FROM capability_tests
         WHERE state = 'running' AND node_id IS NOT NULL",
    )
    .fetch_all(&state.pool)
    .await?;
    for (id, heard) in state.tests.recent(Kind::Connection) {
        if busy.contains(&id) && !recent.iter().any(|(r, _)| *r == id) {
            recent.push((id, heard));
        }
    }
    readers(state, recent).await
}

/// The results of a test whose probes did not run, all with `code`.
pub(crate) fn not_run(probes: &[ProbeName], code: Code) -> Value {
    Value::Array(
        probes
            .iter()
            .map(|p| {
                json!({"name": p, "outcome": code.outcome(), "code": code,
                       "requests": 0, "duration_ms": 0})
            })
            .collect(),
    )
}

/// An offer of the dispatcher.
enum Offered {
    /// Waiting for a poll of `node` since `since`.
    Waiting {
        node: String,
        since: Instant,
        taken: oneshot::Receiver<()>,
    },
    /// Taken by a poll of `node` at `at`: the poll is making it `running`. Meanwhile it is
    /// not offered again, and `node` counts as busy, as the database does not show it yet.
    Taken { node: String, at: Instant },
}

/// How long a taken test is left alone, and its node busy, while its poll writes `running`.
const SETTLE: Duration = Duration::from_secs(5);

/// The dispatcher of the capability tests: offers, expiries, until the process stops.
pub async fn run(state: Arc<AppState>) {
    let mut offered: HashMap<String, Offered> = HashMap::new();
    let mut unserved: HashMap<String, Instant> = HashMap::new();
    loop {
        if let Err(e) = dispatch(&state, &mut offered, &mut unserved).await {
            tracing::error!(error = %e.detail, "capability tests: the dispatcher failed a round");
        }
        tokio::select! {
            () = state.tests.work.notified() => {}
            () = tokio::time::sleep(state.tests.capability.tick) => {}
            () = state.stopping() => return,
        }
    }
}

/// Ends a test with every probe not run, from `from` (`queued` or `running`).
async fn end(state: &AppState, id: &str, from: &str, code: Code) -> ApiResult<()> {
    let probes: Option<Value> =
        sqlx::query_scalar("SELECT probes FROM capability_tests WHERE id = $1 AND state = $2")
            .bind(id)
            .bind(from)
            .fetch_optional(&state.pool)
            .await?;
    let Some(probes) = probes else {
        return Ok(());
    };
    let probes: Vec<ProbeName> =
        serde_json::from_value(probes).map_err(|_| ApiError::internal())?;
    sqlx::query(
        "UPDATE capability_tests SET state = 'expired', completed_at = now(), results = $3
         WHERE id = $1 AND state = $2",
    )
    .bind(id)
    .bind(from)
    .bind(not_run(&probes, code))
    .execute(&state.pool)
    .await?;
    tracing::info!(test = %id, code = ?code, "capability test expired");
    Ok(())
}

/// One round: offers taken or past their time, `running` tests past their time, and the
/// `queued` tests offered to free nodes, oldest first.
async fn dispatch(
    state: &AppState,
    offered: &mut HashMap<String, Offered>,
    unserved: &mut HashMap<String, Instant>,
) -> ApiResult<()> {
    let timing = state.tests.capability;
    let now = Instant::now();

    let mut not_taken = Vec::new();
    for (id, offer) in offered.iter_mut() {
        if let Offered::Waiting { node, since, taken } = offer {
            let taken = match taken.try_recv() {
                Ok(()) | Err(TryRecvError::Closed) => true,
                Err(TryRecvError::Empty) if now.duration_since(*since) < timing.pickup => false,
                Err(TryRecvError::Empty) => {
                    let withdrawn = state.tests.withdraw(node, id);
                    if withdrawn {
                        not_taken.push(id.clone());
                    }
                    // Not withdrawn: taken in between, and its poll is on it.
                    !withdrawn
                }
            };
            if taken {
                let node = node.clone();
                *offer = Offered::Taken { node, at: now };
            }
        }
    }
    offered.retain(
        |_, o| !matches!(o, Offered::Taken { at, .. } if now.duration_since(*at) >= SETTLE),
    );
    for id in &not_taken {
        offered.remove(id);
        end(state, id, "queued", Code::NodeUnavailable).await?;
    }

    let cutoff = OffsetDateTime::now_utc() - timing.late;
    let overdue: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM capability_tests WHERE state = 'running' AND expires_at < $1",
    )
    .bind(cutoff)
    .fetch_all(&state.pool)
    .await?;
    for id in &overdue {
        end(state, id, "running", Code::Expired).await?;
    }
    if !overdue.is_empty() {
        state.tests.work.notify_one();
    }

    let queued =
        sqlx::query("SELECT * FROM capability_tests WHERE state = 'queued' ORDER BY id LIMIT 500")
            .fetch_all(&state.pool)
            .await?;
    let ids: HashSet<String> = queued.iter().map(|r| r.get("id")).collect();
    unserved.retain(|id, _| ids.contains(id));
    if queued.is_empty() {
        return Ok(());
    }
    let nodes = nodes(state).await?;
    let mut busy: HashSet<String> = sqlx::query_scalar(
        "SELECT DISTINCT node_id FROM capability_tests
         WHERE state = 'running' AND node_id IS NOT NULL",
    )
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();
    // A node with an offer is busy, waiting or just taken: a poll that takes a test wakes
    // this dispatcher before it writes the test `running`.
    busy.extend(offered.values().map(|o| match o {
        Offered::Waiting { node, .. } | Offered::Taken { node, .. } => node.clone(),
    }));
    for row in &queued {
        let id: String = row.try_get("id")?;
        if offered.contains_key(&id) {
            continue;
        }
        let pinned: bool = row.try_get("pinned")?;
        let pinned_to: Option<String> = row.try_get("node_id")?;
        let candidates: Vec<&Chosen> = nodes
            .iter()
            .filter(|n| !pinned || pinned_to.as_deref() == Some(n.id.as_str()))
            .collect();
        if candidates.is_empty() {
            // No node can take it: it waits at most the pickup time.
            let since = *unserved.entry(id.clone()).or_insert(now);
            if now.duration_since(since) >= timing.pickup {
                unserved.remove(&id);
                end(state, &id, "queued", Code::NodeUnavailable).await?;
            }
            continue;
        }
        unserved.remove(&id);
        // Every node it can go to is busy: its turn has not come.
        let Some(node) = candidates.iter().find(|n| !busy.contains(&n.id)) else {
            continue;
        };
        let taken = state
            .tests
            .offer_capability(&node.id, &id, job(row, timing)?);
        busy.insert(node.id.clone());
        offered.insert(
            id,
            Offered::Waiting {
                node: node.id.clone(),
                since: now,
                taken,
            },
        );
    }
    Ok(())
}

/// The `CapabilityTestJob` of a test (distribution.yaml). `expires_at` is set again when
/// a poll takes it.
fn job(row: &PgRow, timing: Timing) -> ApiResult<Value> {
    let mut job = json!({
        "kind": "capability",
        "id": row.try_get::<String, _>("id")?,
        "organization_id": row.try_get::<String, _>("organization_id")?,
        "project_id": row.try_get::<String, _>("project_id")?,
        "user_id": row.try_get::<String, _>("created_by")?,
        "deployment_id": row.try_get::<String, _>("deployment_id")?,
        "snapshot_version": row.try_get::<i64, _>("snapshot_version")?,
        "suite_version": row.try_get::<String, _>("suite_version")?,
        "probes": row.try_get::<Value, _>("probes")?,
        "expires_at": ts(OffsetDateTime::now_utc() + timing.run),
    });
    if let Some(colors) = row.try_get::<Option<Value>, _>("colors")? {
        job["colors"] = colors;
    }
    if let Some(max_cost) = row.try_get::<Option<Value>, _>("max_cost")? {
        job["max_cost"] = max_cost;
    }
    Ok(job)
}

/// A capability test a poll of `node_id` has taken: `running` from now, with its
/// `expires_at`, before the node has it. `None` when it is no longer `queued` (another
/// poll took it, or it expired meanwhile), and the poll answers `204`.
pub(crate) async fn hand_over(
    state: &AppState,
    node_id: &str,
    mut job: Value,
) -> ApiResult<Option<Value>> {
    let id = job["id"].as_str().unwrap_or_default().to_string();
    let expires = OffsetDateTime::now_utc() + state.tests.capability.run;
    // To the microsecond, as the database keeps it: the node and the Admin API see the
    // same instant.
    let expires = expires
        .replace_nanosecond(expires.nanosecond() / 1_000 * 1_000)
        .expect("a whole number of microseconds is a valid nanosecond");
    let taken = sqlx::query(
        "UPDATE capability_tests
         SET state = 'running', node_id = $2, started_at = now(), expires_at = $3
         WHERE id = $1 AND state = 'queued' AND (NOT pinned OR node_id = $2)",
    )
    .bind(&id)
    .bind(node_id)
    .bind(expires)
    .execute(&state.pool)
    .await?
    .rows_affected();
    if taken == 0 {
        return Ok(None);
    }
    tracing::info!(test = %id, node = %node_id, "capability test taken");
    job["expires_at"] = json!(ts(expires));
    Ok(Some(job))
}

/// `CapabilityTestOutcome` of distribution.yaml, as a node hands it back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeOutcome {
    suite_version: String,
    gateway_version: String,
    snapshot_version: i64,
    #[serde(default)]
    upstream_model: Option<String>,
    probes: Vec<Value>,
}

/// What the control plane reads of each probe once the schema has checked it.
#[derive(Deserialize)]
struct ProbeView {
    name: ProbeName,
    outcome: Outcome,
    code: Code,
    #[serde(default)]
    cost: Option<MoneyView>,
}

#[derive(Deserialize)]
struct MoneyView {
    amount: String,
    currency: String,
}

fn result_schema() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| {
        let schema: Value = serde_json::from_str(lgw_capability_tests::RESULT_SCHEMA_JSON)
            .expect("the result schema compiled in is JSON");
        jsonschema::validator_for(&schema).expect("the result schema compiled in is valid")
    })
}

/// A result checked against the schema and against the probes of its test.
struct Checked {
    outcome: NodeOutcome,
    probes: Vec<ProbeView>,
    cost: Option<Value>,
}

/// `422 invalid_result` at `pointer`. The error never quotes the body.
fn invalid(pointer: &str) -> ApiError {
    ApiError::unprocessable(
        "invalid_result",
        "The result does not follow CapabilityTestOutcome.",
    )
    .field(
        pointer,
        "outside the schema, its limits or the probes of the test",
    )
}

fn check(body: &[u8], suite: &str, asked: &[ProbeName]) -> ApiResult<Checked> {
    let outcome: NodeOutcome = serde_json::from_slice(body).map_err(|_| invalid(""))?;
    if outcome.suite_version != suite {
        return Err(invalid("/suite_version"));
    }
    if outcome.gateway_version.is_empty() || outcome.gateway_version.chars().count() > 64 {
        return Err(invalid("/gateway_version"));
    }
    if outcome.snapshot_version < 1 {
        return Err(invalid("/snapshot_version"));
    }
    if outcome
        .upstream_model
        .as_ref()
        .is_some_and(|m| m.chars().count() > 256)
    {
        return Err(invalid("/upstream_model"));
    }
    let mut probes = Vec::new();
    for (i, p) in outcome.probes.iter().enumerate() {
        if !result_schema().is_valid(p) {
            return Err(invalid(&format!("/probes/{i}")));
        }
        let view: ProbeView =
            serde_json::from_value(p.clone()).map_err(|_| invalid(&format!("/probes/{i}")))?;
        if view.code.outcome() != view.outcome {
            return Err(invalid(&format!("/probes/{i}/outcome")));
        }
        probes.push(view);
    }
    // Every probe of the test, each once.
    let mut names: Vec<ProbeName> = probes.iter().map(|p| p.name).collect();
    let mut expected = asked.to_vec();
    names.sort();
    expected.sort();
    if names != expected {
        return Err(invalid("/probes"));
    }
    let mut total: Option<(i128, String)> = None;
    for (i, p) in probes.iter().enumerate() {
        let Some(c) = &p.cost else { continue };
        let amount =
            money::parse(&c.amount).ok_or_else(|| invalid(&format!("/probes/{i}/cost")))?;
        match &mut total {
            None => total = Some((amount, c.currency.clone())),
            Some((sum, currency)) if *currency == c.currency => *sum += amount,
            Some(_) => return Err(invalid(&format!("/probes/{i}/cost/currency"))),
        }
    }
    Ok(Checked {
        outcome,
        probes,
        cost: total
            .map(|(sum, currency)| json!({"amount": money::format(sum), "currency": currency})),
    })
}

/// `POST /distribution/v1/capability-tests/{test_id}/result`: the result of a test this
/// node took. The first accepted result stays; a repeat gets `204` and changes nothing.
/// `404` for a test of another node, one not running, or more than 60 seconds after its
/// `expires_at`.
pub async fn post_result(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(test_id): Path<String>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let node_id = authenticate_node(&state, &headers).await?;
    if !lgw_capability_tests::valid_test_id(&test_id) {
        return Err(ApiError::not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query("SELECT * FROM capability_tests WHERE id = $1 FOR UPDATE")
        .bind(&test_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if row.try_get::<Option<String>, _>("node_id")?.as_deref() != Some(node_id.as_str()) {
        return Err(ApiError::not_found());
    }
    match row.try_get::<String, _>("state")?.as_str() {
        "completed" => return Ok(StatusCode::NO_CONTENT),
        "running" => {}
        _ => return Err(ApiError::not_found()),
    }
    let expires: Option<OffsetDateTime> = row.try_get("expires_at")?;
    if expires.is_none_or(|e| OffsetDateTime::now_utc() > e + state.tests.capability.late) {
        return Err(ApiError::not_found());
    }
    let asked: Vec<ProbeName> =
        serde_json::from_value(row.try_get("probes")?).map_err(|_| ApiError::internal())?;
    let checked = check(&body, &row.try_get::<String, _>("suite_version")?, &asked)?;
    let done = sqlx::query(
        "UPDATE capability_tests
         SET state = 'completed', completed_at = now(), results = $2, cost = $3,
             gateway_version = $4, node_snapshot_version = $5,
             upstream_model = COALESCE($6, upstream_model)
         WHERE id = $1 RETURNING *",
    )
    .bind(&test_id)
    .bind(Value::Array(checked.outcome.probes.clone()))
    .bind(&checked.cost)
    .bind(&checked.outcome.gateway_version)
    .bind(checked.outcome.snapshot_version)
    .bind(&checked.outcome.upstream_model)
    .fetch_one(&mut *tx)
    .await?;
    let tested_at: OffsetDateTime = done.try_get("completed_at")?;
    for p in &checked.probes {
        // A probe stopped by the node never reached the provider: the outcome before it
        // still says more about the deployment.
        if p.code.node_condition() {
            continue;
        }
        sqlx::query(
            "INSERT INTO observed_capabilities
                 (deployment_id, capability, organization_id, outcome, code, test_id, tested_at,
                  suite_version, upstream_model, provider_id, provider_family, provider_address)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
             ON CONFLICT (deployment_id, capability) DO UPDATE SET
                 outcome = EXCLUDED.outcome, code = EXCLUDED.code, test_id = EXCLUDED.test_id,
                 tested_at = EXCLUDED.tested_at, suite_version = EXCLUDED.suite_version,
                 upstream_model = EXCLUDED.upstream_model, provider_id = EXCLUDED.provider_id,
                 provider_family = EXCLUDED.provider_family,
                 provider_address = EXCLUDED.provider_address
             WHERE observed_capabilities.tested_at <= EXCLUDED.tested_at",
        )
        .bind(done.try_get::<String, _>("deployment_id")?)
        .bind(p.name.as_str())
        .bind(done.try_get::<String, _>("organization_id")?)
        .bind(json!(p.outcome).as_str().unwrap_or_default().to_string())
        .bind(json!(p.code).as_str().unwrap_or_default().to_string())
        .bind(&test_id)
        .bind(tested_at)
        .bind(done.try_get::<String, _>("suite_version")?)
        .bind(done.try_get::<String, _>("upstream_model")?)
        .bind(done.try_get::<String, _>("provider_id")?)
        .bind(done.try_get::<String, _>("provider_family")?)
        .bind(done.try_get::<Option<String>, _>("provider_address")?)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    tracing::info!(test = %test_id, node = %node_id, "capability test completed");
    // The node is free: the next test may go to it.
    state.tests.work.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

/// `CapabilityTest` of the Admin API. `tested_on` only for the installation admin, who
/// can list the nodes; `node_name` comes from `node_name` when the query selects it.
pub(crate) fn test_json(row: &PgRow, who: &Principal) -> ApiResult<Value> {
    let mut v = json!({
        "id": row.try_get::<String, _>("id")?,
        "organization_id": row.try_get::<String, _>("organization_id")?,
        "provider_id": row.try_get::<String, _>("provider_id")?,
        "deployment_id": row.try_get::<String, _>("deployment_id")?,
        "upstream_model": row.try_get::<String, _>("upstream_model")?,
        "suite_version": row.try_get::<String, _>("suite_version")?,
        "probes": row.try_get::<Value, _>("probes")?,
        "state": row.try_get::<String, _>("state")?,
        "created_at": ts(row.try_get("created_at")?),
        "created_by": row.try_get::<String, _>("created_by")?,
        "estimate": row.try_get::<Option<Value>, _>("estimate")?,
    });
    let optional = [
        ("started_at", ts_opt(row.try_get("started_at")?)),
        ("completed_at", ts_opt(row.try_get("completed_at")?)),
        ("expires_at", ts_opt(row.try_get("expires_at")?)),
        (
            "max_cost",
            row.try_get::<Option<Value>, _>("max_cost")?
                .unwrap_or(Value::Null),
        ),
        (
            "cost",
            row.try_get::<Option<Value>, _>("cost")?
                .unwrap_or(Value::Null),
        ),
        (
            "results",
            row.try_get::<Option<Value>, _>("results")?
                .unwrap_or(Value::Null),
        ),
        (
            "gateway_version",
            row.try_get::<Option<String>, _>("gateway_version")?
                .map_or(Value::Null, Value::String),
        ),
        (
            "snapshot_version",
            row.try_get::<Option<i64>, _>("node_snapshot_version")?
                .map_or(Value::Null, |n| json!(n)),
        ),
    ];
    for (key, value) in optional {
        if !value.is_null() {
            v[key] = value;
        }
    }
    let node: Option<String> = row.try_get("node_id")?;
    let started = row
        .try_get::<Option<OffsetDateTime>, _>("started_at")?
        .is_some();
    if who.installation_admin
        && let Some(node) = node.filter(|_| started)
    {
        v["tested_on"] = json!({"node_id": node});
        if let Ok(Some(name)) = row.try_get::<Option<String>, _>("node_name") {
            v["tested_on"]["node_name"] = json!(name);
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(probes: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"suite_version": "0.1", "gateway_version": "0.8.0",
            "snapshot_version": 3, "upstream_model": "qwen4:35b", "probes": probes}))
        .unwrap()
    }

    fn probe(name: &str, outcome: &str, code: &str, cost: Option<&str>) -> Value {
        let mut p = json!({"name": name, "outcome": outcome, "code": code,
                           "requests": 1, "duration_ms": 12});
        if let Some(amount) = cost {
            p["cost"] = json!({"amount": amount, "currency": "USD"});
        }
        p
    }

    fn pointer(e: ApiError) -> String {
        assert_eq!(e.code, "invalid_result");
        e.errors[0].0.clone()
    }

    #[test]
    fn a_result_has_every_probe_of_its_test_once_and_nothing_else() {
        let asked = [ProbeName::Tools, ProbeName::Vision];
        let ok = outcome(json!([
            probe("vision", "failed", "wrong_color", Some("0.0002")),
            probe("tools", "passed", "ok", Some("0.0011"))
        ]));
        let c = check(&ok, "0.1", &asked).unwrap();
        assert_eq!(c.cost, Some(json!({"amount": "0.0013", "currency": "USD"})));
        assert_eq!(c.probes.len(), 2);

        let missing = outcome(json!([probe("tools", "passed", "ok", None)]));
        assert_eq!(
            pointer(check(&missing, "0.1", &asked).err().unwrap()),
            "/probes"
        );
        let twice = outcome(json!([
            probe("tools", "passed", "ok", None),
            probe("tools", "passed", "ok", None)
        ]));
        assert_eq!(
            pointer(check(&twice, "0.1", &asked).err().unwrap()),
            "/probes"
        );
        let other = outcome(json!([
            probe("tools", "passed", "ok", None),
            probe("reasoning", "passed", "ok", None)
        ]));
        assert_eq!(
            pointer(check(&other, "0.1", &asked).err().unwrap()),
            "/probes"
        );
        // The schema binds codes and outcomes, and forbids anything else, like a text.
        let mut text = probe("tools", "passed", "ok", None);
        text["answer"] = json!("n = 7");
        let with_text = outcome(json!([text, probe("vision", "passed", "ok", None)]));
        assert_eq!(
            pointer(check(&with_text, "0.1", &asked).err().unwrap()),
            "/probes/0"
        );
        let liar = outcome(json!([
            probe("tools", "passed", "no_tool_call", None),
            probe("vision", "passed", "ok", None)
        ]));
        assert!(check(&liar, "0.1", &asked).is_err());
        assert_eq!(
            pointer(check(&ok, "0.2", &asked).err().unwrap()),
            "/suite_version"
        );
        let mut extra: Value = serde_json::from_slice(&ok).unwrap();
        extra["tested_from"] = json!("node_forged");
        let extra = serde_json::to_vec(&extra).unwrap();
        assert_eq!(pointer(check(&extra, "0.1", &asked).err().unwrap()), "");
        let mut euros = probe("vision", "failed", "wrong_color", Some("0.0002"));
        euros["cost"]["currency"] = json!("EUR");
        let mixed = outcome(json!([
            probe("tools", "passed", "ok", Some("0.0011")),
            euros
        ]));
        assert_eq!(
            pointer(check(&mixed, "0.1", &asked).err().unwrap()),
            "/probes/1/cost/currency"
        );
    }

    #[test]
    fn probes_not_run_carry_the_code_of_why() {
        let results = not_run(
            &[ProbeName::Tools, ProbeName::Vision],
            Code::NodeUnavailable,
        );
        assert_eq!(
            results,
            json!([
                {"name": "tools", "outcome": "inconclusive", "code": "node_unavailable",
                 "requests": 0, "duration_ms": 0},
                {"name": "vision", "outcome": "inconclusive", "code": "node_unavailable",
                 "requests": 0, "duration_ms": 0}
            ])
        );
        for r in results.as_array().unwrap() {
            assert!(result_schema().is_valid(r), "{r}");
        }
    }

    #[test]
    fn suite_versions() {
        assert!(valid_suite("0.1") && valid_suite("12.30"));
        for bad in ["", "1", "0.", ".1", "0.1.2", "a.b", "0.1 "] {
            assert!(!valid_suite(bad), "{bad:?}");
        }
        assert_eq!(suite_version(), "0.1");
    }
}
