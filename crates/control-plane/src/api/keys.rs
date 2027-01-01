//! Client keys of a project: creation, change, rotation with overlap, revocation.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Change, Event};
use crate::auth::{Principal, ProjectRole};
use crate::config_document::field_changes;
use crate::crypto::{NewToken, new_id, new_token};
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, page, parse_body, parse_ts, plain_name,
    resource, ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;

use super::orgs::fetch_project;

pub const KEY_KIND: &str = "lgw_";

/// `expired` is derived: a key past its expiry, unless revoked.
pub(super) fn status(stored: &str, expires_at: Option<OffsetDateTime>) -> &str {
    match (stored, expires_at) {
        ("revoked", _) => "revoked",
        (_, Some(t)) if t <= OffsetDateTime::now_utc() => "expired",
        (s, _) => s,
    }
}

fn key_json(r: &PgRow) -> ApiResult<Value> {
    let expires_at: Option<OffsetDateTime> = r.try_get("expires_at")?;
    let stored: String = r.try_get("status")?;
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "project_id": r.try_get::<String, _>("project_id")?,
        "name": r.try_get::<String, _>("name")?,
        "prefix": r.try_get::<String, _>("prefix")?,
        "last_four": r.try_get::<String, _>("last_four")?,
        "status": status(&stored, expires_at),
        "expires_at": ts_opt(expires_at),
        "allowed_models": r.try_get::<Option<Value>, _>("allowed_models")?.unwrap_or_else(|| json!([])),
        "created_by": r.try_get::<Option<String>, _>("created_by")?,
        "rotated_from": r.try_get::<Option<String>, _>("rotated_from")?,
        "last_used_at": ts_opt(r.try_get("last_used_at")?),
    }))
}

/// Keys as the API shows them: with `creator_active`, which says whether who created the key
/// is still an active member. A key outlives its creator (ADR-0068).
async fn shown(state: &AppState, org_id: &str, rows: &[PgRow]) -> ApiResult<Vec<Value>> {
    let mut keys = rows.iter().map(key_json).collect::<ApiResult<Vec<_>>>()?;
    let creators: Vec<&str> = keys
        .iter()
        .filter_map(|k| k["created_by"].as_str())
        .collect();
    let active: std::collections::HashSet<String> = sqlx::query_scalar(
        "SELECT user_id FROM organization_members
         WHERE organization_id = $1 AND user_id = ANY($2) AND deactivated_at IS NULL",
    )
    .bind(org_id)
    .bind(&creators)
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();
    for key in &mut keys {
        let creator_active = key["created_by"].as_str().map(|id| active.contains(id));
        key["creator_active"] = json!(creator_active);
    }
    Ok(keys)
}

async fn shown_one(state: &AppState, org_id: &str, row: PgRow) -> ApiResult<Value> {
    Ok(shown(state, org_id, &[row]).await?.remove(0))
}

/// What an audit event says of a key, before and after: never its secret, its hash or the
/// visible parts of the secret.
fn changes(before: Option<&PgRow>, after: &PgRow) -> ApiResult<Vec<Value>> {
    let facts = |r: &PgRow| -> ApiResult<Value> {
        let mut key = key_json(r)?;
        let all = key.as_object_mut().expect("object");
        all.retain(|field, _| {
            matches!(
                field.as_str(),
                "name" | "status" | "expires_at" | "allowed_models" | "rotated_from"
            )
        });
        Ok(key)
    };
    let before = before.map(facts).transpose()?.unwrap_or_else(|| json!({}));
    Ok(field_changes(&before, &facts(after)?))
}

/// `allowed_models` are logical model ids of the organization.
async fn check_models(conn: &mut PgConnection, org_id: &str, ids: &[String]) -> ApiResult<()> {
    for (i, id) in ids.iter().enumerate() {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM logical_models WHERE id = $1 AND organization_id = $2)",
        )
        .bind(id)
        .bind(org_id)
        .fetch_one(&mut *conn)
        .await?;
        if !ok {
            return Err(ApiError::unprocessable(
                "unknown_model",
                format!("{id} is not a model of this organization"),
            )
            .field(format!("/allowed_models/{i}"), "unknown model"));
        }
    }
    Ok(())
}

fn future(pointer: &str, raw: Option<&str>) -> ApiResult<Option<OffsetDateTime>> {
    let Some(raw) = raw else { return Ok(None) };
    let t = parse_ts(pointer, raw)?;
    if t <= OffsetDateTime::now_utc() {
        return Err(ApiError::validation(pointer, "must be in the future"));
    }
    Ok(Some(t))
}

async fn active_project(state: &AppState, org_id: &str, project_id: &str) -> ApiResult<()> {
    let p = fetch_project(state, org_id, project_id).await?;
    if p.try_get::<String, _>("status")? == "archived" {
        return Err(ApiError::conflict(
            "project_archived",
            "The project is archived.",
        ));
    }
    Ok(())
}

/// Keys are written by project members, unless the organization reserves it to project
/// administrators (`members_can_create_keys: false`).
async fn require_key_writer(
    state: &AppState,
    who: &Principal,
    org_id: &str,
    project_id: &str,
) -> ApiResult<()> {
    let access = who
        .require_project(state, org_id, project_id, ProjectRole::Member)
        .await?;
    if access.project_role(project_id) == Some(ProjectRole::Admin) {
        return Ok(());
    }
    let members_can: bool = sqlx::query_scalar(
        "SELECT COALESCE((settings->>'members_can_create_keys')::boolean, true)
         FROM organizations WHERE id = $1",
    )
    .bind(org_id)
    .fetch_one(&state.pool)
    .await?;
    if members_can {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

#[derive(Deserialize)]
pub struct KeyFilter {
    #[serde(flatten)]
    page: PageParams,
    status: Option<String>,
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id)): Path<(String, String)>,
    Query(f): Query<KeyFilter>,
) -> ApiResult<Json<Value>> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    fetch_project(&state, &org_id, &project_id).await?;
    let limit = f.page.limit()?;
    let rows = sqlx::query(
        "SELECT * FROM api_keys WHERE organization_id = $1 AND project_id = $2
           AND ($3::text IS NULL OR id > $3) ORDER BY id LIMIT $4",
    )
    .bind(&org_id)
    .bind(&project_id)
    .bind(f.page.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let mut ids = Vec::new();
    let mut items = Vec::new();
    for (r, k) in rows.iter().zip(shown(&state, &org_id, &rows).await?) {
        if f.status.as_deref().is_none_or(|s| k["status"] == s) {
            ids.push(r.get::<String, _>("id"));
            items.push(k);
        }
    }
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyInput {
    name: String,
    #[serde(default)]
    expires_at: Option<String>,
    #[serde(default)]
    allowed_models: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
async fn insert_key(
    conn: &mut PgConnection,
    org_id: &str,
    project_id: &str,
    name: &str,
    expires_at: Option<OffsetDateTime>,
    allowed_models: &[String],
    created_by: &str,
    rotated_from: Option<&str>,
    t: &NewToken,
) -> ApiResult<PgRow> {
    Ok(sqlx::query(
        "INSERT INTO api_keys (id, organization_id, project_id, name, key_hash, prefix, last_four,
            expires_at, allowed_models, created_by, rotated_from)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING *",
    )
    .bind(new_id("key"))
    .bind(org_id)
    .bind(project_id)
    .bind(name)
    .bind(&t.hash)
    .bind(&t.prefix)
    .bind(&t.last_four)
    .bind(expires_at)
    .bind((!allowed_models.is_empty()).then(|| json!(allowed_models)))
    .bind(created_by)
    .bind(rotated_from)
    .fetch_one(conn)
    .await?)
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    require_key_writer(&state, &who, &org_id, &project_id).await?;
    active_project(&state, &org_id, &project_id).await?;
    let fingerprint = format!("POST /organizations/{org_id}/projects/{project_id}/keys {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: KeyInput = parse_body(body)?;
        let name = input.name.trim();
        if name.is_empty() || name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &input.name)?;
        let expires_at = future("/expires_at", input.expires_at.as_deref())?;
        let mut tx = state.pool.begin().await?;
        check_models(&mut tx, &org_id, &input.allowed_models).await?;
        let t = new_token(KEY_KIND);
        let row = insert_key(
            &mut tx,
            &org_id,
            &project_id,
            name,
            expires_at,
            &input.allowed_models,
            &who.user_id,
            None,
            &t,
        )
        .await?;
        let id: String = row.try_get("id")?;
        let details = json!({"changes": changes(None, &row)?});
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("key.created", "api_key")
                .resource(&id)
                .org(&org_id)
                .project(&project_id)
                .details(&details),
        )
        .await?;
        tx.commit().await?;
        state.config_changed();
        let mut body = shown_one(&state, &org_id, row).await?;
        body["secret"] = Value::String(t.secret);
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!(
                "/admin/v1/organizations/{org_id}/projects/{project_id}/keys/{id}"
            )),
            body,
        ))
    })
    .await
}

async fn lock_key(
    conn: &mut PgConnection,
    org_id: &str,
    project_id: &str,
    key_id: &str,
) -> ApiResult<PgRow> {
    sqlx::query("SELECT * FROM api_keys WHERE id = $1 AND organization_id = $2 AND project_id = $3 FOR UPDATE")
        .bind(key_id)
        .bind(org_id)
        .bind(project_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let row = sqlx::query(
        "SELECT * FROM api_keys WHERE id = $1 AND organization_id = $2 AND project_id = $3",
    )
    .bind(&key_id)
    .bind(&org_id)
    .bind(&project_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(ApiError::not_found)?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        shown_one(&state, &org_id, row).await?,
    ))
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    require_key_writer(&state, &who, &org_id, &project_id).await?;
    let mut tx = state.pool.begin().await?;
    let row = lock_key(&mut tx, &org_id, &project_id, &key_id).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let current = key_json(&row)?;
    if matches!(current["status"].as_str(), Some("revoked" | "expired")) {
        return Err(ApiError::conflict(
            "key_not_active",
            "A revoked or expired key cannot change.",
        ));
    }
    let mut target = json!({
        "name": current["name"],
        "expires_at": current["expires_at"],
        "allowed_models": current["allowed_models"],
    });
    merge_patch(&mut target, &patch);
    let input: KeyInput = parse_body(target)?;
    let name = input.name.trim();
    if name.is_empty() || name.len() > 200 {
        return Err(ApiError::validation("/name", "1 to 200 characters"));
    }
    plain_name("/name", &input.name)?;
    // An unchanged expiry stays valid even if it is near; a new one must be in the future.
    let expires_at = match input.expires_at.as_deref() {
        Some(raw) if Some(raw) == current["expires_at"].as_str() => {
            Some(parse_ts("/expires_at", raw)?)
        }
        other => future("/expires_at", other)?,
    };
    check_models(&mut tx, &org_id, &input.allowed_models).await?;
    let updated = sqlx::query(
        "UPDATE api_keys SET name = $2, expires_at = $3, allowed_models = $4, revision = revision + 1,
         updated_at = now() WHERE id = $1 RETURNING *",
    )
    .bind(&key_id)
    .bind(name)
    .bind(expires_at)
    .bind((!input.allowed_models.is_empty()).then(|| json!(input.allowed_models)))
    .fetch_one(&mut *tx)
    .await?;
    let details = json!({"changes": changes(Some(&row), &updated)?});
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("key.updated", "api_key")
            .resource(&key_id)
            .org(&org_id)
            .project(&project_id)
            .details(&details),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        shown_one(&state, &org_id, updated).await?,
    ))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RotateInput {
    #[serde(default)]
    overlap_seconds: Option<i64>,
}

/// What a key carries outside its own row: each table with its columns. A new table with a
/// `key` level belongs here, or a rotation loses what it says.
const KEY_SETTINGS: [(&str, &str); 3] = [
    ("limit_sets", "budget, rate_limits"),
    ("logging_policies", "policy"),
    ("guardrail_sets", "rules"),
];

/// Gives the settings of a key to the one that replaces it: a rotation must not lift a limit,
/// a restriction on what is recorded or a check on the content.
async fn copy_settings(conn: &mut PgConnection, old: &str, new: &str) -> ApiResult<()> {
    for (table, columns) in KEY_SETTINGS {
        // Both names come from the fixed list above, never from the request.
        let sql = format!(
            "INSERT INTO {table} (level, target_id, organization_id, project_id, api_key_id,
                                  {columns})
             SELECT level, $2, organization_id, project_id, $2, {columns} FROM {table}
             WHERE level = 'key' AND target_id = $1"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(old)
            .bind(new)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn rotate(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
    body: Option<Json<Value>>,
) -> ApiResult<Response> {
    require_key_writer(&state, &who, &org_id, &project_id).await?;
    let input: RotateInput = match body {
        Some(Json(b)) => parse_body(b)?,
        None => RotateInput::default(),
    };
    let overlap = input.overlap_seconds.unwrap_or(86_400);
    if !(0..=2_592_000).contains(&overlap) {
        return Err(ApiError::validation(
            "/overlap_seconds",
            "between 0 and 2592000",
        ));
    }
    let mut tx = state.pool.begin().await?;
    let old = lock_key(&mut tx, &org_id, &project_id, &key_id).await?;
    check_if_match(&headers, old.try_get("revision")?)?;
    let old_json = key_json(&old)?;
    if old_json["status"] != "active" {
        return Err(ApiError::conflict(
            "key_not_active",
            "Only an active key can be rotated.",
        ));
    }
    let old_expiry: Option<OffsetDateTime> = old.try_get("expires_at")?;
    let end = OffsetDateTime::now_utc() + Duration::seconds(overlap);
    let new_old_expiry = old_expiry.map_or(end, |t| t.min(end));
    let replaced = sqlx::query(
        "UPDATE api_keys SET status = 'expiring', expires_at = $2, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&key_id)
    .bind(new_old_expiry)
    .fetch_one(&mut *tx)
    .await?;
    let allowed: Vec<String> = old
        .try_get::<Option<Value>, _>("allowed_models")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let t = new_token(KEY_KIND);
    let row = insert_key(
        &mut tx,
        &org_id,
        &project_id,
        &old.try_get::<String, _>("name")?,
        old_expiry,
        &allowed,
        &who.user_id,
        Some(&key_id),
        &t,
    )
    .await?;
    let new_id: String = row.try_get("id")?;
    copy_settings(&mut tx, &key_id, &new_id).await?;
    let details = json!({
        "changes": changes(None, &row)?,
        "replaced_key": {"id": key_id, "changes": changes(Some(&old), &replaced)?},
    });
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Created,
        Event::new("key.rotated", "api_key")
            .resource(&new_id)
            .org(&org_id)
            .project(&project_id)
            .details(&details),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    let mut body = shown_one(&state, &org_id, row).await?;
    body["secret"] = Value::String(t.secret);
    Ok(resource(
        StatusCode::CREATED,
        1,
        Some(v),
        Some(format!(
            "/admin/v1/organizations/{org_id}/projects/{project_id}/keys/{new_id}"
        )),
        body,
    ))
}

pub async fn revoke(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id, key_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    require_key_writer(&state, &who, &org_id, &project_id).await?;
    let mut tx = state.pool.begin().await?;
    let row = lock_key(&mut tx, &org_id, &project_id, &key_id).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    if row.try_get::<String, _>("status")? == "revoked" {
        return Err(ApiError::conflict(
            "key_revoked",
            "The key is already revoked.",
        ));
    }
    let updated = sqlx::query(
        "UPDATE api_keys SET status = 'revoked', revision = revision + 1, updated_at = now() WHERE id = $1 RETURNING *",
    )
    .bind(&key_id)
    .fetch_one(&mut *tx)
    .await?;
    let details = json!({"changes": changes(Some(&row), &updated)?});
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("key.revoked", "api_key")
            .resource(&key_id)
            .org(&org_id)
            .project(&project_id)
            .details(&details),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        shown_one(&state, &org_id, updated).await?,
    ))
}
