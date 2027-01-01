//! Budgets and rate limits on the node (ADR-0024, ADR-0042).
//!
//! Without a counter store every check runs in memory: one node counts alone and is exact.
//! With a store the limits hold on the sum of the nodes:
//!
//! - **Requests and concurrent requests** are counted in the store at admission, with one
//!   atomic call that checks every limit of the key's chain first. A request in flight
//!   holds a lease per level with a limit of concurrent requests; the node writes its
//!   leases again every [`RENEW_EVERY`] seconds and removes them when the request ends, so
//!   the slots of a node that dies come back when its leases expire. If the store does not
//!   answer within [`ASK_TIMEOUT`] the node decides with its own counts and does not ask
//!   again for [`ASK_AGAIN_AFTER`] seconds.
//! - **Tokens** count in fixed windows (`window_seconds`) when the response ends. A
//!   background task pushes the node's counts every second and reads back the total of
//!   every node; between two syncs a node adds what it counted itself. The admission
//!   reads the total from the store when the node does not know it yet.
//! - **Budgets** add the spend of the period from the ledger (the baseline the control
//!   plane computes up to its `cutoff`) to what was spent after the cutoff: the node's own
//!   10-second buckets or, with a store, the buckets of every node. A request is refused
//!   with 429 once the spend reaches the budget; requests already admitted may overrun it.
//!   Every level records its spend, with or without a budget: a level without one keeps
//!   it for [`UNBUDGETED_KEEP`] seconds, so that a budget created now also counts what
//!   was spent after the `cutoff` of the ledger, before the budget existed.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use lgw_canonical::{CanonicalError, ErrorCategory, Usage};
use lgw_config::{
    ApiKey, Budget, BudgetPeriod, LimitLevel, LimitSet, OnExhausted, RateLimit, RateMetric,
    Snapshot, money,
};
use serde::Deserialize;
use time::OffsetDateTime;

use crate::counters::{Add, Check, CounterStore, LEASE_TTL_MS, Lease};

/// A level of a key's chain.
pub type Scope = (LimitLevel, String);

/// Size of the spend buckets, the same alignment as the control plane's cutoff.
const BUCKET: i64 = 10;
/// Spend buckets older than this are merged by hour, to bound memory while no baseline
/// arrives (control plane down or absent).
const MERGE_AFTER: i64 = 600;
const STORE_SPEND_TTL_10S: u64 = 2 * 86_400;
const STORE_SPEND_TTL_HOUR: u64 = 35 * 86_400;
/// How long a level without a budget keeps what this node spent: well past the minute the
/// ledger lags behind (`cutoff`) and a few baseline downloads, so that a budget created
/// now finds the spend that the ledger does not cover yet.
const UNBUDGETED_KEEP: i64 = 600;
/// Expiry in the store of the spend of a level without a budget: it only matters until
/// the ledger covers it, after the end of its hour.
const STORE_SPEND_TTL_UNBUDGETED: u64 = 2 * 3600;
/// How long a rate limit stays watched after its last request on this node.
const WATCH_FOR: i64 = 600;
/// How long an admission waits for the store before the node decides on its own.
const ASK_TIMEOUT: Duration = Duration::from_millis(100);
/// After a store that did not answer an admission, the node does not ask for this many
/// seconds: a slow store costs one wait, not one per request.
const ASK_AGAIN_AFTER: i64 = 5;
/// Seconds between two renewals of the leases of the requests in flight: a third of
/// their lifetime, so that two renewals may be lost.
const RENEW_EVERY: u64 = 5;
/// Leases written by one renewal call, to keep each script short on the store.
const RENEW_BATCH: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WinKey {
    scope: Scope,
    metric: RateMetric,
    window: u64,
    index: i64,
}

#[derive(Debug, Default)]
struct Win {
    /// Everything this node counted in the window.
    local: u64,
    /// Not yet pushed to the store.
    pending: u64,
    /// Being pushed right now.
    in_flight: u64,
    /// Total of every node after the last push.
    shared: Option<u64>,
}

#[derive(Debug, Default)]
struct Spend {
    /// Start → (width, amount) of what this node spent.
    buckets: BTreeMap<i64, (i64, money::Amount)>,
    pending: BTreeMap<i64, money::Amount>,
    in_flight: BTreeMap<i64, money::Amount>,
    /// (from, total of every node since `from`) after the last sync.
    shared: Option<(i64, money::Amount)>,
}

#[derive(Debug)]
struct Baseline {
    cutoff: i64,
    /// (scope, period) → (period start, amount).
    entries: HashMap<(Scope, BudgetPeriod), (i64, money::Amount)>,
}

#[derive(Debug, Default)]
struct Inner {
    windows: HashMap<WinKey, Win>,
    spend: HashMap<Scope, Spend>,
    concurrent: HashMap<Scope, u64>,
    baseline: Option<Baseline>,
    /// Budgets of the snapshot (and seen at admission), for the store sync.
    budgets: HashMap<Scope, BudgetPeriod>,
    /// Rate limits seen at admission and when: the sync reads their current window even
    /// before this node counts anything in it, so that a key this node served a minute
    /// ago starts from the total of every node.
    watched: HashMap<(Scope, RateMetric, u64), i64>,
    /// Leases of the requests in flight on this node, by sequence number, with the levels
    /// that limit concurrent requests. The store forgets a lease that is not written again.
    leases: HashMap<u64, Vec<Scope>>,
    /// Leases of finished requests, to remove from the store, and when they ended.
    released: Vec<(Instant, Lease)>,
}

/// The limiter of one node.
pub struct Limiter {
    inner: Mutex<Inner>,
    /// The counter store, once the node is connected to it.
    store: OnceLock<Arc<dyn CounterStore>>,
    /// The last sync with the store worked.
    store_ok: AtomicBool,
    /// Unix time before which admissions do not ask the store.
    ask_after: AtomicI64,
    /// Names the leases of this process: a restarted node inherits none.
    instance: String,
    lease_seq: AtomicU64,
    /// Wakes the background task when a lease is to be removed.
    wake: tokio::sync::Notify,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            store: OnceLock::new(),
            store_ok: AtomicBool::new(false),
            ask_after: AtomicI64::new(i64::MIN),
            instance: uuid::Uuid::new_v4().simple().to_string(),
            lease_seq: AtomicU64::new(0),
            wake: tokio::sync::Notify::new(),
        }
    }
}

fn at(unix: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(unix).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn level_name(level: LimitLevel) -> &'static str {
    match level {
        LimitLevel::Organization => "organization",
        LimitLevel::Project => "project",
        LimitLevel::Key => "key",
    }
}

fn level_it(level: LimitLevel) -> &'static str {
    match level {
        LimitLevel::Organization => "dell'organizzazione",
        LimitLevel::Project => "del progetto",
        LimitLevel::Key => "della chiave",
    }
}

fn metric_name(m: RateMetric) -> &'static str {
    match m {
        RateMetric::Requests => "requests",
        RateMetric::InputTokens => "input_tokens",
        RateMetric::OutputTokens => "output_tokens",
        RateMetric::TotalTokens => "total_tokens",
        RateMetric::ConcurrentRequests => "concurrent_requests",
        RateMetric::McpCalls => "mcp_calls",
    }
}

fn metric_it(m: RateMetric) -> &'static str {
    match m {
        RateMetric::Requests => "richieste",
        RateMetric::InputTokens => "token in ingresso",
        RateMetric::OutputTokens => "token in uscita",
        RateMetric::TotalTokens => "token",
        RateMetric::ConcurrentRequests => "richieste contemporanee",
        RateMetric::McpCalls => "chiamate MCP",
    }
}

fn period_it(p: BudgetPeriod) -> &'static str {
    match p {
        BudgetPeriod::Day => "giornaliero",
        BudgetPeriod::Week => "settimanale",
        BudgetPeriod::Month => "mensile",
    }
}

fn refused(category: ErrorCategory, retry_after: i64, message: String) -> CanonicalError {
    CanonicalError {
        category,
        retryable: false,
        retry_after: Some(u64::try_from(retry_after.max(1)).unwrap_or(1)),
        message,
        field: None,
        provider: None,
        code: None,
    }
}

fn chain(key: &ApiKey) -> [Scope; 3] {
    [
        (LimitLevel::Key, key.id.clone()),
        (LimitLevel::Project, key.project_id.clone()),
        (LimitLevel::Organization, key.organization_id.clone()),
    ]
}

/// Refuses when the budget of `scope` is spent and blocks; notes the budget for the store
/// sync and its currency in `spend`, the levels the admission records its cost on.
fn check_budget(
    inner: &mut Inner,
    scope: &Scope,
    b: &Budget,
    spend: &mut [(Scope, Option<String>)],
    now: i64,
    store_ok: bool,
) -> Result<(), CanonicalError> {
    inner.budgets.insert(scope.clone(), b.period);
    if let Some(e) = spend.iter_mut().find(|(s, _)| s == scope) {
        e.1 = Some(b.currency.clone());
    }
    let amount = money::parse(&b.amount).unwrap_or(0);
    let spent = inner.spent(scope, b.period, now, store_ok);
    if spent < amount {
        return Ok(());
    }
    match b.on_exhausted {
        OnExhausted::Block => {
            let end = b.period.end(at(now)).unix_timestamp();
            tracing::info!(level = level_name(scope.0), id = %scope.1, spent = %money::format(spent), budget = %b.amount, "budget exhausted: request refused");
            Err(refused(
                ErrorCategory::QuotaExceeded,
                end - now,
                format!(
                    "Budget {} {} esaurito ({} {}): torna disponibile con il prossimo periodo",
                    period_it(b.period),
                    level_it(scope.0),
                    b.amount,
                    b.currency
                ),
            ))
        }
        OnExhausted::AlertOnly => {
            tracing::warn!(level = level_name(scope.0), id = %scope.1, spent = %money::format(spent), budget = %b.amount, "budget exhausted (alert only)");
            Ok(())
        }
    }
}

fn floor(t: i64, step: i64) -> i64 {
    t - t.rem_euclid(step)
}

/// Width of a window in seconds, never zero.
fn width(window: u64) -> i64 {
    i64::try_from(window).unwrap_or(i64::MAX).max(1)
}

/// Key of a window in the store.
fn window_key(k: &WinKey) -> String {
    format!(
        "lgw:rl:{}:{}:{}:{}:{}",
        level_name(k.scope.0),
        k.scope.1,
        metric_name(k.metric),
        k.window,
        k.index
    )
}

/// Seconds a window lives in the store: past its end and the one after.
fn window_ttl(window: u64) -> u64 {
    window.saturating_mul(2).saturating_add(60)
}

/// Sorted set with the leases of the requests in flight on a level, in the store.
fn slots_key(scope: &Scope) -> String {
    format!("lgw:cc:{}:{}", level_name(scope.0), scope.1)
}

/// The 429 of a rate limit with no room left.
fn over(scope: &Scope, r: &RateLimit, now: i64) -> CanonicalError {
    if r.metric == RateMetric::ConcurrentRequests {
        return refused(
            ErrorCategory::RateLimited,
            1,
            format!(
                "Troppe richieste contemporanee: il limite {} è {}",
                level_it(scope.0),
                r.limit
            ),
        );
    }
    let w = width(r.window_seconds);
    let end = (now.div_euclid(w) + 1) * w;
    refused(
        ErrorCategory::RateLimited,
        end - now,
        format!(
            "Limite {} raggiunto: {} {} ogni {} secondi",
            level_it(scope.0),
            r.limit,
            metric_it(r.metric),
            r.window_seconds
        ),
    )
}

impl Win {
    fn count(&self, store_ok: bool) -> u64 {
        match (store_ok, self.shared) {
            (true, Some(s)) => s + self.in_flight + self.pending,
            _ => self.local,
        }
    }

    /// Takes a total read from the store. Inside a window the total only grows, so an
    /// older answer that arrives late never lowers what the node knows.
    fn learn(&mut self, total: u64) {
        self.shared = Some(self.shared.map_or(total, |s| s.max(total)));
    }
}

impl Spend {
    fn local_since(&self, from: i64) -> money::Amount {
        self.buckets
            .iter()
            .filter(|(start, (width, _))| *start + *width > from)
            .map(|(_, (_, a))| *a)
            .sum()
    }

    fn unsynced_since(&self, from: i64) -> money::Amount {
        self.pending
            .iter()
            .chain(self.in_flight.iter())
            .filter(|(b, _)| **b + BUCKET > from)
            .map(|(_, a)| *a)
            .sum()
    }

    /// Nothing left to count or to push.
    fn is_idle(&self) -> bool {
        self.buckets.is_empty() && self.pending.is_empty() && self.in_flight.is_empty()
    }

    /// Drops what the baseline covers and merges old buckets by hour.
    fn compact(&mut self, drop_before: i64, now: i64) {
        self.buckets
            .retain(|start, (width, _)| *start + *width > drop_before);
        let old: Vec<i64> = self
            .buckets
            .range(..now - MERGE_AFTER)
            .filter(|(_, (w, _))| *w == BUCKET)
            .map(|(s, _)| *s)
            .collect();
        for s in old {
            if let Some((_, a)) = self.buckets.remove(&s) {
                let hour = floor(s, 3600);
                let e = self.buckets.entry(hour).or_insert((3600, 0));
                e.0 = 3600;
                e.1 += a;
            }
        }
    }
}

impl Inner {
    /// Baseline amount and start of the time counted on top of it.
    fn base(&self, scope: &Scope, period: BudgetPeriod, now: i64) -> (money::Amount, i64) {
        let start = period.start(at(now)).unix_timestamp();
        match &self.baseline {
            Some(b) => {
                let amount = b
                    .entries
                    .get(&(scope.clone(), period))
                    .filter(|(s, _)| *s == start)
                    .map(|(_, a)| *a)
                    .unwrap_or(0);
                (amount, b.cutoff.max(start))
            }
            None => (0, start),
        }
    }

    fn spent(
        &self,
        scope: &Scope,
        period: BudgetPeriod,
        now: i64,
        store_ok: bool,
    ) -> money::Amount {
        let (base, from) = self.base(scope, period, now);
        let since = self.spend.get(scope).map_or(0, |s| match s.shared {
            Some((f, total)) if store_ok && f == from => total + s.unsynced_since(from),
            _ => s.local_since(from),
        });
        base + since
    }

    fn window(&mut self, scope: &Scope, metric: RateMetric, window: u64, now: i64) -> &mut Win {
        self.windows
            .entry(win_key(scope, metric, window, now))
            .or_default()
    }
}

fn win_key(scope: &Scope, metric: RateMetric, window: u64, now: i64) -> WinKey {
    WinKey {
        scope: scope.clone(),
        metric,
        window,
        index: now.div_euclid(width(window)),
    }
}

/// What an admission counts. Calls to MCP servers have a limit of their own and are in no
/// other (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counted {
    Inference,
    McpCall,
}

impl Counted {
    /// The rate limits it is checked against.
    fn limits(self, set: &LimitSet) -> impl Iterator<Item = &RateLimit> {
        let limits = set.rate_limits.iter();
        limits.filter(move |r| (r.metric == RateMetric::McpCalls) == (self == Self::McpCall))
    }
}

/// The rate limits of the chain as checks for the store, each with its level and limit.
/// Empty when there is nothing to ask: no request to count, no slot to take, and no window
/// of tokens whose total this node does not know yet.
fn to_ask(
    inner: &mut Inner,
    sets: &[(Scope, &LimitSet)],
    now: i64,
    what: Counted,
) -> Vec<(Check, Scope, RateLimit)> {
    let mut needed = false;
    let mut asked = Vec::new();
    for (scope, set) in sets {
        for r in what.limits(set) {
            let key = || window_key(&win_key(scope, r.metric, r.window_seconds, now));
            let check = match r.metric {
                RateMetric::ConcurrentRequests => {
                    needed = true;
                    Check::Concurrent {
                        key: slots_key(scope),
                        limit: r.limit,
                    }
                }
                RateMetric::Requests | RateMetric::McpCalls => {
                    needed = true;
                    Check::Requests {
                        key: key(),
                        limit: r.limit,
                        ttl: window_ttl(r.window_seconds),
                    }
                }
                _ => {
                    let known = inner
                        .window(scope, r.metric, r.window_seconds, now)
                        .shared
                        .is_some();
                    needed |= !known;
                    Check::Tokens {
                        key: key(),
                        limit: r.limit,
                    }
                }
            };
            asked.push((check, scope.clone(), r.clone()));
        }
    }
    if needed { asked } else { Vec::new() }
}

/// What a request was admitted with: it releases its concurrency slots when dropped and
/// adds its tokens and cost once it is recorded.
pub struct Admission {
    limiter: Arc<Limiter>,
    concurrent: Vec<Scope>,
    /// The lease that holds those slots in the store, when there is one.
    lease: Option<u64>,
    token_windows: Vec<(Scope, RateMetric, u64)>,
    /// Every level of the key's chain, with the currency of its budget if it has one.
    spend: Vec<(Scope, Option<String>)>,
    observed: AtomicBool,
}

impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admission")
            .field("concurrent", &self.concurrent)
            .field("spend", &self.spend)
            .finish_non_exhaustive()
    }
}

impl Admission {
    /// Adds the outcome of the request, once.
    pub fn observe(&self, usage: Option<&Usage>, cost: Option<(money::Amount, &str)>, now: i64) {
        if self.observed.swap(true, Ordering::AcqRel) {
            return;
        }
        let has_store = self.limiter.store.get().is_some();
        let mut inner = self.limiter.lock();
        if let Some(u) = usage {
            let input = u.input_tokens
                + u.cache_read_tokens.unwrap_or(0)
                + u.cache_write_tokens.unwrap_or(0);
            for (scope, metric, window) in &self.token_windows {
                let n = match metric {
                    RateMetric::InputTokens => input,
                    RateMetric::OutputTokens => u.output_tokens,
                    RateMetric::TotalTokens => input + u.output_tokens,
                    _ => continue,
                };
                let w = inner.window(scope, *metric, *window, now);
                w.local += n;
                if has_store {
                    w.pending += n;
                }
            }
        }
        if let Some((amount, currency)) = cost.filter(|(a, _)| *a > 0) {
            let bucket = floor(now, BUCKET);
            for (scope, budget_currency) in &self.spend {
                // A budget counts its own currency only. A level without a budget records
                // any: an organization prices and budgets in one currency (ADR-0023).
                if budget_currency.as_deref().is_some_and(|c| c != currency) {
                    continue;
                }
                let s = inner.spend.entry(scope.clone()).or_default();
                let e = s.buckets.entry(bucket).or_insert((BUCKET, 0));
                e.1 += amount;
                if has_store {
                    *s.pending.entry(bucket).or_default() += amount;
                }
                if budget_currency.is_none() {
                    // Bounded even when no baseline arrives to compact it.
                    s.buckets
                        .retain(|start, (width, _)| *start + *width > now - UNBUDGETED_KEEP);
                }
            }
        }
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if self.concurrent.is_empty() {
            return;
        }
        let mut inner = self.limiter.lock();
        for scope in &self.concurrent {
            if let Some(c) = inner.concurrent.get_mut(scope) {
                *c = c.saturating_sub(1);
            }
        }
        let Some(seq) = self.lease else {
            return;
        };
        // The slot is free for the other nodes as soon as the store drops the lease: the
        // background task does it at once, off the path of the response.
        inner.leases.remove(&seq);
        let lease = self.limiter.lease_name(seq);
        let ended = Instant::now();
        for scope in &self.concurrent {
            inner
                .released
                .push((ended, (slots_key(scope), lease.clone())));
        }
        drop(inner);
        self.limiter.wake.notify_one();
    }
}

/// The lease of an admission the store has not answered yet. If the call is abandoned
/// (the client went away) or fails after the store ran it, the lease would hold its slot
/// until it expires: dropping this removes it.
struct Asked<'a> {
    limiter: &'a Limiter,
    leases: Vec<Lease>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if self.leases.is_empty() {
            return;
        }
        let ended = Instant::now();
        self.limiter
            .lock()
            .released
            .extend(self.leases.drain(..).map(|l| (ended, l)));
        self.limiter.wake.notify_one();
    }
}

/// `GET /distribution/v1/spend` of the control plane.
#[derive(Debug, Deserialize)]
pub struct SpendDoc {
    pub cutoff: String,
    pub entries: Vec<SpendEntry>,
}

#[derive(Debug, Deserialize)]
pub struct SpendEntry {
    pub level: LimitLevel,
    pub id: String,
    pub period: BudgetPeriod,
    pub period_start: String,
    pub amount: String,
}

fn parse_ts(s: &str) -> Option<i64> {
    OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}

impl Limiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("limiter lock poisoned")
    }

    fn lease_name(&self, seq: u64) -> String {
        format!("{}:{seq}", self.instance)
    }

    fn next_lease(&self) -> u64 {
        self.lease_seq.fetch_add(1, Ordering::Relaxed)
    }

    /// The store, if admissions may ask it now: connected, answering the background sync
    /// and not just found silent by an admission.
    fn asking(&self, now: i64) -> Option<&Arc<dyn CounterStore>> {
        let store = self.store.get()?;
        (self.store_ok.load(Ordering::Relaxed) && now >= self.ask_after.load(Ordering::Relaxed))
            .then_some(store)
    }

    /// The store did not answer an admission: the node counts on its own for a while.
    fn silent(&self, now: i64, error: &str) {
        let before = self
            .ask_after
            .swap(now + ASK_AGAIN_AFTER, Ordering::Relaxed);
        if before <= now {
            tracing::warn!(
                error,
                "counter store did not answer an admission: limits counted on this node for {ASK_AGAIN_AFTER} seconds"
            );
        }
    }

    /// Checks the limits of every level of the key's chain and takes a request slot. The
    /// admission also records the spend of every level, even one without limits: a budget
    /// created later counts it (see [`UNBUDGETED_KEEP`]).
    ///
    /// With a counter store the requests and the concurrent requests are checked and
    /// counted there, on the sum of the nodes (ADR-0042): one call, bounded by
    /// [`ASK_TIMEOUT`]. A store that does not answer leaves the decision to this node.
    pub async fn admit(
        self: &Arc<Self>,
        snapshot: &Snapshot,
        key: &ApiKey,
        now: i64,
    ) -> Result<Arc<Admission>, CanonicalError> {
        self.count(snapshot, key, now, Counted::Inference).await
    }

    /// Checks the `mcp_calls` limits of the key's chain and counts a call to an MCP server.
    /// The store has its part as in [`Limiter::admit`]; the budgets do not look at calls.
    pub async fn admit_mcp_call(
        self: &Arc<Self>,
        snapshot: &Snapshot,
        key: &ApiKey,
        now: i64,
    ) -> Result<(), CanonicalError> {
        let counted = self.count(snapshot, key, now, Counted::McpCall).await;
        counted.map(|_| ())
    }

    async fn count(
        self: &Arc<Self>,
        snapshot: &Snapshot,
        key: &ApiKey,
        now: i64,
        what: Counted,
    ) -> Result<Arc<Admission>, CanonicalError> {
        let budgets = what == Counted::Inference;
        let spend = chain(key).into_iter().filter(|_| budgets);
        let mut admission = Admission {
            limiter: self.clone(),
            concurrent: Vec::new(),
            lease: None,
            token_windows: Vec::new(),
            spend: spend.map(|scope| (scope, None)).collect(),
            observed: AtomicBool::new(false),
        };
        let sets: Vec<(Scope, &LimitSet)> = chain(key)
            .into_iter()
            .filter_map(|scope| snapshot.limits(scope.0, &scope.1).map(|l| (scope, l)))
            .collect();
        if sets.is_empty() {
            return Ok(Arc::new(admission));
        }
        // What this node knows may be enough to refuse, and then the store is not asked:
        // a key that insists past its limit costs no call. Without a store to ask, what
        // the node knows is the whole decision.
        let (store, asked) = {
            let mut inner = self.lock();
            self.check(&mut inner, &sets, &mut admission.spend, now, what, budgets)?;
            let asked = self
                .asking(now)
                .map(|store| (store, to_ask(&mut inner, &sets, now, what)))
                .filter(|(_, asked)| !asked.is_empty());
            match asked {
                Some(a) => a,
                None => {
                    self.take(&mut inner, &sets, &mut admission, now, what, None);
                    return Ok(Arc::new(admission));
                }
            }
        };
        let checks: Vec<Check> = asked.iter().map(|a| a.0.clone()).collect();
        let seq = self.next_lease();
        let lease = self.lease_name(seq);
        let mut pending = Asked {
            limiter: self,
            leases: checks
                .iter()
                .filter_map(|c| match c {
                    Check::Concurrent { key, .. } => Some((key.clone(), lease.clone())),
                    _ => None,
                })
                .collect(),
        };
        let started = Instant::now();
        let verdict = match tokio::time::timeout(ASK_TIMEOUT, store.admit(&checks, &lease)).await {
            Ok(Ok(verdict)) => Some(verdict),
            Ok(Err(e)) => {
                self.silent(now, &e);
                None
            }
            Err(_) => {
                self.silent(now, "no answer in time");
                None
            }
        };
        let outcome = match &verdict {
            Some(v) if v.refused.is_some() => "refused",
            Some(_) => "admitted",
            None => "fallback",
        };
        crate::metrics::get().store_admission(started.elapsed(), outcome);
        let mut inner = self.lock();
        let Some(verdict) = verdict else {
            // The node decides with its own counts, as without a store. Other requests
            // may have been admitted meanwhile: check again. The lease asked for is
            // removed from the store, in case the call ran there.
            self.check(&mut inner, &sets, &mut admission.spend, now, what, false)?;
            self.take(&mut inner, &sets, &mut admission, now, what, None);
            return Ok(Arc::new(admission));
        };
        // Admitted: the lease now belongs to the admission. Refused: none was taken.
        pending.leases.clear();
        for ((_, scope, r), total) in asked.iter().zip(&verdict.totals) {
            if r.metric != RateMetric::ConcurrentRequests {
                inner
                    .window(scope, r.metric, r.window_seconds, now)
                    .learn(*total);
            }
        }
        if let Some((_, scope, r)) = verdict.refused.and_then(|i| asked.get(i)) {
            return Err(over(scope, r, now));
        }
        self.take(&mut inner, &sets, &mut admission, now, what, Some(seq));
        Ok(Arc::new(admission))
    }

    /// The budgets of a project and of its organization, for the requests of a capability
    /// test (docs/spec/capability-tests.md#dove-girano): they skip the admission and the
    /// rate limits, but a budget that blocks refuses them, and once recorded their cost
    /// counts on both levels like any other.
    pub fn admit_budgets(
        self: &Arc<Self>,
        snapshot: &Snapshot,
        organization_id: &str,
        project_id: &str,
        now: i64,
    ) -> Result<Arc<Admission>, CanonicalError> {
        let scopes = [
            (LimitLevel::Project, project_id.to_string()),
            (LimitLevel::Organization, organization_id.to_string()),
        ];
        let mut admission = Admission {
            limiter: self.clone(),
            concurrent: Vec::new(),
            lease: None,
            token_windows: Vec::new(),
            spend: scopes.iter().map(|s| (s.clone(), None)).collect(),
            observed: AtomicBool::new(false),
        };
        let store_ok = self.store_ok.load(Ordering::Relaxed);
        let mut inner = self.lock();
        for scope in &scopes {
            let budget = snapshot
                .limits(scope.0, &scope.1)
                .and_then(|l| l.budget.as_ref());
            if let Some(b) = budget {
                check_budget(&mut inner, scope, b, &mut admission.spend, now, store_ok)?;
            }
        }
        drop(inner);
        Ok(Arc::new(admission))
    }

    /// Refuses the request if what this node knows leaves no room: an exhausted budget, a
    /// window whose count reached its limit, as many requests of its own in flight as a
    /// limit of concurrent requests. Counts nothing: a refused request takes nothing.
    fn check(
        &self,
        inner: &mut Inner,
        sets: &[(Scope, &LimitSet)],
        spend: &mut [(Scope, Option<String>)],
        now: i64,
        what: Counted,
        budgets: bool,
    ) -> Result<(), CanonicalError> {
        let store_ok = self.store_ok.load(Ordering::Relaxed);
        for (scope, set) in sets {
            if let Some(b) = set.budget.as_ref().filter(|_| budgets) {
                check_budget(inner, scope, b, spend, now, store_ok)?;
            }
            for r in what.limits(set) {
                let full = if r.metric == RateMetric::ConcurrentRequests {
                    inner.concurrent.get(scope).copied().unwrap_or(0) >= r.limit
                } else {
                    inner
                        .watched
                        .insert((scope.clone(), r.metric, r.window_seconds), now);
                    let count = inner
                        .window(scope, r.metric, r.window_seconds, now)
                        .count(store_ok);
                    match r.metric {
                        RateMetric::Requests | RateMetric::McpCalls => count + 1 > r.limit,
                        _ => count >= r.limit,
                    }
                };
                if full {
                    return Err(over(scope, r, now));
                }
            }
        }
        Ok(())
    }

    /// Counts an admitted request on this node. `lease` is the lease the store gave it:
    /// the store then counted the request already, so the node does not push it again.
    /// Without one, a node with a store pushes its count at the next sync and names a
    /// lease of its own, written to the store at the next renewal.
    fn take(
        &self,
        inner: &mut Inner,
        sets: &[(Scope, &LimitSet)],
        admission: &mut Admission,
        now: i64,
        what: Counted,
        lease: Option<u64>,
    ) {
        let has_store = self.store.get().is_some();
        for (scope, set) in sets {
            for r in what.limits(set) {
                match r.metric {
                    RateMetric::ConcurrentRequests => {
                        *inner.concurrent.entry(scope.clone()).or_default() += 1;
                        admission.concurrent.push(scope.clone());
                    }
                    RateMetric::Requests | RateMetric::McpCalls => {
                        let w = inner.window(scope, r.metric, r.window_seconds, now);
                        w.local += 1;
                        if has_store && lease.is_none() {
                            w.pending += 1;
                        }
                    }
                    m => admission
                        .token_windows
                        .push((scope.clone(), m, r.window_seconds)),
                }
            }
        }
        if has_store && !admission.concurrent.is_empty() {
            let seq = lease.unwrap_or_else(|| self.next_lease());
            inner.leases.insert(seq, admission.concurrent.clone());
            admission.lease = Some(seq);
        }
    }

    /// Replaces the spend baseline with a newer one from the control plane.
    pub fn apply_baseline(&self, doc: &SpendDoc, now: i64) {
        let Some(cutoff) = parse_ts(&doc.cutoff) else {
            return;
        };
        let entries = doc
            .entries
            .iter()
            .filter_map(|e| {
                Some((
                    ((e.level, e.id.clone()), e.period),
                    (parse_ts(&e.period_start)?, money::parse(&e.amount)?),
                ))
            })
            .collect();
        let mut inner = self.lock();
        if inner.baseline.as_ref().is_some_and(|b| b.cutoff > cutoff) {
            return;
        }
        inner.baseline = Some(Baseline { cutoff, entries });
        Self::compact(&mut inner, now);
    }

    fn compact(inner: &mut Inner, now: i64) {
        let drop_before = match &inner.baseline {
            Some(b) => b.cutoff,
            None => BudgetPeriod::Week
                .start(at(now))
                .min(BudgetPeriod::Month.start(at(now)))
                .unix_timestamp(),
        };
        let keep_from = now - UNBUDGETED_KEEP;
        let Inner { spend, budgets, .. } = inner;
        for (scope, s) in spend.iter_mut() {
            let before = if budgets.contains_key(scope) {
                drop_before
            } else {
                drop_before.max(keep_from)
            };
            s.compact(before, now);
        }
        spend.retain(|scope, s| budgets.contains_key(scope) || !s.is_idle());
        // Windows older than the previous one cannot matter any more.
        inner.windows.retain(|k, w| {
            let width = i64::try_from(k.window).unwrap_or(i64::MAX).max(1);
            (k.index + 2) * width > now || w.pending > 0 || w.in_flight > 0
        });
    }

    /// Follows every budget of the snapshot, so that the sync reads the spend of every
    /// node for a budget before this node serves its first request.
    pub fn watch_budgets(&self, snapshot: &Snapshot) {
        let budgets: HashMap<Scope, BudgetPeriod> = snapshot
            .document
            .limits
            .iter()
            .filter_map(|l| {
                l.budget
                    .as_ref()
                    .map(|b| ((l.level, l.id.clone()), b.period))
            })
            .collect();
        self.lock().budgets = budgets;
    }

    /// True if a budget of the snapshot is missing from the baseline (a budget created
    /// after the last download): the baseline is then downloaded at once.
    pub fn baseline_misses(&self, snapshot: &Snapshot) -> bool {
        let inner = self.lock();
        let Some(b) = &inner.baseline else {
            return snapshot.document.limits.iter().any(|l| l.budget.is_some());
        };
        snapshot.document.limits.iter().any(|l| {
            l.budget.as_ref().is_some_and(|bu| {
                !b.entries
                    .contains_key(&((l.level, l.id.clone()), bu.period))
            })
        })
    }

    /// Starts using a counter store the node has just connected to: admissions ask it
    /// from now on.
    pub fn use_store(&self, store: Arc<dyn CounterStore>) {
        if self.store.set(store).is_ok() {
            self.store_ok.store(true, Ordering::Relaxed);
        }
    }

    /// Writes again the leases of the requests in flight on this node: each lives for
    /// [`LEASE_TTL_MS`] more, and one the store lost comes back.
    pub async fn renew(&self) {
        let Some(store) = self.store.get() else {
            return;
        };
        let leases: Vec<Lease> = self
            .lock()
            .leases
            .iter()
            .flat_map(|(seq, scopes)| {
                let lease = self.lease_name(*seq);
                scopes
                    .iter()
                    .map(move |scope| (slots_key(scope), lease.clone()))
            })
            .collect();
        for batch in leases.chunks(RENEW_BATCH) {
            if let Err(e) = store.renew(batch).await {
                tracing::debug!(error = %e, "leases not renewed");
                return;
            }
        }
    }

    /// Removes from the store the leases of the requests that ended. One the store did
    /// not take is tried again, until it would have expired by itself.
    pub async fn release(&self) {
        let Some(store) = self.store.get() else {
            return;
        };
        let ended = std::mem::take(&mut self.lock().released);
        if ended.is_empty() {
            return;
        }
        let leases: Vec<Lease> = ended.iter().map(|(_, lease)| lease.clone()).collect();
        if let Err(e) = store.release(&leases).await {
            tracing::debug!(error = %e, "leases not removed");
            let lifetime = Duration::from_millis(LEASE_TTL_MS);
            self.lock()
                .released
                .extend(ended.into_iter().filter(|(at, _)| at.elapsed() < lifetime));
        }
    }

    /// One exchange with the store: push what this node counted, read back the totals.
    pub async fn sync(&self, now: i64) {
        let Some(store) = self.store.get() else {
            return;
        };
        let mut adds: Vec<Add> = Vec::new();
        let mut win_keys: Vec<WinKey> = Vec::new();
        let mut reads: Vec<String> = Vec::new();
        let mut read_plan: Vec<(Scope, i64, usize)> = Vec::new();
        {
            let mut inner = self.lock();
            Self::compact(&mut inner, now);
            inner.watched.retain(|_, seen| *seen + WATCH_FOR > now);
            let watched: Vec<_> = inner.watched.keys().cloned().collect();
            for (scope, metric, window) in watched {
                inner.window(&scope, metric, window, now);
            }
            for (k, w) in inner.windows.iter_mut() {
                let width = i64::try_from(k.window).unwrap_or(i64::MAX).max(1);
                let current = k.index == now.div_euclid(width);
                if !current && w.pending == 0 {
                    continue;
                }
                w.in_flight += w.pending;
                w.pending = 0;
                adds.push((
                    window_key(k),
                    i64::try_from(w.in_flight).unwrap_or(i64::MAX),
                    window_ttl(k.window),
                ));
                win_keys.push(k.clone());
            }
            let Inner { spend, budgets, .. } = &mut *inner;
            for (scope, s) in spend.iter_mut() {
                let (ttl_10s, ttl_hour) = if budgets.contains_key(scope) {
                    (STORE_SPEND_TTL_10S, STORE_SPEND_TTL_HOUR)
                } else {
                    (STORE_SPEND_TTL_UNBUDGETED, STORE_SPEND_TTL_UNBUDGETED)
                };
                let pending = std::mem::take(&mut s.pending);
                for (b, amount) in pending {
                    *s.in_flight.entry(b).or_default() += amount;
                    let a = i64::try_from(amount).unwrap_or(i64::MAX);
                    let prefix = format!("lgw:spend:{}:{}", level_name(scope.0), scope.1);
                    adds.push((format!("{prefix}:s:{b}"), a, ttl_10s));
                    adds.push((format!("{prefix}:h:{}", floor(b, 3600)), a, ttl_hour));
                }
            }
            let budgets: Vec<(Scope, BudgetPeriod)> =
                inner.budgets.iter().map(|(s, p)| (s.clone(), *p)).collect();
            for (scope, period) in budgets {
                let (_, from) = inner.base(&scope, period, now);
                let prefix = format!("lgw:spend:{}:{}", level_name(scope.0), scope.1);
                let first_hour = floor(from + 3599, 3600);
                let before = reads.len();
                let mut b = floor(from, BUCKET);
                // A bucket that starts before `from` is left out: it was counted in the
                // baseline (`from` is aligned to 10 s, like the buckets).
                if b < from {
                    b += BUCKET;
                }
                while b < first_hour.min(now + BUCKET) {
                    reads.push(format!("{prefix}:s:{b}"));
                    b += BUCKET;
                }
                let mut h = first_hour;
                while h <= now {
                    reads.push(format!("{prefix}:h:{h}"));
                    h += 3600;
                }
                read_plan.push((scope, from, reads.len() - before));
            }
        }
        let result = async {
            let totals = store.add(&adds).await?;
            let values = store.get(&reads).await?;
            Ok::<_, String>((totals, values))
        }
        .await;
        let mut inner = self.lock();
        match result {
            Ok((totals, values)) => {
                for (k, total) in win_keys.iter().zip(&totals) {
                    if let Some(w) = inner.windows.get_mut(k) {
                        w.in_flight = 0;
                        w.learn(u64::try_from(*total).unwrap_or(0));
                    }
                }
                for s in inner.spend.values_mut() {
                    s.in_flight.clear();
                }
                let mut values = values.into_iter();
                for (scope, from, n) in read_plan {
                    let total: i128 = values.by_ref().take(n).map(i128::from).sum();
                    inner.spend.entry(scope).or_default().shared = Some((from, total));
                }
                if !self.store_ok.swap(true, Ordering::Relaxed) {
                    tracing::info!("counter store reachable: limits shared with the other nodes");
                }
            }
            Err(e) => {
                for k in &win_keys {
                    if let Some(w) = inner.windows.get_mut(k) {
                        w.pending += w.in_flight;
                        w.in_flight = 0;
                    }
                }
                for s in inner.spend.values_mut() {
                    let back = std::mem::take(&mut s.in_flight);
                    for (b, a) in back {
                        *s.pending.entry(b).or_default() += a;
                    }
                }
                if self.store_ok.swap(false, Ordering::Relaxed) || now % 60 == 0 {
                    tracing::warn!(error = %e, "counter store unreachable: limits counted on this node only");
                }
            }
        }
    }
}

/// The background exchanges with the counter store, forever: the sync every second, the
/// renewal of the leases every [`RENEW_EVERY`] seconds and as soon as the store is back,
/// the removal of a lease as soon as its request ends.
///
/// One task does all three, one at a time: a lease is never written again after it was
/// removed.
pub async fn run_store(state: Arc<crate::AppState>) {
    let limiter = state.limiter.clone();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut seconds: u64 = 0;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Some(rt) = state.current() {
                    limiter.watch_budgets(&rt.snapshot);
                }
                let was_ok = limiter.store_ok.load(Ordering::Relaxed);
                limiter.sync(crate::unix_now_i64()).await;
                let back = !was_ok && limiter.store_ok.load(Ordering::Relaxed);
                if back || seconds.is_multiple_of(RENEW_EVERY) {
                    limiter.renew().await;
                }
                seconds += 1;
                limiter.release().await;
            }
            () = limiter.wake.notified() => limiter.release().await,
        }
    }
}

/// How often the spend baseline is downloaded; sooner when a new budget appears.
const BASELINE_EVERY: Duration = Duration::from_secs(15);

/// Downloads the spend baseline, forever.
pub async fn run_baseline(state: Arc<crate::AppState>, url: String, token: String) {
    let limiter = state.limiter.clone();
    let clients = lgw_egress::outbound::OwnClient::new(|b| b.timeout(Duration::from_secs(10)))
        .expect("static client configuration");
    let mut failing = false;
    let mut last: Option<std::time::Instant> = None;
    loop {
        // A new budget triggers a download, at most every 3 seconds.
        let due = last.is_none_or(|t| t.elapsed() >= BASELINE_EVERY)
            || (!failing
                && last.is_some_and(|t| t.elapsed() >= Duration::from_secs(3))
                && state
                    .current()
                    .is_some_and(|rt| limiter.baseline_misses(&rt.snapshot)));
        if !due {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        last = Some(std::time::Instant::now());
        let result = async {
            let resp = clients
                .to(&url)
                .await
                .get(&url)
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status()));
            }
            resp.json::<SpendDoc>().await.map_err(|e| e.to_string())
        }
        .await;
        match result {
            Ok(doc) => {
                limiter.apply_baseline(&doc, crate::unix_now_i64());
                if failing {
                    tracing::info!("budget spend baseline downloaded again");
                }
                failing = false;
            }
            Err(e) => {
                if !failing {
                    tracing::warn!(error = %e, "cannot download the budget spend baseline: counting from the last one");
                }
                failing = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::counters::memory::Memory;

    fn snapshot(limits: serde_json::Value) -> Snapshot {
        let mut doc: serde_json::Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/snapshot/0.13/example.json"
        ))
        .unwrap();
        doc["limits"] = limits;
        Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap()
    }

    fn key(snap: &Snapshot) -> ApiKey {
        snap.document.keys[0].clone()
    }

    const NOW: i64 = 1_797_175_200; // 2026-12-13T15:20:00Z

    fn usage(input: u64, output: u64) -> Usage {
        Usage {
            input_tokens: input,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cache_write_ttl_seconds: None,
            output_tokens: output,
            reasoning_tokens: None,
            units: None,
            source: lgw_canonical::UsageSource::Provider,
        }
    }

    #[tokio::test]
    async fn calls_to_mcp_servers_have_a_limit_of_their_own() {
        let limit = |metric: &str, n: u64| serde_json::json!({"metric": metric, "limit": n, "window_seconds": 60});
        let snap = snapshot(serde_json::json!([
            {"level": "key", "id": "key_example0001", "organization_id": "org_default01",
             "rate_limits": [limit("requests", 1), limit("mcp_calls", 2)]},
            {"level": "project", "id": "prj_default01", "organization_id": "org_default01",
             "budget": {"amount": "0", "currency": "USD", "period": "day", "on_exhausted": "block", "alert_thresholds": []}},
        ]));
        let k = key(&snap);
        let alone = [Arc::new(Limiter::new())];
        let (n1, n2) = nodes(&Arc::new(Memory::default()));
        for limiters in [&alone[..], &[n1, n2][..]] {
            let mut turns = limiters.iter().cycle();
            for _ in 0..2 {
                // The budget is exhausted, and nobody looks at it.
                let limiter = turns.next().unwrap();
                limiter.admit_mcp_call(&snap, &k, NOW).await.unwrap();
            }
            let limiter = turns.next().unwrap();
            let e = limiter.admit_mcp_call(&snap, &k, NOW).await.unwrap_err();
            assert_eq!(e.category, ErrorCategory::RateLimited);
            assert!(e.message.contains("2 chiamate MCP"), "{}", e.message);
            assert!((1..=60).contains(&e.retry_after.unwrap()));
            let next = limiter.admit_mcp_call(&snap, &k, NOW + 60).await;
            assert!(next.is_ok());
        }
        let snap = snapshot(serde_json::json!([
            {"level": "key", "id": "key_example0001", "organization_id": "org_default01",
             "rate_limits": [limit("requests", 1), limit("mcp_calls", 1)]},
        ]));
        let limiter = Arc::new(Limiter::new());
        limiter.admit_mcp_call(&snap, &k, NOW).await.unwrap();
        assert!(limiter.admit(&snap, &k, NOW).await.is_ok());
        assert!(limiter.admit(&snap, &k, NOW).await.is_err());
    }

    /// Two nodes sharing one store.
    fn nodes(store: &Arc<Memory>) -> (Arc<Limiter>, Arc<Limiter>) {
        let (n1, n2) = (Arc::new(Limiter::new()), Arc::new(Limiter::new()));
        n1.use_store(store.clone());
        n2.use_store(store.clone());
        (n1, n2)
    }

    fn asked(store: &Memory) -> u64 {
        store.admissions.load(Ordering::Relaxed)
    }

    #[tokio::test]
    async fn requests_are_counted_per_window() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "requests", "limit": 2, "window_seconds": 60}]
        }]));
        let k = key(&snap);
        let l = Arc::new(Limiter::new());
        assert!(l.admit(&snap, &k, NOW).await.is_ok());
        assert!(l.admit(&snap, &k, NOW + 1).await.is_ok());
        let e = l.admit(&snap, &k, NOW + 2).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::RateLimited);
        assert_eq!(e.retry_after, Some(58));
        // A new window starts from zero.
        assert!(l.admit(&snap, &k, NOW + 60).await.is_ok());
    }

    #[tokio::test]
    async fn a_limit_on_mcp_calls_leaves_inference_alone() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "mcp_calls", "limit": 1, "window_seconds": 60}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (l, _) = nodes(&store);
        for i in 0..3 {
            let a = l.admit(&snap, &k, NOW + i).await.unwrap();
            a.observe(Some(&usage(700, 400)), None, NOW + i);
        }
        assert_eq!(asked(&store), 0, "nothing to ask the store");
    }

    #[tokio::test]
    async fn concurrency_is_released_when_the_request_ends() {
        let snap = snapshot(serde_json::json!([{
            "level": "project", "id": "prj_default01", "organization_id": "org_default01",
            "rate_limits": [{"metric": "concurrent_requests", "limit": 1, "window_seconds": 1}]
        }]));
        let k = key(&snap);
        let l = Arc::new(Limiter::new());
        let first = l.admit(&snap, &k, NOW).await.unwrap();
        assert!(l.admit(&snap, &k, NOW).await.is_err());
        drop(first);
        assert!(l.admit(&snap, &k, NOW).await.is_ok());
    }

    #[tokio::test]
    async fn tokens_count_after_the_response() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "total_tokens", "limit": 1000, "window_seconds": 60}]
        }]));
        let k = key(&snap);
        let l = Arc::new(Limiter::new());
        let a = l.admit(&snap, &k, NOW).await.unwrap();
        a.observe(Some(&usage(700, 400)), None, NOW + 1);
        a.observe(Some(&usage(700, 400)), None, NOW + 1); // counted once
        let e = l.admit(&snap, &k, NOW + 2).await.unwrap_err();
        assert!(e.message.contains("1000 token"), "{}", e.message);
    }

    #[tokio::test]
    async fn budget_adds_baseline_and_local_spend() {
        let snap = snapshot(serde_json::json!([{
            "level": "organization", "id": "org_default01", "organization_id": "org_default01",
            "budget": {"amount": "10", "currency": "USD", "period": "month"}
        }]));
        let k = key(&snap);
        let l = Arc::new(Limiter::new());
        // The ledger says 8 USD up to a minute ago.
        l.apply_baseline(
            &SpendDoc {
                cutoff: "2026-12-13T15:19:00Z".into(),
                entries: vec![SpendEntry {
                    level: LimitLevel::Organization,
                    id: "org_default01".into(),
                    period: BudgetPeriod::Month,
                    period_start: "2026-12-01T00:00:00Z".into(),
                    amount: "8".into(),
                }],
            },
            NOW,
        );
        let a = l.admit(&snap, &k, NOW).await.unwrap();
        a.observe(None, Some((money::parse("1.5").unwrap(), "USD")), NOW);
        assert!(l.admit(&snap, &k, NOW).await.is_ok());
        let b = l.admit(&snap, &k, NOW).await.unwrap();
        // Spend in another currency never counts.
        b.observe(None, Some((money::parse("5").unwrap(), "EUR")), NOW);
        assert!(l.admit(&snap, &k, NOW).await.is_ok());
        b.observe(None, None, NOW);
        let c = l.admit(&snap, &k, NOW).await.unwrap();
        c.observe(None, Some((money::parse("0.5").unwrap(), "USD")), NOW + 5);
        let e = l.admit(&snap, &k, NOW + 6).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::QuotaExceeded);
        // Until the next month: 2027-01-01T00:00:00Z.
        assert_eq!(e.retry_after, Some(1_798_761_600 - 1_797_175_206));
        // A newer baseline that already holds the local spend does not count it twice.
        l.apply_baseline(
            &SpendDoc {
                cutoff: "2026-12-13T15:20:10Z".into(),
                entries: vec![SpendEntry {
                    level: LimitLevel::Organization,
                    id: "org_default01".into(),
                    period: BudgetPeriod::Month,
                    period_start: "2026-12-01T00:00:00Z".into(),
                    amount: "9.5".into(),
                }],
            },
            NOW + 70,
        );
        assert!(l.admit(&snap, &k, NOW + 71).await.is_ok());
    }

    #[tokio::test]
    async fn requests_hold_on_the_sum_of_the_nodes_from_the_first_request() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "requests", "limit": 3, "window_seconds": 60}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        // No sync at all: every admission asks the store.
        n1.admit(&snap, &k, NOW).await.unwrap();
        n1.admit(&snap, &k, NOW).await.unwrap();
        // The first request of the key on node 2 already sees the two of node 1.
        n2.admit(&snap, &k, NOW).await.unwrap();
        let e = n2.admit(&snap, &k, NOW).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::RateLimited, "{}", e.message);
        let e = n1.admit(&snap, &k, NOW + 1).await.unwrap_err();
        assert_eq!(e.retry_after, Some(59));
        // The store counted each admitted request once, and no refused one.
        assert_eq!(
            store.value(&format!(
                "lgw:rl:key:key_example0001:requests:60:{}",
                NOW / 60
            )),
            3
        );
        n1.sync(NOW + 1).await;
        assert_eq!(
            store.value(&format!(
                "lgw:rl:key:key_example0001:requests:60:{}",
                NOW / 60
            )),
            3,
            "the sync does not push again what the store counted"
        );
        // Once a node knows the window is full it refuses without asking.
        let before = asked(&store);
        assert!(n1.admit(&snap, &k, NOW + 2).await.is_err());
        assert!(n2.admit(&snap, &k, NOW + 2).await.is_err());
        assert_eq!(asked(&store), before);
        // The next window asks again.
        assert!(n2.admit(&snap, &k, NOW + 60).await.is_ok());
    }

    #[tokio::test]
    async fn tokens_counted_by_another_node_hold_from_the_first_request() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "total_tokens", "limit": 1000, "window_seconds": 60}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        n2.admit(&snap, &k, NOW)
            .await
            .unwrap()
            .observe(Some(&usage(700, 400)), None, NOW);
        n2.sync(NOW).await;
        // Node 1 has never seen the key: it reads the total at admission.
        let e = n1.admit(&snap, &k, NOW + 1).await.unwrap_err();
        assert!(e.message.contains("1000 token"), "{}", e.message);
        // A window whose total the node knows is not asked again.
        let before = asked(&store);
        assert!(n1.admit(&snap, &k, NOW + 1).await.is_err());
        assert_eq!(asked(&store), before);
    }

    #[tokio::test]
    async fn concurrent_requests_hold_on_the_sum_of_the_nodes() {
        let snap = snapshot(serde_json::json!([{
            "level": "project", "id": "prj_default01", "organization_id": "org_default01",
            "rate_limits": [{"metric": "concurrent_requests", "limit": 2, "window_seconds": 1}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        let a = n1.admit(&snap, &k, NOW).await.unwrap();
        let _b = n2.admit(&snap, &k, NOW).await.unwrap();
        let e = n2.admit(&snap, &k, NOW).await.unwrap_err();
        assert!(e.message.contains("contemporanee"), "{}", e.message);
        assert!(n1.admit(&snap, &k, NOW).await.is_err());
        // The end of a request frees its slot for every node once the lease is removed.
        drop(a);
        assert_eq!(n1.lock().released.len(), 1);
        n1.release().await;
        assert_eq!(store.value("lgw:cc:project:prj_default01"), 1);
        assert!(n2.admit(&snap, &k, NOW).await.is_ok());
    }

    #[tokio::test]
    async fn the_slots_of_a_dead_node_come_back_when_its_leases_expire() {
        let snap = snapshot(serde_json::json!([{
            "level": "organization", "id": "org_default01", "organization_id": "org_default01",
            "rate_limits": [{"metric": "concurrent_requests", "limit": 3, "window_seconds": 1}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        // Node 1 takes two slots and dies: nobody renews or removes its leases.
        let dead = [
            n1.admit(&snap, &k, NOW).await.unwrap(),
            n1.admit(&snap, &k, NOW).await.unwrap(),
        ];
        let alive = n2.admit(&snap, &k, NOW).await.unwrap();
        assert!(n2.admit(&snap, &k, NOW).await.is_err());
        // Node 2 renews its lease within its lifetime; those of node 1 run out.
        let ttl = store.lease_ttl_ms;
        store.now_ms.store(ttl * 2 / 3, Ordering::Relaxed);
        n2.renew().await;
        store.now_ms.store(ttl + 1, Ordering::Relaxed);
        let one = n2.admit(&snap, &k, NOW + 16).await.unwrap();
        let two = n2.admit(&snap, &k, NOW + 16).await.unwrap();
        assert!(
            n2.admit(&snap, &k, NOW + 16).await.is_err(),
            "the renewed lease still holds its slot"
        );
        drop((dead, alive, one, two));
    }

    #[tokio::test]
    async fn a_store_that_lost_its_leases_gets_them_back_at_the_renewal() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "concurrent_requests", "limit": 1, "window_seconds": 1}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        let held = n1.admit(&snap, &k, NOW).await.unwrap();
        store.flush();
        n1.renew().await;
        assert!(n2.admit(&snap, &k, NOW).await.is_err());
        drop(held);
    }

    #[tokio::test]
    async fn a_silent_store_leaves_the_decision_to_the_node() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [
                {"metric": "requests", "limit": 2, "window_seconds": 60},
                {"metric": "concurrent_requests", "limit": 5, "window_seconds": 1}
            ]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, _) = nodes(&store);
        store.hang.store(true, Ordering::Relaxed);
        let started = Instant::now();
        let first = n1.admit(&snap, &k, NOW).await.unwrap();
        assert!(started.elapsed() >= ASK_TIMEOUT);
        assert!(started.elapsed() < ASK_TIMEOUT * 5);
        // The lease asked for is removed in case the store ran the call; the request
        // holds one of its own, written at the next renewal.
        assert_eq!(n1.lock().released.len(), 1);
        assert_eq!(n1.lock().leases.len(), 1);
        // For a while the node does not ask and counts on its own.
        let _second = n1.admit(&snap, &k, NOW + 1).await.unwrap();
        assert!(n1.admit(&snap, &k, NOW + 1).await.is_err());
        assert_eq!(asked(&store), 1);
        // The store answers again: what the node counted reaches it at the next sync.
        store.hang.store(false, Ordering::Relaxed);
        n1.sync(NOW + 2).await;
        n1.renew().await;
        n1.release().await;
        assert_eq!(
            store.value(&format!(
                "lgw:rl:key:key_example0001:requests:60:{}",
                NOW / 60
            )),
            2
        );
        assert_eq!(store.value("lgw:cc:key:key_example0001"), 2);
        drop(first);
        n1.release().await;
        assert_eq!(store.value("lgw:cc:key:key_example0001"), 1);
        // The window is full and the node knows it: refused without asking.
        assert!(n1.admit(&snap, &k, NOW + 7).await.is_err());
        assert_eq!(asked(&store), 1);
        // Past the pause, a request with room to check asks the store again.
        assert!(n1.admit(&snap, &k, NOW + 60).await.is_ok());
        assert_eq!(asked(&store), 2);
    }

    #[tokio::test]
    async fn an_abandoned_admission_gives_its_lease_back() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "concurrent_requests", "limit": 1, "window_seconds": 1}]
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, _) = nodes(&store);
        store.hang.store(true, Ordering::Relaxed);
        // The client goes away while the node waits for the store.
        let gone = tokio::time::timeout(Duration::from_millis(10), n1.admit(&snap, &k, NOW)).await;
        assert!(gone.is_err());
        assert_eq!(n1.lock().released.len(), 1);
        assert!(n1.lock().leases.is_empty());
    }

    #[tokio::test]
    async fn budgets_are_shared_and_a_store_down_leaves_each_node_its_own_counts() {
        let snap = snapshot(serde_json::json!([{
            "level": "key", "id": "key_example0001", "organization_id": "org_default01",
            "rate_limits": [{"metric": "requests", "limit": 3, "window_seconds": 60}],
            "budget": {"amount": "1", "currency": "USD", "period": "day"}
        }]));
        let k = key(&snap);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        for _ in 0..2 {
            n1.admit(&snap, &k, NOW).await.unwrap();
        }
        let a = n2.admit(&snap, &k, NOW).await.unwrap();
        a.observe(None, Some((money::parse("1").unwrap(), "USD")), NOW);
        n2.sync(NOW).await;
        n1.sync(NOW).await;
        // The budget spent on the other node.
        let e = n1.admit(&snap, &k, NOW + 1).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::QuotaExceeded, "{}", e.message);
        // With the store down a node falls back to its own counts.
        store.down.store(true, Ordering::Relaxed);
        n1.sync(NOW + 2).await;
        assert!(
            n1.admit(&snap, &k, NOW + 3).await.is_ok(),
            "n1 counted two requests itself"
        );
        let e = n1.admit(&snap, &k, NOW + 3).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::RateLimited, "{}", e.message);
        assert!(
            n2.admit(&snap, &k, NOW + 3).await.is_err(),
            "n2 spent the budget itself"
        );
    }

    #[test]
    fn old_buckets_merge_by_hour() {
        let mut s = Spend::default();
        for i in 0..100 {
            s.buckets.insert(NOW + i * BUCKET, (BUCKET, 1));
        }
        s.compact(0, NOW + 100 * BUCKET + MERGE_AFTER + 3600);
        assert!(s.buckets.len() <= 2, "{:?}", s.buckets.len());
        assert_eq!(s.local_since(0), 100);
    }
    fn baseline(
        cutoff: &str,
        level: LimitLevel,
        id: &str,
        period: BudgetPeriod,
        start: &str,
        amount: &str,
    ) -> SpendDoc {
        SpendDoc {
            cutoff: cutoff.into(),
            entries: vec![SpendEntry {
                level,
                id: id.into(),
                period,
                period_start: start.into(),
                amount: amount.into(),
            }],
        }
    }

    #[tokio::test]
    async fn a_new_budget_counts_the_spend_from_before_it_existed() {
        // The key spends 1.5 USD while no level has limits...
        let free = snapshot(serde_json::json!([]));
        let k = key(&free);
        let l = Arc::new(Limiter::new());
        let a = l.admit(&free, &k, NOW).await.unwrap();
        a.observe(None, Some((money::parse("1.5").unwrap(), "USD")), NOW);
        // ...then the project gets a 2 USD budget. The ledger knows 1 USD up to a minute
        // ago: the 1.5 USD after its cutoff are only on this node.
        let budgeted = snapshot(serde_json::json!([{
            "level": "project", "id": "prj_default01", "organization_id": "org_default01",
            "budget": {"amount": "2", "currency": "USD", "period": "month"}
        }]));
        l.apply_baseline(
            &baseline(
                "2026-12-13T15:19:00Z",
                LimitLevel::Project,
                "prj_default01",
                BudgetPeriod::Month,
                "2026-12-01T00:00:00Z",
                "1",
            ),
            NOW + 20,
        );
        let e = l.admit(&budgeted, &k, NOW + 20).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::QuotaExceeded, "{}", e.message);
    }

    #[tokio::test]
    async fn a_new_budget_counts_what_other_nodes_spent_before_it_existed() {
        let free = snapshot(serde_json::json!([]));
        let k = key(&free);
        let store = Arc::new(Memory::default());
        let (n1, n2) = nodes(&store);
        // Node 2 spends 1.5 USD with no budget anywhere and pushes it to the store.
        n2.admit(&free, &k, NOW).await.unwrap().observe(
            None,
            Some((money::parse("1.5").unwrap(), "USD")),
            NOW,
        );
        n2.sync(NOW).await;
        // A 2 USD daily budget appears; node 1 has spent nothing itself.
        let budgeted = snapshot(serde_json::json!([{
            "level": "project", "id": "prj_default01", "organization_id": "org_default01",
            "budget": {"amount": "2", "currency": "USD", "period": "day"}
        }]));
        n1.watch_budgets(&budgeted);
        n1.apply_baseline(
            &baseline(
                "2026-12-13T15:19:00Z",
                LimitLevel::Project,
                "prj_default01",
                BudgetPeriod::Day,
                "2026-12-13T00:00:00Z",
                "1",
            ),
            NOW + 1,
        );
        n1.sync(NOW + 1).await;
        let e = n1.admit(&budgeted, &k, NOW + 2).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::QuotaExceeded, "{}", e.message);
    }

    #[tokio::test]
    async fn spend_without_a_budget_is_forgotten_after_a_while() {
        let free = snapshot(serde_json::json!([]));
        let k = key(&free);
        let l = Arc::new(Limiter::new());
        l.admit(&free, &k, NOW).await.unwrap().observe(
            None,
            Some((money::parse("1").unwrap(), "USD")),
            NOW,
        );
        assert_eq!(l.lock().spend.len(), 3, "key, project, organization");
        l.apply_baseline(
            &SpendDoc {
                cutoff: "2026-12-13T15:20:00Z".into(),
                entries: vec![],
            },
            NOW + UNBUDGETED_KEEP + BUCKET,
        );
        assert!(l.lock().spend.is_empty());
    }
}
