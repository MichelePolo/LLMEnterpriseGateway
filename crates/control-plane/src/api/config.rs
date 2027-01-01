//! Configuration versions, propagation to nodes, audit events.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

use crate::auth::{Credential, OrgRole, Principal};
use crate::config_document::{self, ResourceChange};
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, page, parse_ts, ts, ts_opt};
use crate::state::AppState;

fn version_json(r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "version": r.try_get::<i64, _>("version")?,
        "created_at": ts(r.try_get("created_at")?),
        "author": r.try_get::<Value, _>("author")?,
        "reason": r.try_get::<Option<String>, _>("reason")?,
        "rolled_back_from": r.try_get::<Option<i64>, _>("rolled_back_from")?,
        "has_content": r.try_get::<Option<String>, _>("document_digest")?.is_some(),
        "changes": r.try_get::<Value, _>("changes")?,
    }))
}

/// Newest first; the cursor is the last version seen.
pub async fn list_versions(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let before: Option<i64> = p
        .after()?
        .map(|c| {
            c.parse()
                .map_err(|_| ApiError::validation("/cursor", "invalid cursor"))
        })
        .transpose()?;
    let rows = sqlx::query(
        "SELECT * FROM config_versions WHERE organization_id = $1 AND ($2::bigint IS NULL OR version < $2)
         ORDER BY version DESC LIMIT $3",
    )
    .bind(&org_id)
    .bind(before)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows
        .iter()
        .map(|r| r.get::<i64, _>("version").to_string())
        .collect();
    let items = rows.iter().map(version_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

pub async fn get_version(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, version)): Path<(String, i64)>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let row =
        sqlx::query("SELECT * FROM config_versions WHERE organization_id = $1 AND version = $2")
            .bind(&org_id)
            .bind(version)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(ApiError::not_found)?;
    Ok(Json(version_json(&row)?))
}

#[derive(Deserialize)]
pub struct DiffQuery {
    against: i64,
}

/// What turns version `against` into `version` (ADR-0066).
pub async fn diff(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, version)): Path<(String, i64)>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let before = config_document::load(&mut conn, &org_id, q.against).await?;
    let after = config_document::load(&mut conn, &org_id, version).await?;
    let changes = config_document::diff(&before, &after);
    let told: Vec<Value> = changes.iter().map(ResourceChange::to_json).collect();
    Ok(Json(json!({
        "from_version": q.against,
        "to_version": version,
        "patch": config_document::json_patch(&changes),
        "changes": told,
    })))
}

#[derive(Deserialize)]
pub struct ExportQuery {
    version: Option<i64>,
}

/// The document of a version, the current one by default: no secrets, no keys.
pub async fn export(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(q): Query<ExportQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let version = match q.version {
        Some(v) => v,
        None => {
            sqlx::query_scalar("SELECT config_version FROM organizations WHERE id = $1")
                .bind(&org_id)
                .fetch_one(&mut *conn)
                .await?
        }
    };
    let mut doc = config_document::load(&mut conn, &org_id, version).await?;
    doc["source_version"] = json!(version);
    doc["exported_at"] = json!(ts(OffsetDateTime::now_utc()));
    Ok(Json(doc))
}

#[derive(Deserialize)]
pub struct PropagationQuery {
    version: Option<i64>,
}

/// How many active nodes applied the first snapshot that contains the version.
pub async fn propagation(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(q): Query<PropagationQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let version = match q.version {
        Some(v) => v,
        None => {
            sqlx::query_scalar("SELECT config_version FROM organizations WHERE id = $1")
                .bind(&org_id)
                .fetch_one(&state.pool)
                .await?
        }
    };
    let snapshot: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT snapshot_version FROM config_versions WHERE organization_id = $1 AND version = $2",
    )
    .bind(&org_id)
    .bind(version)
    .fetch_optional(&state.pool)
    .await?;
    let Some(snapshot) = snapshot else {
        return Err(ApiError::not_found());
    };
    // The active nodes, each with when it first applied this version (null if it has
    // not, or if the version is not compiled yet). A running node polls at least every
    // 30 seconds (distribution long poll): a stopped one, like the idle slot of an `lgw`
    // installation, leaves the count after three polls, and one that never polled has no
    // `last_seen_at` and never enters it.
    let row = sqlx::query(
        "SELECT count(*) AS total, count(x.t) AS applied, min(x.t) AS first, max(x.t) AS last
         FROM nodes n
         LEFT JOIN LATERAL (
           SELECT min(a.applied_at) AS t FROM node_applications a
           WHERE a.node_id = n.id AND a.snapshot_version >= $1) x ON true
         WHERE n.revoked_at IS NULL AND n.last_seen_at > now() - interval '90 seconds'",
    )
    .bind(snapshot)
    .fetch_one(&state.pool)
    .await?;
    let total: i64 = row.try_get("total")?;
    let applied: i64 = row.try_get("applied")?;
    let first: Option<OffsetDateTime> = row.try_get("first")?;
    let last: Option<OffsetDateTime> = row.try_get("last")?;
    let all = total > 0 && applied >= total;
    Ok(Json(json!({
        "version": version,
        "nodes_total": total,
        "nodes_applied": applied,
        "first_applied_at": ts_opt(first),
        "last_applied_at": if all { ts_opt(last) } else { Value::Null },
    })))
}

#[derive(Deserialize)]
pub struct AuditQuery {
    #[serde(flatten)]
    page: PageParams,
    organization_id: Option<String>,
    project_id: Option<String>,
    actor_id: Option<String>,
    action: Option<String>,
    resource_type: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

fn audit_json(r: &PgRow) -> ApiResult<Value> {
    let mut event = json!({
        "id": r.try_get::<String, _>("id")?,
        "time": ts(r.try_get("time")?),
        "organization_id": r.try_get::<Option<String>, _>("organization_id")?,
        "project_id": r.try_get::<Option<String>, _>("project_id")?,
        "actor": r.try_get::<Value, _>("actor")?,
        "action": r.try_get::<String, _>("action")?,
        "resource": {
            "type": r.try_get::<String, _>("resource_type")?,
            "id": r.try_get::<Option<String>, _>("resource_id")?,
        },
        "outcome": r.try_get::<String, _>("outcome")?,
        "source_ip": r.try_get::<Option<String>, _>("source_ip")?,
        "user_agent": r.try_get::<Option<String>, _>("user_agent")?,
        "request_id": r.try_get::<Option<String>, _>("request_id")?,
        "config_version_before": r.try_get::<Option<i64>, _>("config_version_before")?,
        "config_version_after": r.try_get::<Option<i64>, _>("config_version_after")?,
        "reason": r.try_get::<Option<String>, _>("reason")?,
    });
    if let Some(details) = r.try_get::<Option<Value>, _>("details")? {
        event["details"] = details;
    }
    Ok(event)
}

/// An organization's events need org_admin or auditor there (ADR-0009: the installation
/// administrator does not read a tenant's audit unless a member). Without a filter, the
/// caller sees the organizations they belong to, plus installation events if they are
/// the installation administrator. Newest first, as the contract says.
pub async fn audit_events(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Value>> {
    if let Some(org) = &q.organization_id {
        who.require_org(&state, org, OrgRole::Auditor).await?;
    }
    let limit = q.page.limit()?;
    let from = q
        .from
        .as_deref()
        .map(|f| parse_ts("/from", f))
        .transpose()?;
    let to = q.to.as_deref().map(|t| parse_ts("/to", t)).transpose()?;
    let rows = sqlx::query(
        "SELECT * FROM audit_events e WHERE
           (($1::text IS NOT NULL AND e.organization_id = $1) OR ($1::text IS NULL AND (
              e.organization_id IN (SELECT organization_id FROM memberships JOIN organization_members USING (organization_id, user_id)
                                    WHERE user_id = $2 AND role IN ('org_admin', 'auditor') AND deactivated_at IS NULL
                                    AND ($12::text IS NULL OR organization_id = $12))
              OR ($3 AND e.organization_id IS NULL))))
           AND ($4::text IS NULL OR e.project_id = $4)
           AND ($5::text IS NULL OR e.actor->>'id' = $5)
           AND ($6::text IS NULL OR e.action = $6)
           AND ($7::text IS NULL OR e.resource_type = $7)
           AND ($8::timestamptz IS NULL OR e.time >= $8)
           AND ($9::timestamptz IS NULL OR e.time < $9)
           AND ($10::text IS NULL OR e.id < $10)
         ORDER BY e.id DESC LIMIT $11",
    )
    .bind(&q.organization_id)
    .bind(&who.user_id)
    .bind(who.installation_admin)
    .bind(&q.project_id)
    .bind(&q.actor_id)
    .bind(&q.action)
    .bind(&q.resource_type)
    .bind(from)
    .bind(to)
    .bind(q.page.after()?)
    .bind(limit + 1)
    .bind(match &who.credential {
        Credential::Session {
            organization_id, ..
        } => Some(organization_id.as_str()),
        Credential::AccessToken { .. } => None,
    })
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(audit_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}
