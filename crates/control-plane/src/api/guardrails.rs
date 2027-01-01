//! Content rules on organization, project and key (ADR-0063, docs/spec/guardrails.md).
//!
//! The rules of every level of the chain apply together, so a level can only add checks:
//! there is nothing to resolve and nothing to lock. `lgw-guardrails` checks the rules here
//! before they are saved, and compiles the same rules in the nodes.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lgw_config::{GuardrailSet, LimitLevel};
use lgw_guardrails::{Check, Level, Patterns, Rule, RuleError};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

use crate::api::limits::{Scope, key_scope, org_scope, project_scope};
use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::error::{ApiError, ApiResult};
use crate::http::{change_reason, check_if_match, parse_body, resource};
use crate::spend::{level_str, parse_level};
use crate::state::AppState;

/// Different patterns an organization may have over all its levels. Every node keeps them
/// all in memory, up to 1 MiB each, for every organization: without a total, many keys with
/// patterns would take the memory of the others. Equal patterns count once, as in the node.
const MAX_ORG_PATTERNS: usize = 64;

/// `GuardrailsInput` of the Admin API.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    rules: Vec<Rule>,
}

/// A rule the schema excludes is a malformed request; one that only a compiler or a
/// comparison excludes has its own code.
fn refused(e: &RuleError) -> ApiError {
    let message = e.reason.to_string();
    if e.is_shape() {
        ApiError::validation(&e.pointer(), message)
    } else {
        ApiError::unprocessable("guardrail_invalid", message.clone()).field(e.pointer(), message)
    }
}

/// Rules set on one level and their revision (0 when never set).
async fn load(conn: &mut PgConnection, level: LimitLevel, id: &str) -> ApiResult<(Vec<Rule>, i64)> {
    let row = sqlx::query(
        "SELECT rules, revision FROM guardrail_sets WHERE level = $1 AND target_id = $2",
    )
    .bind(level_str(level))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok((Vec::new(), 0));
    };
    let rules = serde_json::from_value(r.try_get("rules")?).map_err(|_| ApiError::internal())?;
    Ok((rules, r.try_get("revision")?))
}

/// `EffectiveGuardrail` list of some levels, organization first.
async fn effective_of(
    conn: &mut PgConnection,
    levels: impl DoubleEndedIterator<Item = (LimitLevel, String)>,
) -> ApiResult<Value> {
    let mut out = Vec::new();
    for (level, id) in levels.rev() {
        let source = json!({"level": level_str(level), "id": id});
        let rules = load(&mut *conn, level, &id).await?.0;
        out.extend(
            rules
                .iter()
                .map(|r| json!({"source": source.clone(), "rule": r})),
        );
    }
    Ok(Value::Array(out))
}

/// The rules in force on a level: its own and those of the levels above.
pub(crate) async fn effective(conn: &mut PgConnection, scope: &Scope) -> ApiResult<Value> {
    effective_of(conn, scope.chain().into_iter()).await
}

async fn response(
    conn: &mut PgConnection,
    scope: &Scope,
    rules: &[Rule],
    revision: i64,
    version: Option<i64>,
) -> ApiResult<Response> {
    let inherited = effective_of(conn, scope.chain().into_iter().skip(1)).await?;
    let body = json!({"rules": rules, "inherited": inherited});
    Ok(resource(StatusCode::OK, revision, version, None, body))
}

async fn get_scope(conn: &mut PgConnection, scope: Scope) -> ApiResult<Response> {
    let (rules, revision) = load(&mut *conn, scope.level, &scope.id).await?;
    response(conn, &scope, &rules, revision, None).await
}

/// The rules of a level as a request writes them, checked.
pub(crate) fn check(level: LimitLevel, body: Value) -> ApiResult<Vec<Rule>> {
    let Input { rules } = parse_body(body)?;
    Level::compile(level.into(), &rules, &mut Patterns::default()).map_err(|e| refused(&e))?;
    Ok(rules)
}

/// Patterns of the organization on all its levels, or on those other than `except`. The
/// rules of a revoked key do not reach the nodes.
pub(crate) async fn patterns(
    conn: &mut PgConnection,
    org_id: &str,
    except: Option<&Scope>,
) -> ApiResult<BTreeSet<String>> {
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT r #>> '{check,pattern}' FROM guardrail_sets g
         LEFT JOIN api_keys k ON k.id = g.api_key_id
         CROSS JOIN LATERAL jsonb_array_elements(g.rules) r
         WHERE g.organization_id = $1 AND ROW(g.level, g.target_id) IS DISTINCT FROM ROW($2, $3)
           AND (g.level <> 'key' OR k.status <> 'revoked')
           AND r #>> '{check,type}' = 'pattern'",
    )
    .bind(org_id)
    .bind(except.map(|s| level_str(s.level)))
    .bind(except.map(|s| s.id.as_str()))
    .fetch_all(conn)
    .await?;
    Ok(found.into_iter().collect())
}

/// Refuses more patterns than an organization may have, unless it already had that many
/// (`before`).
pub(crate) fn check_total(patterns: usize, before: usize) -> ApiResult<()> {
    if patterns <= MAX_ORG_PATTERNS.max(before) {
        return Ok(());
    }
    let message = format!(
        "an organization has at most {MAX_ORG_PATTERNS} different patterns over all its levels"
    );
    Err(ApiError::unprocessable("guardrail_invalid", message.clone()).field("/rules", message))
}

/// Writes the rules of a level, checked before, and returns its new revision.
pub(crate) async fn store(
    conn: &mut PgConnection,
    scope: &Scope,
    rules: &[Rule],
) -> ApiResult<i64> {
    let (project_id, key_id) = scope.owners();
    Ok(sqlx::query_scalar(
        "INSERT INTO guardrail_sets (level, target_id, organization_id, project_id, api_key_id,
                                     rules)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (level, target_id) DO UPDATE SET rules = EXCLUDED.rules,
             revision = guardrail_sets.revision + 1, updated_at = now()
         RETURNING revision",
    )
    .bind(level_str(scope.level))
    .bind(&scope.id)
    .bind(&scope.org)
    .bind(project_id.as_deref())
    .bind(key_id.as_deref())
    .bind(json!(rules))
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
    let rules = check(scope.level, body)?;
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(&scope.org)
        .execute(&mut *tx)
        .await?;
    let (before, revision) = load(&mut tx, scope.level, &scope.id).await?;
    check_if_match(headers, revision)?;
    let mut patterns = patterns(&mut tx, &scope.org, Some(&scope)).await?;
    let known = patterns.len();
    patterns.extend(rules.iter().filter_map(|r| match &r.check {
        Check::Pattern { pattern } => Some(pattern.clone()),
        _ => None,
    }));
    check_total(patterns.len(), known)?;
    let new_revision = store(&mut tx, &scope, &rules).await?;
    let reason = change_reason(headers);
    let mut event = Event::new("guardrails.updated", "guardrails")
        .resource(&scope.id)
        .org(&scope.org)
        .reason(reason.as_deref());
    if let Some(p) = &scope.project {
        event = event.project(p);
    }
    let details = scope.key_details(&json!({"rules": before}), &json!({"rules": rules}));
    if let Some(details) = &details {
        event = event.details(details);
    }
    let change = if rules.is_empty() {
        Change::Deleted
    } else if revision == 0 {
        Change::Created
    } else {
        Change::Updated
    };
    let version = audit::config_change(&mut tx, who, reason.as_deref(), change, event).await?;
    let out = response(&mut tx, &scope, &rules, new_revision, Some(version)).await?;
    tx.commit().await?;
    state.config_changed();
    Ok(out)
}

pub async fn get_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let mut conn = state.pool.acquire().await?;
    let scope = org_scope(&mut conn, &org_id).await?;
    get_scope(&mut conn, scope).await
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
    let mut conn = state.pool.acquire().await?;
    let scope = project_scope(&mut conn, &org_id, &project_id).await?;
    get_scope(&mut conn, scope).await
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
    let mut conn = state.pool.acquire().await?;
    let scope = key_scope(&mut conn, &org_id, &project_id, &key_id).await?;
    get_scope(&mut conn, scope).await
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

/// The rules of the active organizations and keys, for the snapshot compiler. A level with a rule
/// that a new release no longer accepts stays out, with an error in the log, rather than
/// block every other change (as an access policy does).
pub(crate) async fn for_snapshot(conn: &mut PgConnection) -> ApiResult<Vec<GuardrailSet>> {
    let rows = sqlx::query(
        "SELECT g.level, g.target_id, g.organization_id, g.rules FROM guardrail_sets g
         JOIN organizations o ON o.id = g.organization_id
         LEFT JOIN api_keys k ON k.id = g.api_key_id
         WHERE o.status = 'active' AND g.rules <> '[]'
           AND (g.level <> 'key' OR k.status <> 'revoked')
         ORDER BY g.level, g.target_id",
    )
    .fetch_all(conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    let mut patterns = Patterns::default();
    for r in rows {
        let Some(level) = parse_level(&r.try_get::<String, _>("level")?) else {
            continue;
        };
        let id: String = r.try_get("target_id")?;
        let rules = serde_json::from_value::<Vec<Rule>>(r.try_get("rules")?)
            .map_err(|e| e.to_string())
            .and_then(
                |rules| match Level::compile(level.into(), &rules, &mut patterns) {
                    Ok(_) => Ok(rules),
                    Err(e) => Err(e.to_string()),
                },
            );
        match rules {
            Ok(rules) => out.push(GuardrailSet {
                level,
                id,
                organization_id: r.try_get("organization_id")?,
                rules,
            }),
            Err(error) => {
                tracing::error!(
                    level = level_str(level),
                    id,
                    error,
                    "guardrails left out of the snapshot: the nodes do NOT apply them until they are saved again"
                );
            }
        }
    }
    Ok(out)
}
