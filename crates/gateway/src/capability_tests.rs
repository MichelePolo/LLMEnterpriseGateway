//! Capability tests for the control plane (ADR-0056, docs/spec/capability-tests.md). They
//! arrive on the long poll of the connection tests when the node declares the suite it
//! knows (`capability_suite`). The node runs the probes of a test in order, one request at a
//! time, on a deployment of its snapshot, through the adapter a request would take: the
//! translated route, without routing, fallback, access policies or constraints. Every
//! request writes a usage event and counts in the budgets; the node hands back outcomes,
//! codes and numbers, never the text of an answer.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use lgw_adapter_common::never_connected;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, ClientContext, ContentBlock, Dialect, ErrorCategory,
    StopReason, StreamEvent, Usage, UsageSource, Warning,
};
use lgw_capability_tests::{
    Code, Color, Observation, Outcome, Probe, ProbeName, ProbeRequest, Seen, Suite, UnitPrice,
    Verdict,
};
use lgw_config::money::{self, Amount};
use lgw_spi::{EventStream, RouteRequest};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::time::Instant;

use crate::AppState;
use crate::limits::Admission;
use crate::metering::{Attempt, Status, UsageRecord};
use crate::pipeline::{category_name, simple};
use crate::receipt::Warnings;
use crate::runtime::{NOT_CONFIGURED, Runtime, Target};

/// How long a node with an older snapshot waits for the one the test needs.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(30);
/// How often it looks again meanwhile.
const SNAPSHOT_POLL: Duration = Duration::from_millis(250);
/// After `expires_at` the control plane still accepts the result for this long.
pub const LATE_RESULT: Duration = Duration::from_secs(60);
/// Events, and bytes of events, of one stream past which the node stops reading it: far
/// more than the output limits of the suite allow, so only a provider that misbehaves gets
/// there. The node keeps the events of a probe's stream to judge them, unlike the request
/// path, which passes them on: without these bounds a provider could fill its memory.
const MAX_STREAM_EVENTS: usize = 20_000;
const MAX_STREAM_BYTES: usize = 1 << 20;

/// `CapabilityTestJob` of distribution.yaml.
#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub id: String,
    pub organization_id: String,
    pub project_id: String,
    pub user_id: String,
    pub deployment_id: String,
    pub snapshot_version: u64,
    pub suite_version: String,
    pub probes: Vec<ProbeName>,
    #[serde(default)]
    pub colors: Vec<Color>,
    #[serde(default)]
    pub max_cost: Option<Money>,
    pub expires_at: String,
}

/// An amount in a currency, as the contracts write it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub amount: String,
    pub currency: String,
}

/// `CapabilityTestOutcome` of distribution.yaml.
#[derive(Debug, Serialize)]
pub struct TestOutcome {
    pub suite_version: String,
    pub gateway_version: &'static str,
    pub snapshot_version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_model: Option<String>,
    pub probes: Vec<ProbeResult>,
}

/// `ProbeResult` of distribution.yaml (`spec/schemas/capability-tests/0.1/result.schema.json`).
#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub name: ProbeName,
    pub outcome: Outcome,
    pub code: Code,
    pub requests: u32,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<UsageSum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<Money>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub request_ids: Vec<String>,
}

/// The usage of the requests of a probe, added up.
#[derive(Debug, Default, Serialize)]
pub struct UsageSum {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

impl ProbeResult {
    /// A probe the node did not start, for `code`.
    fn not_run(name: ProbeName, code: Code) -> Self {
        let (outcome, code) = code.verdict();
        ProbeResult {
            name,
            outcome,
            code,
            requests: 0,
            duration_ms: 0,
            warnings: None,
            usage: None,
            cost: None,
            request_ids: Vec::new(),
        }
    }
}

impl Job {
    /// Whether the job is what the contract says and this node can run it: an id fit for
    /// a URL path, the suite of this node, distinct probes, and two colors exactly when
    /// `vision` is there (a missing color would fail the probe, not the node).
    pub fn check(&self) -> Result<(), &'static str> {
        if !lgw_capability_tests::valid_test_id(&self.id) {
            return Err("malformed id");
        }
        if self.suite_version != Suite::get().version() {
            return Err("a suite this node does not know");
        }
        let mut seen = self.probes.clone();
        seen.sort();
        seen.dedup();
        if self.probes.is_empty() || seen.len() != self.probes.len() {
            return Err("no probes, or the same probe twice");
        }
        let vision = self.probes.contains(&ProbeName::Vision);
        if vision != (self.colors.len() == 2) {
            return Err("colors that do not go with the probes");
        }
        Ok(())
    }

    /// When the control plane stops waiting; a date that does not parse is past.
    fn expiry(&self) -> OffsetDateTime {
        OffsetDateTime::parse(&self.expires_at, &Rfc3339).unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }

    /// The same moment on the clock of this process, and the one up to which the result
    /// is still accepted.
    pub fn deadlines(&self) -> (Instant, Instant) {
        let left = self.expiry() - OffsetDateTime::now_utc();
        let left = Duration::try_from(left).unwrap_or(Duration::ZERO);
        let expires = Instant::now() + left;
        (expires, expires + LATE_RESULT)
    }

    fn all(&self, code: Code) -> Vec<ProbeResult> {
        self.probes
            .iter()
            .map(|p| ProbeResult::not_run(*p, code))
            .collect()
    }
}

/// Runs a checked job on the snapshot in use and returns what to hand back. `None` only
/// for a node without a snapshot, which never asks for capability tests.
pub async fn run(state: &AppState, job: &Job) -> Option<TestOutcome> {
    let (deadline, _) = job.deadlines();
    let outcome = |rt: &Runtime, upstream: Option<String>, probes| TestOutcome {
        suite_version: job.suite_version.clone(),
        gateway_version: env!("CARGO_PKG_VERSION"),
        snapshot_version: rt.snapshot.version(),
        upstream_model: upstream,
        probes,
    };
    if Instant::now() >= deadline {
        let rt = state.current()?;
        tracing::warn!(test = %job.id, "capability test already expired by this node's clock: not run");
        return Some(outcome(&rt, None, job.all(Code::Expired)));
    }
    let rt = match fresh_snapshot(state, job.snapshot_version, deadline).await {
        Ok(rt) => rt,
        Err(rt) => {
            let rt = rt?;
            tracing::warn!(test = %job.id, wanted = job.snapshot_version, have = rt.snapshot.version(), "capability test needs a newer snapshot");
            return Some(outcome(&rt, None, job.all(Code::SnapshotBehind)));
        }
    };
    let deployment = rt
        .snapshot
        .deployment(&job.deployment_id)
        .filter(|d| d.organization_id == job.organization_id);
    let Some(deployment) = deployment else {
        return Some(outcome(&rt, None, job.all(Code::DeploymentMissing)));
    };
    let upstream = Some(deployment.upstream_model.clone());
    let Some(target) = rt.target(&job.deployment_id) else {
        // No adapter for the provider on this node (a Bifrost provider without Bifrost).
        return Some(outcome(&rt, upstream, job.all(Code::ProviderError)));
    };
    tracing::info!(test = %job.id, deployment = %job.deployment_id, probes = job.probes.len(), "running a capability test for the control plane");
    let mut runner = Runner::new(state, &rt, job, target, deadline);
    let mut probes = Vec::with_capacity(job.probes.len());
    for name in &job.probes {
        let result = if runner.capped {
            ProbeResult::not_run(*name, Code::CostCap)
        } else if runner.expired() {
            ProbeResult::not_run(*name, Code::Expired)
        } else {
            runner.probe(Suite::get().probe(*name)).await
        };
        probes.push(result);
    }
    Some(outcome(&rt, upstream, probes))
}

/// The snapshot in use once it is at least `version`, waiting up to [`SNAPSHOT_WAIT`];
/// `Err` with the one in use when it does not arrive.
async fn fresh_snapshot(
    state: &AppState,
    version: u64,
    deadline: Instant,
) -> Result<Arc<Runtime>, Option<Arc<Runtime>>> {
    let until = (Instant::now() + SNAPSHOT_WAIT).min(deadline);
    loop {
        let rt = state.current();
        match rt {
            Some(rt) if rt.snapshot.version() >= version => return Ok(rt),
            _ if Instant::now() >= until => return Err(rt),
            _ => tokio::time::sleep(SNAPSHOT_POLL).await,
        }
    }
}

/// What a probe gathers from its requests.
#[derive(Default)]
struct Gathered {
    verdicts: Vec<Verdict>,
    requests: u32,
    warnings: Warnings,
    usage: Option<UsageSum>,
    cost: Option<(Amount, String)>,
    request_ids: Vec<String>,
}

/// One test on one deployment: the spending so far and whether the cap stopped it.
struct Runner<'a> {
    state: &'a AppState,
    rt: &'a Runtime,
    job: &'a Job,
    target: Target,
    price: Option<UnitPrice>,
    max_cost: Option<Amount>,
    deadline: Instant,
    spent: Amount,
    capped: bool,
}

impl<'a> Runner<'a> {
    fn new(
        state: &'a AppState,
        rt: &'a Runtime,
        job: &'a Job,
        target: Target,
        deadline: Instant,
    ) -> Self {
        // A price in another currency than the confirmed amount cannot be checked against
        // it: like no price, the cap then stops every request.
        let price = target
            .price
            .as_ref()
            .filter(|p| {
                job.max_cost
                    .as_ref()
                    .is_none_or(|m| m.currency == p.currency)
            })
            .and_then(UnitPrice::of);
        let max_cost = job
            .max_cost
            .as_ref()
            .map(|m| money::parse(&m.amount).unwrap_or(0));
        Runner {
            state,
            rt,
            job,
            target,
            price,
            max_cost,
            deadline,
            spent: 0,
            capped: false,
        }
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// Runs the requests of `probe` in order, and stops at the first that fails or that a
    /// condition of the node stops: the outcome cannot get better, and more would cost.
    async fn probe(&mut self, probe: &Probe) -> ProbeResult {
        let started = Instant::now();
        let mut g = Gathered::default();
        for index in 0..probe.requests.len() {
            let observation = self.request(probe, index, &mut g).await;
            let color = probe.color(index, &self.job.colors);
            let verdict = lgw_capability_tests::evaluate_one(probe, &observation, color);
            g.verdicts.push(verdict);
            if observation.node.is_some() || verdict.0 == Outcome::Failed {
                break;
            }
        }
        let (outcome, code) =
            lgw_capability_tests::worst(&g.verdicts).unwrap_or(Code::ProviderError.verdict());
        ProbeResult {
            name: probe.name,
            outcome,
            code,
            requests: g.requests,
            duration_ms: started.elapsed().as_millis() as u64,
            warnings: (!g.warnings.is_empty()).then(|| g.warnings.to_json()),
            usage: g.usage,
            cost: g.cost.map(|(amount, currency)| Money {
                amount: money::format(amount),
                currency,
            }),
            request_ids: g.request_ids,
        }
    }

    /// Request `index` of `probe`: built from the suite, stopped before sending when the
    /// translation drops the feature, sent again once without temperature when the
    /// provider refuses it.
    async fn request(&mut self, probe: &Probe, index: usize, g: &mut Gathered) -> Observation {
        let node = |code| Observation {
            node: Some(code),
            ..Observation::default()
        };
        if self.expired() {
            return node(Code::Expired);
        }
        let mut req = match probe.request(
            index,
            &self.job.colors,
            new_request_id(),
            self.target.deployment.upstream_model.clone(),
            self.client(),
        ) {
            Ok(r) => r,
            Err(e) => {
                // The suite compiled in follows the canonical model: its own tests check it.
                tracing::error!(probe = probe.name.as_str(), error = %e, "capability probe request does not build");
                return Observation {
                    seen: Some(Seen::Error(simple(
                        ErrorCategory::Internal,
                        "probe request",
                        None,
                    ))),
                    ..Observation::default()
                };
            }
        };
        let request_warnings = self
            .target
            .request_warnings(RouteRequest::Chat(&req))
            .unwrap_or_default();
        g.warnings.extend(&request_warnings);
        if request_warnings
            .iter()
            .any(|w| lgw_capability_tests::is_feature(w, &probe.feature_fields))
        {
            // No call and no cost: the gateway would drop the feature anyway.
            return Observation {
                request_warnings,
                ..Observation::default()
            };
        }
        let mut seen = match self.send(probe, index, &req, &request_warnings, g).await {
            Ok(seen) => seen,
            Err(code) => return node(code),
        };
        let temperature = req.generation.as_ref().and_then(|g| g.temperature);
        if temperature.is_some() && rejected(&seen) {
            if let Some(gen_params) = req.generation.as_mut() {
                gen_params.temperature = None;
            }
            req.id = new_request_id();
            seen = match self.send(probe, index, &req, &request_warnings, g).await {
                Ok(seen) => seen,
                Err(code) => return node(code),
            };
        }
        Observation {
            node: None,
            request_warnings,
            seen: Some(seen),
        }
    }

    /// The client of the test's requests: the dialect of the translated route and the key
    /// id of the test, which matches no key.
    fn client(&self) -> ClientContext {
        ClientContext {
            dialect: Dialect::ChatCompletions,
            api_key_id: lgw_capability_tests::api_key_id(&self.job.id),
            tenant: None,
            user_agent: None,
            session_hint: None,
            forwardable_headers: None,
            metadata: None,
            constraints: None,
            unknown_fields: None,
        }
    }

    /// One call to the provider, after the budgets and the cap; records its usage event.
    /// `Err` is a condition of the node that stopped it.
    async fn send(
        &mut self,
        probe: &Probe,
        index: usize,
        req: &CanonicalRequest,
        request_warnings: &[Warning],
        g: &mut Gathered,
    ) -> Result<Seen, Code> {
        let admission = self
            .state
            .limiter
            .admit_budgets(
                &self.rt.snapshot,
                &self.job.organization_id,
                &self.job.project_id,
                crate::unix_now_i64(),
            )
            .map_err(|_| Code::BudgetExceeded)?;
        if let Some(max) = self.max_cost
            && !lgw_capability_tests::allowed(probe, index, self.price.as_ref(), self.spent, max)
        {
            self.capped = true;
            return Err(Code::CostCap);
        }
        let started = Instant::now();
        let call = async {
            let (adapter, d) = (&self.target.adapter, &self.target.deployment);
            if req.stream {
                match adapter.stream(d, req.clone()).await {
                    Ok(events) => Seen::Stream(collect(events).await),
                    Err(e) => Seen::Error(e),
                }
            } else {
                match adapter.complete(d, req.clone()).await {
                    Ok(r) => Seen::Response(Box::new(r)),
                    Err(e) => Seen::Error(e),
                }
            }
        };
        let seen = tokio::time::timeout_at(self.deadline, call).await.ok();
        self.record(
            (probe, index),
            req,
            seen.as_ref(),
            request_warnings,
            started,
            admission,
            g,
        );
        seen.ok_or(Code::Expired)
    }

    /// The usage event of one call, and what the probe and the cap add up from it.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        (probe, index): (&Probe, usize),
        req: &CanonicalRequest,
        seen: Option<&Seen>,
        request_warnings: &[Warning],
        started: Instant,
        admission: Arc<Admission>,
        g: &mut Gathered,
    ) {
        let s = Summary::of(seen, &probe.requests[index]);
        let t = &self.target;
        let mut warnings: Warnings = request_warnings.iter().collect();
        warnings.extend(&s.warnings);
        g.warnings.merge(&warnings);
        let mut record = UsageRecord {
            request_id: req.id.clone(),
            config_version: self.rt.snapshot.version(),
            organization_id: self.job.organization_id.clone(),
            project_id: self.job.project_id.clone(),
            api_key_id: lgw_capability_tests::api_key_id(&self.job.id),
            user_id: Some(self.job.user_id.clone()),
            model: t.deployment.upstream_model.clone(),
            deployment: Some((
                t.deployment.id.clone(),
                t.provider_family.as_str().into(),
                t.deployment.upstream_model.clone(),
            )),
            dialect: Dialect::ChatCompletions,
            stream: req.stream,
            translated: false,
            usage: s.usage.clone(),
            status: if s.error.is_none() {
                Status::Success
            } else {
                Status::Error
            },
            stop_reason: s.stop,
            error_category: s.error.clone(),
            http_status: None,
            attempts: vec![Attempt {
                trace_id: None,
                deployment_id: t.deployment.id.clone(),
                error_category: s.error.clone(),
                provider: crate::metrics::provider_name(t.provider_family),
                upstream_model: t.deployment.upstream_model.clone(),
                duration: s.error.as_ref().map(|_| started.elapsed()),
                local: t.local,
            }],
            time_to_first_token_ms: None,
            duration_ms: started.elapsed().as_millis() as u64,
            price: t.price.clone(),
            admission: Some(admission),
            capture: None,
            denied_by: Vec::new(),
            logical_model: None,
            attempt_started: Some(started.into_std()),
            first_chunk: None,
            constraints: None,
            warnings,
            receipt: None,
            guardrails: Default::default(),
            response_rules: None,
            capability_test: Some((self.job.id.clone(), probe.name.as_str())),
        };
        let cost = record
            .cost_amount()
            .map(|(amount, currency)| (amount, currency.to_string()));
        self.state.metering.record(&mut record);
        g.requests += 1;
        g.request_ids.push(req.id.clone());
        if let Some(u) = &s.usage {
            let sum = g.usage.get_or_insert_with(UsageSum::default);
            sum.input_tokens += u.input_tokens;
            sum.output_tokens += u.output_tokens;
            if let Some(r) = u.reasoning_tokens {
                *sum.reasoning_tokens.get_or_insert(0) += r;
            }
        }
        // A call the provider may have charged without saying how much counts its worst
        // case for the cap: the cap must not open wider because a stream broke off.
        let worst = match (&self.price, s.unknown_usage) {
            (Some(price), true) => lgw_capability_tests::ceiling(probe, index, price),
            _ => 0,
        };
        let event_cost = cost.as_ref().map_or(0, |(amount, _)| *amount);
        self.spent += event_cost.max(worst);
        if let Some((amount, currency)) = cost {
            match &mut g.cost {
                Some((total, _)) => *total += amount,
                None => g.cost = Some((amount, currency)),
            }
        }
    }
}

fn new_request_id() -> String {
    format!("req_{}", uuid::Uuid::now_v7().simple())
}

/// Whether the provider refused the request itself (`invalid_request`), before or as the
/// first thing of a stream: the temperature may be what it refuses.
fn rejected(seen: &Seen) -> bool {
    let invalid = |e: &CanonicalError| e.category == ErrorCategory::InvalidRequest;
    match seen {
        Seen::Error(e) => invalid(e),
        Seen::Stream(events) => events
            .iter()
            .find(|e| {
                !matches!(
                    e,
                    StreamEvent::ResponseStart { .. } | StreamEvent::Keepalive
                )
            })
            .is_some_and(|e| matches!(e, StreamEvent::Error { error } if invalid(error))),
        Seen::Response(_) => false,
    }
}

/// The events of a stream up to its end, an error, [`MAX_STREAM_EVENTS`] or
/// [`MAX_STREAM_BYTES`] of events: a stream cut short has no `response_end`, and the probe
/// says `stream_interrupted`.
async fn collect(mut events: EventStream) -> Vec<StreamEvent> {
    let mut out = Vec::new();
    let mut bytes = 0;
    while let Some(item) = events.next().await {
        let ev = item.unwrap_or_else(|error| StreamEvent::Error { error });
        let end = matches!(
            ev,
            StreamEvent::ResponseEnd { .. } | StreamEvent::Error { .. }
        );
        bytes += event_len(&ev);
        out.push(ev);
        if end || out.len() >= MAX_STREAM_EVENTS || bytes > MAX_STREAM_BYTES {
            break;
        }
    }
    out
}

/// Counts the bytes written to it.
struct Count(usize);

impl std::io::Write for Count {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The bytes of an event, serialized: every string the provider put in it, whatever the
/// variant, now or in a later version of the canonical model.
fn event_len(ev: &StreamEvent) -> usize {
    let mut count = Count(0);
    let _ = serde_json::to_writer(&mut count, ev);
    count.0
}

/// The output characters of the first choice of an answer, for an estimate.
fn answer_chars(r: &lgw_canonical::CanonicalResponse) -> usize {
    let blocks = r.choices.first().map_or(&[][..], |c| &c.output.content[..]);
    blocks
        .iter()
        .map(|b| match b {
            ContentBlock::Text { text, .. } => text.len(),
            ContentBlock::ToolUse { input, .. } => input.raw.len(),
            ContentBlock::Reasoning { text, .. } => text.as_ref().map_or(0, String::len),
            _ => 0,
        })
        .sum()
}

/// Whether the provider may have charged a call that ended with `e`. Not when it answered
/// with an error status (but 408 and 504, which a proxy in front of it may send while the
/// model runs), nor when the call never left: no connection, refused by the egress rules,
/// no credential on this node, or a request the translation refused. Anything else (a
/// timeout, a broken connection, an answer the gateway could not read) may have been.
fn maybe_charged(e: &CanonicalError) -> bool {
    match e.provider.as_deref() {
        // The status decides first: the code of an answer comes from the provider's body.
        Some(p) => match p.http_status {
            Some(status) => status == 408 || status == 504,
            None => !p
                .code
                .as_deref()
                .is_some_and(|code| code == NOT_CONFIGURED || never_connected(code)),
        },
        None => !matches!(
            e.category,
            ErrorCategory::InvalidRequest | ErrorCategory::UnsupportedFeature
        ),
    }
}

/// The output characters of a stream so far, for an estimate (as the request path does).
fn output_chars(events: &[StreamEvent]) -> usize {
    events
        .iter()
        .map(|e| match e {
            StreamEvent::TextDelta { text, .. } | StreamEvent::ReasoningDelta { text, .. } => {
                text.len()
            }
            StreamEvent::ToolInputDelta { raw, .. } => raw.len(),
            _ => 0,
        })
        .sum()
}

/// What the usage event of a call says.
struct Summary {
    usage: Option<Usage>,
    stop: Option<StopReason>,
    error: Option<String>,
    warnings: Vec<Warning>,
    /// The provider may have charged the call without saying how much: cut by the deadline
    /// or by a timeout, or a stream that broke off after it started. The usage, if any, is
    /// an estimate.
    unknown_usage: bool,
}

/// Usage the provider did not report: the input the suite estimates for the request and
/// the output received so far, about four characters per token, at most the output limit
/// of the request.
fn estimate(request: &ProbeRequest, output_chars: usize) -> Usage {
    let usage = crate::metering::estimated_usage(0, output_chars);
    Usage {
        input_tokens: request.input_tokens_estimate,
        output_tokens: usage.output_tokens.min(request.max_output_tokens()),
        ..usage
    }
}

impl Summary {
    /// `None` is a call the test's deadline cut short; `request` is the one of the suite.
    fn of(seen: Option<&Seen>, request: &ProbeRequest) -> Summary {
        let mut s = Summary {
            usage: None,
            stop: None,
            error: None,
            warnings: Vec::new(),
            unknown_usage: false,
        };
        match seen {
            None => {
                s.error = Some(category_name(ErrorCategory::Timeout));
                s.usage = Some(estimate(request, 0));
                s.unknown_usage = true;
            }
            Some(Seen::Error(e)) => {
                s.error = Some(category_name(e.category));
                // The cap counts the worst case; the event has no usage, as on the request
                // path: the ledger does not get a cost that may not exist.
                s.unknown_usage = maybe_charged(e);
            }
            Some(Seen::Response(r)) => {
                s.usage = Some(r.usage.clone());
                s.stop = r.choices.first().map(|c| c.stop_reason);
                s.warnings = r.warnings.clone().unwrap_or_default();
                if r.usage.source == UsageSource::Estimated {
                    // The provider answered and said nothing of its usage.
                    s.unknown_usage = true;
                    s.usage = Some(estimate(request, answer_chars(r)));
                }
            }
            Some(Seen::Stream(events)) => {
                let mut ended = false;
                for e in events {
                    match e {
                        StreamEvent::Usage { usage } => s.usage = Some(usage.clone()),
                        StreamEvent::ChoiceEnd {
                            choice,
                            stop_reason,
                        } if choice.unwrap_or(0) == 0 => s.stop = Some(*stop_reason),
                        StreamEvent::ResponseEnd { usage, warnings } => {
                            s.usage = Some(usage.clone());
                            s.warnings = warnings.clone().unwrap_or_default();
                            ended = true;
                            if usage.source == UsageSource::Estimated {
                                s.unknown_usage = true;
                                s.usage = Some(estimate(request, output_chars(events)));
                            }
                        }
                        StreamEvent::Error { error } => {
                            s.error = Some(category_name(error.category));
                        }
                        _ => {}
                    }
                }
                if !ended && s.error.is_none() {
                    // As a client of the translated route would see it.
                    s.error = Some(category_name(ErrorCategory::ProviderError));
                }
                // Refused before any output (the temperature, say): nothing generated. An
                // error the provider may have charged, like a timeout, is not a refusal.
                let refused = events
                    .iter()
                    .find(|e| {
                        !matches!(
                            e,
                            StreamEvent::ResponseStart { .. } | StreamEvent::Keepalive
                        )
                    })
                    .is_some_and(
                        |e| matches!(e, StreamEvent::Error { error } if !maybe_charged(error)),
                    );
                if !ended && !refused {
                    s.unknown_usage = true;
                    if s.usage.is_none() {
                        s.usage = Some(estimate(request, output_chars(events)));
                    }
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use lgw_adapter_common::{CONNECT_ERROR, PROXY_REFUSED, PROXY_UNREACHABLE};
    use lgw_adapter_common::{egress_denied, provider_error};
    use lgw_canonical::ProviderFamily;
    use serde_json::json;

    use super::*;

    fn job(probes: &[&str], colors: &[&str]) -> Job {
        serde_json::from_value(json!({
            "kind": "capability", "id": "ctest_0123456789abcdef",
            "organization_id": "org_default01", "project_id": "prj_default01",
            "user_id": "usr_admin0001", "deployment_id": "dep_ollamanimble",
            "snapshot_version": 1, "suite_version": "0.1", "probes": probes,
            "colors": colors, "expires_at": "2026-12-25T10:15:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn only_jobs_of_the_contract_run() {
        assert!(job(&["tools"], &[]).check().is_ok());
        assert!(job(&["vision", "tools"], &["red", "red"]).check().is_ok());
        let mut bad = job(&["tools"], &[]);
        bad.id = "ctest_../../x".into();
        assert!(bad.check().is_err());
        let mut other_suite = job(&["tools"], &[]);
        other_suite.suite_version = "0.2".into();
        assert!(other_suite.check().is_err());
        assert!(job(&["tools", "tools"], &[]).check().is_err());
        assert!(job(&[], &[]).check().is_err());
        assert!(job(&["vision"], &[]).check().is_err());
        assert!(job(&["tools"], &["red", "blue"]).check().is_err());
    }

    #[test]
    fn a_refused_temperature_is_an_invalid_request() {
        let invalid = simple(ErrorCategory::InvalidRequest, "temperature", None);
        assert!(rejected(&Seen::Error(invalid.clone())));
        assert!(!rejected(&Seen::Error(simple(
            ErrorCategory::RateLimited,
            "slow down",
            None
        ))));
        let start = StreamEvent::ResponseStart {
            id: "r".into(),
            model: "m".into(),
            deployment: None,
        };
        assert!(rejected(&Seen::Stream(vec![
            start.clone(),
            StreamEvent::Error { error: invalid }
        ])));
        assert!(!rejected(&Seen::Stream(vec![start])));
    }

    #[test]
    fn a_call_charged_without_saying_how_much_counts_its_worst_case() {
        let request = &Suite::get().probe(ProbeName::StreamingTools).requests[0];
        let start = StreamEvent::ResponseStart {
            id: "r".into(),
            model: "m".into(),
            deployment: None,
        };
        let text = |t: &str| StreamEvent::TextDelta {
            choice: None,
            index: 0,
            text: t.into(),
        };
        let error = |c| StreamEvent::Error {
            error: simple(c, "x", None),
        };
        // Cut by the deadline: the input of the suite, no output.
        let cut = Summary::of(None, request);
        assert!(cut.unknown_usage);
        assert_eq!(cut.usage.as_ref().map(|u| u.input_tokens), Some(300));
        // A stream that broke off: the output received, at most the output limit.
        let long = "x".repeat(40_000);
        let broken = Summary::of(
            Some(&Seen::Stream(vec![start.clone(), text(&long)])),
            request,
        );
        assert!(broken.unknown_usage);
        let u = broken.usage.unwrap();
        assert_eq!(
            (u.output_tokens, u.source),
            (1024, lgw_canonical::UsageSource::Estimated)
        );
        // A stream that ended without a usage: the estimate, and the worst case.
        let ended = Summary::of(
            Some(&Seen::Stream(vec![
                start.clone(),
                text(&"x".repeat(400)),
                StreamEvent::ResponseEnd {
                    usage: crate::metering::estimated_usage(0, 0),
                    warnings: None,
                },
            ])),
            request,
        );
        assert!(ended.unknown_usage && ended.error.is_none());
        let u = ended.usage.unwrap();
        assert_eq!((u.input_tokens, u.output_tokens), (300, 100));
        // Refused before any output: nothing generated. A timeout may have been.
        let refused = Seen::Stream(vec![start.clone(), error(ErrorCategory::InvalidRequest)]);
        assert!(!Summary::of(Some(&refused), request).unknown_usage);
        let idle = Seen::Stream(vec![start, error(ErrorCategory::Timeout)]);
        assert!(Summary::of(Some(&idle), request).unknown_usage);
        // An error answer is not charged, a timeout may be; neither has a usage.
        let answer = Seen::Error(provider_error(429, b"{}", None, ProviderFamily::Openai));
        let a = Summary::of(Some(&answer), request);
        assert!(!a.unknown_usage && a.usage.is_none());
        let timeout = Seen::Error(detail(ErrorCategory::Timeout, None, None));
        let t = Summary::of(Some(&timeout), request);
        assert!(t.unknown_usage && t.usage.is_none());
        // An answer without usage: the estimate of the suite, and the worst case.
        let response: lgw_canonical::CanonicalResponse = serde_json::from_value(json!({
            "id": "r", "model": "m",
            "choices": [{"index": 0, "stop_reason": "end_turn", "output": {
                "role": "assistant", "content": [{"type": "text", "text": "x".repeat(400)}]
            }}],
            "usage": {"input_tokens": 0, "output_tokens": 0, "source": "estimated"}
        }))
        .unwrap();
        let r = Summary::of(Some(&Seen::Response(Box::new(response))), request);
        assert!(r.unknown_usage);
        let u = r.usage.unwrap();
        assert_eq!((u.input_tokens, u.output_tokens), (300, 100));
    }

    /// An error as the adapters write it.
    fn detail(category: ErrorCategory, status: Option<u16>, code: Option<&str>) -> CanonicalError {
        let mut e = simple(category, "x", None);
        e.provider = Some(Box::new(lgw_canonical::ProviderErrorDetail {
            family: Some(ProviderFamily::Openai),
            http_status: status,
            code: code.map(str::to_string),
            body: None,
        }));
        e
    }

    #[test]
    fn only_a_call_that_never_reached_the_provider_or_got_an_error_answer_is_free() {
        let family = ProviderFamily::Openai;
        // Answers with an error status: not charged, but the timeouts of a proxy.
        for status in [400, 401, 429, 500, 503] {
            assert!(
                !maybe_charged(&provider_error(status, b"{}", None, family)),
                "{status}"
            );
        }
        for status in [408, 504] {
            assert!(
                maybe_charged(&provider_error(status, b"{}", None, family)),
                "{status}"
            );
        }
        // The code of an answer is the provider's: it does not make a timeout free.
        let body = br#"{"error":{"code":"connect_error"}}"#;
        assert!(maybe_charged(&provider_error(504, body, None, family)));
        // Calls that never left.
        assert!(!maybe_charged(&egress_denied("10.0.0.1", family)));
        for code in [
            CONNECT_ERROR,
            NOT_CONFIGURED,
            PROXY_UNREACHABLE,
            PROXY_REFUSED,
        ] {
            let e = detail(ErrorCategory::ProviderError, None, Some(code));
            assert!(!maybe_charged(&e), "{code}");
        }
        assert!(!maybe_charged(&simple(
            ErrorCategory::InvalidRequest,
            "x",
            None
        )));
        assert!(!maybe_charged(&simple(
            ErrorCategory::UnsupportedFeature,
            "x",
            None
        )));
        // Everything else may have been charged: a timeout, a broken connection, an answer
        // the gateway could not read, a stream that ended early.
        assert!(maybe_charged(&detail(ErrorCategory::Timeout, None, None)));
        assert!(maybe_charged(&detail(
            ErrorCategory::ProviderError,
            None,
            None
        )));
        assert!(maybe_charged(&simple(
            ErrorCategory::ProviderError,
            "x",
            None
        )));
    }

    #[test]
    fn an_unparsable_expiry_is_past() {
        let mut j = job(&["tools"], &[]);
        j.expires_at = "tomorrow".into();
        let (expires, late) = j.deadlines();
        assert!(expires <= Instant::now());
        assert_eq!(late - expires, LATE_RESULT);
    }
}
