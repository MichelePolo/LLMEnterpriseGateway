//! Budgets and rate limits on organization, project and key (ADR-0024).
//!
//! Every level counts on its own: a request needs room in the limits of its key, of its
//! project and of its organization. A child level may not ask for more than its parent
//! (same budget period, or same rate-limit metric and window); a parent may go below its
//! children, and then the parent's limit is the one that bites.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use lgw_config::{BudgetPeriod, LimitLevel, OnExhausted, RateMetric, money};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use crate::api::orgs::currency_of;
use crate::api::pricing::valid_decimal;
use crate::api::{guardrails, logging};
use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::config_document::field_changes;
use crate::error::{ApiError, ApiResult};
use crate::http::{change_reason, check_if_match, parse_body, resource, ts};
use crate::spend::{self, level_str};
use crate::state::AppState;

const MAX_RATE_LIMITS: usize = 20;
const MAX_WINDOW: u64 = 31 * 86_400;
const MAX_LIMIT: u64 = 1_000_000_000_000;

/// `Money` of the Admin API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Money {
    pub amount: String,
    pub currency: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetInput {
    amount: Money,
    period: BudgetPeriod,
    #[serde(default)]
    on_exhausted: OnExhausted,
    #[serde(default = "default_thresholds")]
    alert_thresholds: Vec<u8>,
}

fn default_thresholds() -> Vec<u8> {
    vec![80, 100]
}

/// `RateLimit` of the Admin API, the same shape stored and written in the snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub metric: RateMetric,
    pub limit: u64,
    pub window_seconds: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LimitsInput {
    #[serde(default)]
    budget: Option<BudgetInput>,
    #[serde(default)]
    rate_limits: Vec<RateLimit>,
}

/// A budget as stored: without currency, which is always the organization's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoredBudget {
    pub amount: String,
    pub period: BudgetPeriod,
    #[serde(default)]
    pub on_exhausted: OnExhausted,
    #[serde(default)]
    pub alert_thresholds: Vec<u8>,
}

/// Limits of one level as stored in `limit_sets`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stored {
    pub budget: Option<StoredBudget>,
    pub rate_limits: Vec<RateLimit>,
}

impl Stored {
    fn is_empty(&self) -> bool {
        self.budget.is_none() && self.rate_limits.is_empty()
    }

    /// The Admin API `Limits` object.
    pub fn to_json(&self, currency: &str) -> Value {
        json!({
            "budget": self.budget.as_ref().map(|b| budget_json(b, currency)),
            "rate_limits": self.rate_limits,
        })
    }
}

fn budget_json(b: &StoredBudget, currency: &str) -> Value {
    json!({
        "amount": {"amount": b.amount, "currency": currency},
        "period": b.period,
        "on_exhausted": b.on_exhausted,
        "alert_thresholds": b.alert_thresholds,
    })
}

/// A level of the chain, checked to exist in the organization.
#[derive(Debug, Clone)]
pub(crate) struct Scope {
    pub level: LimitLevel,
    pub id: String,
    pub org: String,
    pub project: Option<String>,
}

impl Scope {
    /// The project and the key of this level, as the tables of the settings keep them.
    pub fn owners(&self) -> (Option<String>, Option<String>) {
        match self.level {
            LimitLevel::Organization => (None, None),
            LimitLevel::Project => (Some(self.id.clone()), None),
            LimitLevel::Key => (self.project.clone(), Some(self.id.clone())),
        }
    }

    /// What the audit event of a setting says: on a key, the fields that changed, because
    /// keys are not in the content of the versions (ADR-0066).
    pub fn key_details(&self, before: &Value, after: &Value) -> Option<Value> {
        (self.level == LimitLevel::Key).then(|| json!({"changes": field_changes(before, after)}))
    }

    /// This level and the ones above it, nearest first.
    pub fn chain(&self) -> Vec<(LimitLevel, String)> {
        let mut out = vec![(self.level, self.id.clone())];
        if self.level == LimitLevel::Key
            && let Some(p) = &self.project
        {
            out.push((LimitLevel::Project, p.clone()));
        }
        if self.level != LimitLevel::Organization {
            out.push((LimitLevel::Organization, self.org.clone()));
        }
        out
    }
}

pub(crate) async fn project_scope(
    conn: &mut PgConnection,
    org: &str,
    project: &str,
) -> ApiResult<Scope> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND organization_id = $2)",
    )
    .bind(project)
    .bind(org)
    .fetch_one(conn)
    .await?;
    if !ok {
        return Err(ApiError::not_found());
    }
    Ok(Scope {
        level: LimitLevel::Project,
        id: project.into(),
        org: org.into(),
        project: Some(project.into()),
    })
}

pub(crate) async fn key_scope(
    conn: &mut PgConnection,
    org: &str,
    project: &str,
    key: &str,
) -> ApiResult<Scope> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM api_keys WHERE id = $1 AND project_id = $2
                        AND organization_id = $3)",
    )
    .bind(key)
    .bind(project)
    .bind(org)
    .fetch_one(conn)
    .await?;
    if !ok {
        return Err(ApiError::not_found());
    }
    Ok(Scope {
        level: LimitLevel::Key,
        id: key.into(),
        org: org.into(),
        project: Some(project.into()),
    })
}

pub(crate) async fn org_scope(conn: &mut PgConnection, org: &str) -> ApiResult<Scope> {
    let ok: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM organizations WHERE id = $1)")
        .bind(org)
        .fetch_one(conn)
        .await?;
    if !ok {
        return Err(ApiError::not_found());
    }
    Ok(Scope {
        level: LimitLevel::Organization,
        id: org.into(),
        org: org.into(),
        project: None,
    })
}

/// Limits set on one level and their revision (0 when never set).
pub async fn load(
    conn: &mut PgConnection,
    level: LimitLevel,
    id: &str,
) -> ApiResult<(Stored, i64)> {
    let row = sqlx::query(
        "SELECT budget, rate_limits, revision FROM limit_sets WHERE level = $1 AND target_id = $2",
    )
    .bind(level_str(level))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok((Stored::default(), 0));
    };
    let budget: Option<Value> = r.try_get("budget")?;
    let stored = Stored {
        budget: budget
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| ApiError::internal())?,
        rate_limits: serde_json::from_value(r.try_get("rate_limits")?)
            .map_err(|_| ApiError::internal())?,
    };
    Ok((stored, r.try_get("revision")?))
}

impl LimitsInput {
    /// Checks the input on its own and against the levels above (`parents`, nearest
    /// first); returns what to store.
    pub(super) fn validate(
        self,
        currency: &str,
        parents: &[(LimitLevel, Stored)],
    ) -> ApiResult<Stored> {
        let budget = match self.budget {
            None => None,
            Some(b) => {
                if !valid_decimal(&b.amount.amount) {
                    return Err(ApiError::validation(
                        "/budget/amount/amount",
                        "a non-negative decimal such as 500 or 12.50, at most 10 decimals",
                    ));
                }
                if b.amount.currency != currency {
                    return Err(ApiError::unprocessable(
                        "currency_mismatch",
                        format!("The organization uses {currency}; the budget must use it."),
                    )
                    .field("/budget/amount/currency", "not the organization currency"));
                }
                let mut thresholds = b.alert_thresholds.clone();
                thresholds.sort_unstable();
                thresholds.dedup();
                if thresholds.len() != b.alert_thresholds.len()
                    || thresholds.len() > 10
                    || thresholds.iter().any(|t| !(1..=100).contains(t))
                {
                    return Err(ApiError::validation(
                        "/budget/alert_thresholds",
                        "at most 10 different percentages from 1 to 100",
                    ));
                }
                Some(StoredBudget {
                    amount: money::format(money::parse(&b.amount.amount).unwrap_or(0)),
                    period: b.period,
                    on_exhausted: b.on_exhausted,
                    alert_thresholds: thresholds,
                })
            }
        };
        if self.rate_limits.len() > MAX_RATE_LIMITS {
            return Err(ApiError::validation(
                "/rate_limits",
                format!("at most {MAX_RATE_LIMITS} rate limits"),
            ));
        }
        let mut rate_limits = Vec::with_capacity(self.rate_limits.len());
        for (i, r) in self.rate_limits.into_iter().enumerate() {
            if r.limit > MAX_LIMIT {
                return Err(ApiError::validation(
                    &format!("/rate_limits/{i}/limit"),
                    format!("at most {MAX_LIMIT}"),
                ));
            }
            // The window means nothing for concurrent requests: always 1.
            let window_seconds = if r.metric == RateMetric::ConcurrentRequests {
                1
            } else {
                r.window_seconds
            };
            if !(1..=MAX_WINDOW).contains(&window_seconds) {
                return Err(ApiError::validation(
                    &format!("/rate_limits/{i}/window_seconds"),
                    format!("from 1 to {MAX_WINDOW} seconds"),
                ));
            }
            let r = RateLimit {
                window_seconds,
                ..r
            };
            if rate_limits
                .iter()
                .any(|o: &RateLimit| o.metric == r.metric && o.window_seconds == r.window_seconds)
            {
                return Err(ApiError::validation(
                    &format!("/rate_limits/{i}"),
                    "the same metric and window appear twice",
                ));
            }
            rate_limits.push(r);
        }
        let stored = Stored {
            budget,
            rate_limits,
        };
        if let Some(e) = exceeds_parent(&stored, parents) {
            return Err(e);
        }
        Ok(stored)
    }
}

fn level_name(level: LimitLevel) -> &'static str {
    match level {
        LimitLevel::Organization => "organization",
        LimitLevel::Project => "project",
        LimitLevel::Key => "key",
    }
}

/// The first value of `child` above the same value of a level above it.
fn exceeds_parent(child: &Stored, parents: &[(LimitLevel, Stored)]) -> Option<ApiError> {
    for (level, parent) in parents {
        if let (Some(c), Some(p)) = (&child.budget, &parent.budget)
            && c.period == p.period
            && money::parse(&c.amount) > money::parse(&p.amount)
        {
            return Some(
                ApiError::unprocessable(
                    "limit_exceeds_parent",
                    format!(
                        "The {} budget for the same period is {}: a lower level cannot exceed it.",
                        level_name(*level),
                        p.amount
                    ),
                )
                .field("/budget/amount/amount", format!("at most {}", p.amount)),
            );
        }
        for (i, r) in child.rate_limits.iter().enumerate() {
            if let Some(pr) = parent.rate_limits.iter().find(|p| {
                p.metric == r.metric && p.window_seconds == r.window_seconds && r.limit > p.limit
            }) {
                return Some(
                    ApiError::unprocessable(
                        "limit_exceeds_parent",
                        format!(
                            "The {} allows {} in the same window: a lower level cannot exceed it.",
                            level_name(*level),
                            pr.limit
                        ),
                    )
                    .field(
                        format!("/rate_limits/{i}/limit"),
                        format!("at most {}", pr.limit),
                    ),
                );
            }
        }
    }
    None
}

async fn parents_of(
    conn: &mut PgConnection,
    scope: &Scope,
) -> ApiResult<Vec<(LimitLevel, Stored)>> {
    let mut out = Vec::new();
    for (level, id) in scope.chain().into_iter().skip(1) {
        out.push((level, load(&mut *conn, level, &id).await?.0));
    }
    Ok(out)
}

fn limits_response(
    stored: &Stored,
    revision: i64,
    currency: &str,
    version: Option<i64>,
) -> Response {
    resource(
        StatusCode::OK,
        revision,
        version,
        None,
        stored.to_json(currency),
    )
}

async fn get_scope(state: &AppState, scope: Scope) -> ApiResult<Response> {
    let mut conn = state.pool.acquire().await?;
    let (stored, revision) = load(&mut conn, scope.level, &scope.id).await?;
    let currency = currency_of(&mut conn, &scope.org).await?;
    Ok(limits_response(&stored, revision, &currency, None))
}

/// Writes the limits of a level, checked before, and returns its new revision.
pub(crate) async fn store(
    conn: &mut PgConnection,
    scope: &Scope,
    stored: &Stored,
) -> ApiResult<i64> {
    let (project_id, key_id) = scope.owners();
    let budget = stored
        .budget
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ApiError::internal())?;
    Ok(sqlx::query_scalar(
        "INSERT INTO limit_sets (level, target_id, organization_id, project_id, api_key_id,
                                 budget, rate_limits)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (level, target_id) DO UPDATE SET budget = EXCLUDED.budget,
             rate_limits = EXCLUDED.rate_limits, revision = limit_sets.revision + 1,
             updated_at = now()
         RETURNING revision",
    )
    .bind(level_str(scope.level))
    .bind(&scope.id)
    .bind(&scope.org)
    .bind(project_id.as_deref())
    .bind(key_id.as_deref())
    .bind(budget)
    .bind(serde_json::to_value(&stored.rate_limits).map_err(|_| ApiError::internal())?)
    .fetch_one(conn)
    .await?)
}

async fn put_scope(
    state: &AppState,
    who: &Principal,
    headers: &HeaderMap,
    scope: Scope,
    body: Value,
) -> ApiResult<Response> {
    let input: LimitsInput = parse_body(body)?;
    let mut tx = state.pool.begin().await?;
    // The organization row serializes writes of its limits (and its config versions).
    sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(&scope.org)
        .execute(&mut *tx)
        .await?;
    let (before, revision) = load(&mut tx, scope.level, &scope.id).await?;
    check_if_match(headers, revision)?;
    let currency = currency_of(&mut tx, &scope.org).await?;
    let parents = parents_of(&mut tx, &scope).await?;
    let stored = input.validate(&currency, &parents)?;
    let new_revision = store(&mut tx, &scope, &stored).await?;
    let reason = change_reason(headers);
    let mut event = Event::new("limits.updated", "limits")
        .resource(&scope.id)
        .org(&scope.org)
        .reason(reason.as_deref());
    if let Some(p) = &scope.project {
        event = event.project(p);
    }
    let details = scope.key_details(&before.to_json(&currency), &stored.to_json(&currency));
    if let Some(details) = &details {
        event = event.details(details);
    }
    let change = if stored.is_empty() {
        Change::Deleted
    } else if revision == 0 {
        Change::Created
    } else {
        Change::Updated
    };
    let version = audit::config_change(&mut tx, who, reason.as_deref(), change, event).await?;
    tx.commit().await?;
    state.config_changed();
    Ok(limits_response(
        &stored,
        new_revision,
        &currency,
        Some(version),
    ))
}

pub async fn get_org_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let scope = org_scope(&mut *state.pool.acquire().await?, &org_id).await?;
    get_scope(&state, scope).await
}

pub async fn put_org_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let scope = org_scope(&mut *state.pool.acquire().await?, &org_id).await?;
    put_scope(&state, &who, &headers, scope, body).await
}

pub async fn get_project_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let scope = project_scope(&mut *state.pool.acquire().await?, &org_id, &project_id).await?;
    get_scope(&state, scope).await
}

pub async fn put_project_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Admin)
        .await?;
    let scope = project_scope(&mut *state.pool.acquire().await?, &org_id, &project_id).await?;
    put_scope(&state, &who, &headers, scope, body).await
}

pub async fn get_key_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let scope = key_scope(
        &mut *state.pool.acquire().await?,
        &org_id,
        &project_id,
        &key_id,
    )
    .await?;
    get_scope(&state, scope).await
}

pub async fn put_key_limits(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Admin)
        .await?;
    let scope = key_scope(
        &mut *state.pool.acquire().await?,
        &org_id,
        &project_id,
        &key_id,
    )
    .await?;
    put_scope(&state, &who, &headers, scope, body).await
}

// ------------------------------------------------------------------ effective

/// Spend so far of every budget in `levels`, keyed by level and id.
type SpendMap = HashMap<(LimitLevel, String), money::Amount>;

async fn spend_of(
    conn: &mut PgConnection,
    org: &str,
    currency: &str,
    levels: &[(LimitLevel, String, Stored)],
    now: OffsetDateTime,
) -> ApiResult<SpendMap> {
    let targets: Vec<spend::Target> = levels
        .iter()
        .filter_map(|(level, id, s)| {
            s.budget.as_ref().map(|b| spend::Target {
                level: *level,
                id: id.clone(),
                organization_id: org.into(),
                period: b.period,
                currency: currency.into(),
            })
        })
        .collect();
    let amounts = spend::measure(conn, &targets, now, now).await?;
    Ok(targets
        .into_iter()
        .zip(amounts)
        .map(|(t, a)| ((t.level, t.id), a))
        .collect())
}

/// `EffectiveSettings` of a chain (nearest level first), its logging policy and its content
/// rules.
fn effective_json(
    chain: &[(LimitLevel, String, Stored)],
    logging: &logging::Effective,
    guardrails: &Value,
    currency: &str,
    spent: &SpendMap,
    now: OffsetDateTime,
) -> Value {
    let mut budgets = Vec::new();
    let mut rate_limits = Vec::new();
    for (level, id, s) in chain {
        let source = json!({"level": level_str(*level), "id": id});
        if let Some(b) = &s.budget {
            let mut v = budget_json(b, currency);
            v["source"] = source.clone();
            v["period_start"] = json!(ts(b.period.start(now)));
            let amount = spent.get(&(*level, id.clone())).copied().unwrap_or(0);
            v["spent"] = json!({"amount": money::format(amount.max(0)), "currency": currency});
            budgets.push(v);
        }
        for r in &s.rate_limits {
            let mut v = json!(r);
            v["source"] = source.clone();
            rate_limits.push(v);
        }
    }
    json!({
        "limits": {"budgets": budgets, "rate_limits": rate_limits},
        "logging": logging.to_json(),
        "guardrails": guardrails,
    })
}

async fn load_chain(
    conn: &mut PgConnection,
    scope: &Scope,
) -> ApiResult<Vec<(LimitLevel, String, Stored)>> {
    let mut out = Vec::new();
    for (level, id) in scope.chain() {
        let stored = load(&mut *conn, level, &id).await?.0;
        out.push((level, id, stored));
    }
    Ok(out)
}

pub async fn effective_settings(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let mut conn = state.pool.acquire().await?;
    let scope = key_scope(&mut conn, &org_id, &project_id, &key_id).await?;
    let currency = currency_of(&mut conn, &org_id).await?;
    let chain = load_chain(&mut conn, &scope).await?;
    let now = OffsetDateTime::now_utc();
    let spent = spend_of(&mut conn, &org_id, &currency, &chain, now).await?;
    let policy = logging::resolve(&logging::load_chain(&mut conn, &scope).await?);
    let rules = guardrails::effective(&mut conn, &scope).await?;
    let body = effective_json(&chain, &policy, &rules, &currency, &spent, now);
    Ok(Json(body).into_response())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewInput {
    level: String,
    id: String,
    #[serde(default)]
    limits: Option<Value>,
    #[serde(default)]
    logging_policy: Option<Value>,
}

/// Levels below a scope that have limits or a logging policy of their own (at most 200).
async fn children_with_settings(conn: &mut PgConnection, scope: &Scope) -> ApiResult<Vec<Scope>> {
    let rows = match scope.level {
        LimitLevel::Organization => {
            sqlx::query(
                "SELECT level, target_id, project_id FROM limit_sets
                 WHERE organization_id = $1 AND level <> 'organization'
                 UNION
                 SELECT level, target_id, project_id FROM logging_policies
                 WHERE organization_id = $1 AND level <> 'organization'
                 ORDER BY level DESC, target_id LIMIT 200",
            )
            .bind(&scope.org)
            .fetch_all(conn)
            .await?
        }
        LimitLevel::Project => {
            sqlx::query(
                "SELECT level, target_id, project_id FROM limit_sets
                 WHERE project_id = $1 AND level = 'key'
                 UNION
                 SELECT level, target_id, project_id FROM logging_policies
                 WHERE project_id = $1 AND level = 'key'
                 ORDER BY target_id LIMIT 200",
            )
            .bind(&scope.id)
            .fetch_all(conn)
            .await?
        }
        LimitLevel::Key => Vec::new(),
    };
    let mut out = Vec::new();
    for r in rows {
        let Some(level) = spend::parse_level(&r.try_get::<String, _>("level")?) else {
            continue;
        };
        out.push(Scope {
            level,
            id: r.try_get("target_id")?,
            org: scope.org.clone(),
            project: r.try_get("project_id")?,
        });
    }
    Ok(out)
}

/// `POST /organizations/{org}/settings-previews`: what a change of limits or of the logging
/// policy would give on the level and on the levels below that have settings of their
/// own. Nothing is stored.
pub async fn preview(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let input: PreviewInput = parse_body(body)?;
    let level = spend::parse_level(&input.level)
        .ok_or_else(|| ApiError::validation("/level", "organization, project or key"))?;
    let mut conn = state.pool.acquire().await?;
    let scope = match level {
        LimitLevel::Organization => {
            if input.id != org_id {
                return Err(ApiError::validation("/id", "not this organization"));
            }
            who.require_org(&state, &org_id, OrgRole::Admin).await?;
            org_scope(&mut conn, &org_id).await?
        }
        LimitLevel::Project => {
            who.require_project(&state, &org_id, &input.id, ProjectRole::Admin)
                .await?;
            project_scope(&mut conn, &org_id, &input.id).await?
        }
        LimitLevel::Key => {
            let project: Option<String> = sqlx::query_scalar(
                "SELECT project_id FROM api_keys WHERE id = $1 AND organization_id = $2",
            )
            .bind(&input.id)
            .bind(&org_id)
            .fetch_optional(&mut *conn)
            .await?;
            let project = project.ok_or_else(ApiError::not_found)?;
            who.require_project(&state, &org_id, &project, ProjectRole::Admin)
                .await?;
            key_scope(&mut conn, &org_id, &project, &input.id).await?
        }
    };
    let currency = currency_of(&mut conn, &org_id).await?;
    let current = load(&mut conn, scope.level, &scope.id).await?.0;
    let parents = parents_of(&mut conn, &scope).await?;
    let mut problems = Vec::new();
    let proposed = match input.limits {
        None => current.clone(),
        Some(v) => match parse_body::<LimitsInput>(v).and_then(|i| i.validate(&currency, &parents))
        {
            Ok(s) => s,
            Err(e) => {
                problems.push(e.body());
                current.clone()
            }
        },
    };
    let current_policy = logging::load(&mut conn, scope.level, &scope.id).await?.0;
    let proposed_policy = match input.logging_policy {
        None => current_policy,
        Some(v) => match logging::check(&mut conn, &scope, v).await {
            Ok(p) => p,
            Err(e) => {
                problems.push(e.body());
                current_policy
            }
        },
    };
    let now = OffsetDateTime::now_utc();
    let mut affected = Vec::new();
    let mut targets = vec![scope.clone()];
    targets.extend(children_with_settings(&mut conn, &scope).await?);
    for t in targets {
        let before_policies = logging::load_chain(&mut conn, &t).await?;
        let after_policies: Vec<_> = before_policies
            .iter()
            .map(|(l, id, p)| {
                if *l == scope.level && *id == scope.id {
                    (*l, id.clone(), proposed_policy.clone())
                } else {
                    (*l, id.clone(), p.clone())
                }
            })
            .collect();
        let (policy_before, policy_after) = (
            logging::resolve(&before_policies),
            logging::resolve(&after_policies),
        );
        let before = load_chain(&mut conn, &t).await?;
        let after: Vec<_> = before
            .iter()
            .map(|(l, id, s)| {
                if *l == scope.level && *id == scope.id {
                    (*l, id.clone(), proposed.clone())
                } else {
                    (*l, id.clone(), s.clone())
                }
            })
            .collect();
        let spent = spend_of(&mut conn, &org_id, &currency, &after, now).await?;
        let before_spent = spend_of(&mut conn, &org_id, &currency, &before, now).await?;
        let rules = guardrails::effective(&mut conn, &t).await?;
        let json = |chain: &[_], policy: &_, spent: &_| {
            effective_json(chain, policy, &rules, &currency, spent, now)
        };
        let b = json(&before, &policy_before, &before_spent);
        let a = json(&after, &policy_after, &spent);
        if t.level == scope.level || b != a {
            affected.push(json!({
                "level": level_str(t.level),
                "id": t.id,
                "before": b,
                "after": a,
            }));
        }
    }
    Ok(Json(json!({
        "valid": problems.is_empty(),
        "problems": problems,
        "affected": affected,
    }))
    .into_response())
}

/// Limit sets of every active organization for the snapshot, with the budget currency.
pub async fn for_snapshot(conn: &mut PgConnection) -> ApiResult<Vec<lgw_config::LimitSet>> {
    let rows = sqlx::query(
        "SELECT l.level, l.target_id, l.organization_id, l.budget, l.rate_limits,
                COALESCE(o.settings->>'currency', 'USD') AS currency
         FROM limit_sets l JOIN organizations o ON o.id = l.organization_id
         LEFT JOIN api_keys k ON k.id = l.api_key_id
         WHERE o.status = 'active' AND (l.level <> 'key' OR k.status <> 'revoked')
           AND (l.budget IS NOT NULL OR l.rate_limits <> '[]'::jsonb)
         ORDER BY l.organization_id, l.level, l.target_id",
    )
    .fetch_all(conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let Some(level) = spend::parse_level(&r.try_get::<String, _>("level")?) else {
            continue;
        };
        let currency: String = r.try_get("currency")?;
        let budget: Option<StoredBudget> = r
            .try_get::<Option<Value>, _>("budget")?
            .and_then(|v| serde_json::from_value(v).ok());
        let rate_limits: Vec<RateLimit> =
            serde_json::from_value(r.try_get("rate_limits")?).unwrap_or_default();
        out.push(lgw_config::LimitSet {
            level,
            id: r.try_get("target_id")?,
            organization_id: r.try_get("organization_id")?,
            budget: budget.map(|b| lgw_config::Budget {
                amount: b.amount,
                currency: currency.clone(),
                period: b.period,
                on_exhausted: b.on_exhausted,
                alert_thresholds: b.alert_thresholds,
            }),
            rate_limits: rate_limits
                .into_iter()
                .map(|r| lgw_config::RateLimit {
                    metric: r.metric,
                    limit: r.limit,
                    window_seconds: r.window_seconds,
                })
                .collect(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: Value) -> LimitsInput {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn child_cannot_exceed_parent() {
        let parent = input(json!({
            "budget": {"amount": {"amount": "100", "currency": "EUR"}, "period": "month"},
            "rate_limits": [{"metric": "requests", "limit": 60, "window_seconds": 60}]
        }))
        .validate("EUR", &[])
        .unwrap();
        let parents = vec![(LimitLevel::Organization, parent)];
        let over = input(
            json!({"budget": {"amount": {"amount": "100.01", "currency": "EUR"}, "period": "month"}}),
        );
        assert_eq!(
            over.validate("EUR", &parents).unwrap_err().code,
            "limit_exceeds_parent"
        );
        // Another period is not compared.
        let daily = input(
            json!({"budget": {"amount": {"amount": "200", "currency": "EUR"}, "period": "day"}}),
        );
        assert!(daily.validate("EUR", &parents).is_ok());
        let rl = input(
            json!({"rate_limits": [{"metric": "requests", "limit": 61, "window_seconds": 60}]}),
        );
        let e = rl.validate("EUR", &parents).unwrap_err();
        assert_eq!(e.errors[0].0, "/rate_limits/0/limit");
        let other_window = input(
            json!({"rate_limits": [{"metric": "requests", "limit": 1000, "window_seconds": 3600}]}),
        );
        assert!(other_window.validate("EUR", &parents).is_ok());
    }

    #[test]
    fn input_is_normalized() {
        let s = input(json!({
            "budget": {"amount": {"amount": "12.500", "currency": "USD"}, "period": "week", "alert_thresholds": [100, 50]},
            "rate_limits": [{"metric": "concurrent_requests", "limit": 4, "window_seconds": 60}]
        }))
        .validate("USD", &[])
        .unwrap();
        let b = s.budget.unwrap();
        assert_eq!(b.amount, "12.5");
        assert_eq!(b.alert_thresholds, vec![50, 100]);
        assert_eq!(s.rate_limits[0].window_seconds, 1);
        let wrong = input(
            json!({"budget": {"amount": {"amount": "1", "currency": "USD"}, "period": "day"}}),
        );
        assert_eq!(
            wrong.validate("EUR", &[]).unwrap_err().code,
            "currency_mismatch"
        );
        let dup = input(json!({"rate_limits": [
            {"metric": "requests", "limit": 1, "window_seconds": 60},
            {"metric": "requests", "limit": 2, "window_seconds": 60}
        ]}));
        assert!(dup.validate("USD", &[]).is_err());
    }
}
