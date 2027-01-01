//! Payload logging policy on organization, project and key (ADR-0005).
//!
//! Each level may only keep or restrict what the level above allows: the mode moves
//! towards `metadata_only`, the sample share and the retention go down, the redaction can
//! be turned on but not off. The organization can also lock parameters for the levels
//! below. The effective policy of a key is resolved along the chain and written in the
//! snapshot, where the node applies it.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lgw_config::{LimitLevel, LoggingMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

use crate::api::limits::{Scope, key_scope, org_scope, project_scope};
use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::error::{ApiError, ApiResult};
use crate::http::{change_reason, check_if_match, parse_body, resource};
use crate::spend::level_str;
use crate::state::AppState;

pub const DEFAULT_MODE: LoggingMode = LoggingMode::MetadataOnly;
pub const DEFAULT_SAMPLE_PERCENT: f64 = 5.0;
pub const DEFAULT_RETENTION_DAYS: u32 = 30;
pub const DEFAULT_REDACTION: bool = true;
pub const MAX_RETENTION_DAYS: u32 = 3650;

/// A parameter of the policy, as named in `locked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    Mode,
    SamplePercent,
    RetentionDays,
    Redaction,
}

impl Param {
    const ALL: [Param; 4] = [
        Param::Mode,
        Param::SamplePercent,
        Param::RetentionDays,
        Param::Redaction,
    ];

    fn name(self) -> &'static str {
        match self {
            Param::Mode => "mode",
            Param::SamplePercent => "sample_percent",
            Param::RetentionDays => "retention_days",
            Param::Redaction => "redaction",
        }
    }
}

/// `LoggingPolicy` of the Admin API: what one level sets. Absent fields inherit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<LoggingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redaction: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<Vec<Param>>,
}

impl Policy {
    fn is_empty(&self) -> bool {
        *self == Policy::default()
    }

    fn is_set(&self, p: Param) -> bool {
        match p {
            Param::Mode => self.mode.is_some(),
            Param::SamplePercent => self.sample_percent.is_some(),
            Param::RetentionDays => self.retention_days.is_some(),
            Param::Redaction => self.redaction.is_some(),
        }
    }
}

/// Where an effective value comes from: a level, or the defaults (`id` none).
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub level: Option<LimitLevel>,
    pub id: Option<String>,
}

impl Source {
    fn default_values() -> Self {
        Self {
            level: None,
            id: None,
        }
    }

    fn json(&self) -> Value {
        json!({
            "level": self.level.map_or("default", level_str),
            "id": self.id,
        })
    }
}

/// The policy a key gets, resolved along its chain.
#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    pub mode: LoggingMode,
    pub sample_percent: f64,
    pub retention_days: u32,
    pub redaction: bool,
    pub locked: Vec<Param>,
    pub sources: HashMap<Param, Source>,
}

/// 0 for the most open mode, 2 for the most restrictive.
fn rank(m: LoggingMode) -> u8 {
    match m {
        LoggingMode::Full => 0,
        LoggingMode::Sampled => 1,
        LoggingMode::MetadataOnly => 2,
    }
}

fn mode_name(m: LoggingMode) -> &'static str {
    match m {
        LoggingMode::Full => "full",
        LoggingMode::Sampled => "sampled",
        LoggingMode::MetadataOnly => "metadata_only",
    }
}

impl Effective {
    fn defaults() -> Self {
        Self {
            mode: DEFAULT_MODE,
            sample_percent: DEFAULT_SAMPLE_PERCENT,
            retention_days: DEFAULT_RETENTION_DAYS,
            redaction: DEFAULT_REDACTION,
            locked: Vec::new(),
            sources: Param::ALL
                .into_iter()
                .map(|p| (p, Source::default_values()))
                .collect(),
        }
    }

    /// The highest share of requests a level below may record: `full` records them all,
    /// `metadata_only` none.
    fn sample_cap(&self) -> f64 {
        match self.mode {
            LoggingMode::Full => 100.0,
            LoggingMode::Sampled => self.sample_percent,
            LoggingMode::MetadataOnly => 0.0,
        }
    }

    /// The policy a level gets when it sets `p` under this one. Values that would widen
    /// this one (a parent tightened after the child was saved) are ignored.
    fn under(&self, level: LimitLevel, id: &str, p: &Policy) -> Self {
        let mut out = self.clone();
        let src = || Source {
            level: Some(level),
            id: Some(id.to_string()),
        };
        let top = level == LimitLevel::Organization;
        if let Some(m) = p.mode
            && (top || rank(m) >= rank(self.mode))
        {
            out.mode = m;
            out.sources.insert(Param::Mode, src());
        }
        if let Some(s) = p.sample_percent
            && (top || s <= self.sample_cap())
        {
            out.sample_percent = s;
            out.sources.insert(Param::SamplePercent, src());
        } else if !top {
            out.sample_percent = out.sample_percent.min(self.sample_cap());
        }
        if let Some(r) = p.retention_days
            && (top || r <= self.retention_days)
        {
            out.retention_days = r;
            out.sources.insert(Param::RetentionDays, src());
        }
        if let Some(r) = p.redaction
            && (top || r || !self.redaction)
        {
            out.redaction = r;
            out.sources.insert(Param::Redaction, src());
        }
        if top {
            out.locked = p.locked.clone().unwrap_or_default();
        }
        out
    }

    /// `EffectiveLoggingPolicy` of the Admin API.
    pub fn to_json(&self) -> Value {
        let sources: serde_json::Map<String, Value> = Param::ALL
            .into_iter()
            .map(|p| {
                let s = self
                    .sources
                    .get(&p)
                    .cloned()
                    .unwrap_or_else(Source::default_values);
                (p.name().to_string(), s.json())
            })
            .collect();
        json!({
            "mode": mode_name(self.mode),
            "sample_percent": self.sample_percent,
            "retention_days": self.retention_days,
            "redaction": self.redaction,
            "locked": self.locked,
            "sources": sources,
        })
    }

    /// The snapshot form, which the node applies.
    pub fn to_snapshot(&self) -> lgw_config::LoggingPolicy {
        lgw_config::LoggingPolicy {
            mode: self.mode,
            sample_percent: self.sample_percent,
            retention_days: self.retention_days,
            redaction: self.redaction,
        }
    }
}

/// Resolves a chain given organization first.
pub fn resolve(chain: &[(LimitLevel, String, Policy)]) -> Effective {
    chain
        .iter()
        .fold(Effective::defaults(), |acc, (level, id, p)| {
            acc.under(*level, id, p)
        })
}

fn widens(param: Param, detail: String, allowed: String) -> ApiError {
    ApiError::unprocessable("policy_widens_parent", detail)
        .field(format!("/{}", param.name()), allowed)
}

impl Policy {
    /// Checks the input on its own and against the effective policy of the parent
    /// (`None` for an organization); returns what to store.
    pub fn validate(mut self, level: LimitLevel, parent: Option<&Effective>) -> ApiResult<Self> {
        if let Some(s) = self.sample_percent
            && !(s.is_finite() && (0.0..=100.0).contains(&s))
        {
            return Err(ApiError::validation(
                "/sample_percent",
                "a percentage from 0 to 100",
            ));
        }
        if let Some(r) = self.retention_days
            && !(1..=MAX_RETENTION_DAYS).contains(&r)
        {
            return Err(ApiError::validation(
                "/retention_days",
                format!("from 1 to {MAX_RETENTION_DAYS} days"),
            ));
        }
        if let Some(l) = &mut self.locked {
            if level != LimitLevel::Organization {
                return Err(ApiError::validation(
                    "/locked",
                    "only the organization locks parameters",
                ));
            }
            l.sort_unstable();
            l.dedup();
            if l.is_empty() {
                self.locked = None;
            }
        }
        let Some(parent) = parent else {
            return Ok(self);
        };
        // A locked parameter may be repeated with its current value, never changed.
        for p in Param::ALL {
            if !self.is_set(p) || !parent.locked.contains(&p) {
                continue;
            }
            let same = match p {
                Param::Mode => self.mode == Some(parent.mode),
                Param::SamplePercent => self.sample_percent == Some(parent.sample_percent),
                Param::RetentionDays => self.retention_days == Some(parent.retention_days),
                Param::Redaction => self.redaction == Some(parent.redaction),
            };
            if !same {
                return Err(ApiError::unprocessable(
                    "parameter_locked",
                    format!(
                        "The organization locked {}: the levels below cannot change it.",
                        p.name()
                    ),
                )
                .field(format!("/{}", p.name()), "locked by the organization"));
            }
        }
        if let Some(m) = self.mode
            && rank(m) < rank(parent.mode)
        {
            return Err(widens(
                Param::Mode,
                format!(
                    "The level above allows at most {}: a lower level can only restrict it.",
                    mode_name(parent.mode)
                ),
                format!("{} or more restrictive", mode_name(parent.mode)),
            ));
        }
        if let Some(s) = self.sample_percent
            && s > parent.sample_cap()
        {
            return Err(widens(
                Param::SamplePercent,
                format!(
                    "The level above records at most {}% of the requests.",
                    parent.sample_cap()
                ),
                format!("at most {}", parent.sample_cap()),
            ));
        }
        if let Some(r) = self.retention_days
            && r > parent.retention_days
        {
            return Err(widens(
                Param::RetentionDays,
                format!(
                    "The level above keeps payloads at most {} days.",
                    parent.retention_days
                ),
                format!("at most {}", parent.retention_days),
            ));
        }
        if self.redaction == Some(false) && parent.redaction {
            return Err(widens(
                Param::Redaction,
                "The level above redacts payloads: a lower level cannot turn it off.".into(),
                "true".into(),
            ));
        }
        Ok(self)
    }
}

/// Policy set on one level and its revision (0 when never set).
pub async fn load(
    conn: &mut PgConnection,
    level: LimitLevel,
    id: &str,
) -> ApiResult<(Policy, i64)> {
    let row = sqlx::query(
        "SELECT policy, revision FROM logging_policies WHERE level = $1 AND target_id = $2",
    )
    .bind(level_str(level))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok((Policy::default(), 0));
    };
    let policy = serde_json::from_value(r.try_get("policy")?).map_err(|_| ApiError::internal())?;
    Ok((policy, r.try_get("revision")?))
}

/// The chain of a scope with its policies, organization first.
pub(crate) async fn load_chain(
    conn: &mut PgConnection,
    scope: &Scope,
) -> ApiResult<Vec<(LimitLevel, String, Policy)>> {
    let mut out = Vec::new();
    for (level, id) in scope.chain().into_iter().rev() {
        let p = load(&mut *conn, level, &id).await?.0;
        out.push((level, id, p));
    }
    Ok(out)
}

/// Effective policy of the level above a scope (`None` for an organization).
async fn parent_of(conn: &mut PgConnection, scope: &Scope) -> ApiResult<Option<Effective>> {
    if scope.level == LimitLevel::Organization {
        return Ok(None);
    }
    let mut chain = load_chain(conn, scope).await?;
    chain.pop();
    Ok(Some(resolve(&chain)))
}

/// Checks a proposed policy for a scope as a `PUT` would.
pub(crate) async fn check(
    conn: &mut PgConnection,
    scope: &Scope,
    body: Value,
) -> ApiResult<Policy> {
    let input: Policy = parse_body(body)?;
    let parent = parent_of(conn, scope).await?;
    input.validate(scope.level, parent.as_ref())
}

fn policy_response(p: &Policy, revision: i64, version: Option<i64>) -> Response {
    resource(StatusCode::OK, revision, version, None, json!(p))
}

async fn get_scope(state: &AppState, scope: Scope) -> ApiResult<Response> {
    let mut conn = state.pool.acquire().await?;
    let (p, revision) = load(&mut conn, scope.level, &scope.id).await?;
    Ok(policy_response(&p, revision, None))
}

/// Writes the policy of a level, checked before, and returns its new revision.
pub(crate) async fn store(
    conn: &mut PgConnection,
    scope: &Scope,
    policy: &Policy,
) -> ApiResult<i64> {
    let (project_id, key_id) = scope.owners();
    Ok(sqlx::query_scalar(
        "INSERT INTO logging_policies (level, target_id, organization_id, project_id, api_key_id,
                                       policy)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (level, target_id) DO UPDATE SET policy = EXCLUDED.policy,
             revision = logging_policies.revision + 1, updated_at = now()
         RETURNING revision",
    )
    .bind(level_str(scope.level))
    .bind(&scope.id)
    .bind(&scope.org)
    .bind(project_id.as_deref())
    .bind(key_id.as_deref())
    .bind(json!(policy))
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
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(&scope.org)
        .execute(&mut *tx)
        .await?;
    let (before, revision) = load(&mut tx, scope.level, &scope.id).await?;
    check_if_match(headers, revision)?;
    let policy = check(&mut tx, &scope, body).await?;
    let new_revision = store(&mut tx, &scope, &policy).await?;
    let reason = change_reason(headers);
    let mut event = Event::new("logging_policy.updated", "logging_policy")
        .resource(&scope.id)
        .org(&scope.org)
        .reason(reason.as_deref());
    if let Some(p) = &scope.project {
        event = event.project(p);
    }
    let details = scope.key_details(&json!(before), &json!(policy));
    if let Some(details) = &details {
        event = event.details(details);
    }
    let change = if policy.is_empty() {
        Change::Deleted
    } else if revision == 0 {
        Change::Created
    } else {
        Change::Updated
    };
    let version = audit::config_change(&mut tx, who, reason.as_deref(), change, event).await?;
    tx.commit().await?;
    state.config_changed();
    Ok(policy_response(&policy, new_revision, Some(version)))
}

pub async fn get_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let scope = org_scope(&mut *state.pool.acquire().await?, &org_id).await?;
    get_scope(&state, scope).await
}

pub async fn put_org(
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

pub async fn get_project(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let scope = project_scope(&mut *state.pool.acquire().await?, &org_id, &project_id).await?;
    get_scope(&state, scope).await
}

pub async fn put_project(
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

pub async fn get_key(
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

pub async fn put_key(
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

/// Policies of every level of the active organizations, for the snapshot compiler.
pub struct AllPolicies {
    by_level: HashMap<(LimitLevel, String), Policy>,
}

impl AllPolicies {
    pub async fn load(conn: &mut PgConnection) -> ApiResult<Self> {
        let rows = sqlx::query(
            "SELECT l.level, l.target_id, l.policy FROM logging_policies l
             JOIN organizations o ON o.id = l.organization_id WHERE o.status = 'active'",
        )
        .fetch_all(conn)
        .await?;
        let mut by_level = HashMap::new();
        for r in rows {
            let Some(level) = crate::spend::parse_level(&r.try_get::<String, _>("level")?) else {
                continue;
            };
            let Ok(p) = serde_json::from_value::<Policy>(r.try_get("policy")?) else {
                continue;
            };
            by_level.insert((level, r.try_get::<String, _>("target_id")?), p);
        }
        Ok(Self { by_level })
    }

    /// Effective policy of a project: what applies to the requests of the console chat,
    /// which have no key (ADR-0036).
    pub fn for_project(&self, org: &str, project: &str) -> Effective {
        let chain: Vec<(LimitLevel, String, Policy)> = [
            (LimitLevel::Organization, org),
            (LimitLevel::Project, project),
        ]
        .into_iter()
        .map(|(l, id)| {
            let p = self
                .by_level
                .get(&(l, id.to_string()))
                .cloned()
                .unwrap_or_default();
            (l, id.to_string(), p)
        })
        .collect();
        resolve(&chain)
    }

    /// Effective policy of a key.
    pub fn for_key(&self, org: &str, project: &str, key: &str) -> Effective {
        let chain: Vec<(LimitLevel, String, Policy)> = [
            (LimitLevel::Organization, org),
            (LimitLevel::Project, project),
            (LimitLevel::Key, key),
        ]
        .into_iter()
        .map(|(l, id)| {
            let p = self
                .by_level
                .get(&(l, id.to_string()))
                .cloned()
                .unwrap_or_default();
            (l, id.to_string(), p)
        })
        .collect();
        resolve(&chain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: Value) -> Policy {
        serde_json::from_value(v).unwrap()
    }

    fn chain(org: Value, project: Value, key: Value) -> Effective {
        resolve(&[
            (LimitLevel::Organization, "org_1".into(), p(org)),
            (LimitLevel::Project, "prj_1".into(), p(project)),
            (LimitLevel::Key, "key_1".into(), p(key)),
        ])
    }

    #[test]
    fn defaults_are_metadata_only_with_redaction() {
        let e = chain(json!({}), json!({}), json!({}));
        assert_eq!(e.mode, LoggingMode::MetadataOnly);
        // Nothing is sampled below a metadata-only level.
        assert_eq!(
            (e.sample_percent, e.retention_days, e.redaction),
            (0.0, 30, true)
        );
        assert_eq!(e.to_json()["sources"]["mode"]["level"], "default");
    }

    #[test]
    fn the_most_restrictive_value_wins() {
        let e = chain(
            json!({"mode": "full", "retention_days": 90, "redaction": false}),
            json!({"mode": "sampled", "sample_percent": 20}),
            json!({"retention_days": 7}),
        );
        assert_eq!(e.mode, LoggingMode::Sampled);
        assert_eq!(e.sample_percent, 20.0);
        assert_eq!(e.retention_days, 7);
        assert!(!e.redaction);
        let j = e.to_json();
        assert_eq!(
            j["sources"]["mode"],
            json!({"level": "project", "id": "prj_1"})
        );
        assert_eq!(j["sources"]["retention_days"]["level"], "key");
        assert_eq!(j["sources"]["redaction"]["level"], "organization");
        // A child saved before its parent tightened does not widen it.
        let tightened = chain(
            json!({"mode": "sampled", "sample_percent": 10}),
            json!({"mode": "full", "sample_percent": 50, "redaction": false}),
            json!({}),
        );
        assert_eq!(tightened.mode, LoggingMode::Sampled);
        assert_eq!(tightened.sample_percent, 10.0);
        assert!(tightened.redaction);
    }

    #[test]
    fn a_child_can_only_restrict() {
        let parent = chain(
            json!({"mode": "sampled", "sample_percent": 20, "retention_days": 30, "locked": ["redaction"]}),
            json!({}),
            json!({}),
        );
        let check = |v: Value| p(v).validate(LimitLevel::Project, Some(&parent));
        assert_eq!(
            check(json!({"mode": "full"})).unwrap_err().code,
            "policy_widens_parent"
        );
        assert_eq!(
            check(json!({"sample_percent": 30})).unwrap_err().errors[0].0,
            "/sample_percent"
        );
        assert!(check(json!({"retention_days": 31})).is_err());
        assert!(check(json!({"mode": "metadata_only", "retention_days": 7})).is_ok());
        assert_eq!(
            check(json!({"redaction": false})).unwrap_err().code,
            "parameter_locked"
        );
        // The locked value itself may be repeated.
        assert!(check(json!({"redaction": true})).is_ok());
        assert!(check(json!({"locked": ["mode"]})).is_err());
        // Under a full parent any share is allowed.
        let full = chain(json!({"mode": "full"}), json!({}), json!({}));
        assert!(
            p(json!({"mode": "sampled", "sample_percent": 50}))
                .validate(LimitLevel::Project, Some(&full))
                .is_ok()
        );
        assert!(
            p(json!({"retention_days": 0}))
                .validate(LimitLevel::Organization, None)
                .is_err()
        );
    }
}
