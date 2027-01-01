//! The company directory of an organization, as its administrators configure it: tokens and
//! group mappings (ADR-0068). The directory itself calls `/scim/v2`. Like members, it is not
//! part of the data plane configuration: writes leave an audit event, not a version.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

use super::members::check_grants;
use crate::audit::{self, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::{new_id, new_token};
use crate::directory::{self, Author, GroupMapping, stored_mappings};
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, no_content, page, parse_body, plain_name, resource,
    ts, ts_opt,
};
use crate::scim::TOKEN_KIND;
use crate::state::AppState;

const TOKENS_MAX: i64 = 2;
const MAPPINGS_MAX: usize = 200;

fn token_json(r: &sqlx::postgres::PgRow) -> ApiResult<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "prefix": r.try_get::<String, _>("prefix")?,
        "last_four": r.try_get::<String, _>("last_four")?,
        "created_by": r.try_get::<Option<String>, _>("created_by")?,
        "created_at": ts(r.try_get("created_at")?),
        "last_used_at": ts_opt(r.try_get("last_used_at")?),
        "last_used_ip": r.try_get::<Option<String>, _>("last_used_ip")?,
    }))
}

async fn shown(state: &AppState, conn: &mut PgConnection, org_id: &str) -> ApiResult<(i64, Value)> {
    let r = sqlx::query("SELECT * FROM directories WHERE organization_id = $1")
        .bind(org_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let tokens =
        sqlx::query("SELECT * FROM directory_tokens WHERE organization_id = $1 ORDER BY id")
            .bind(org_id)
            .fetch_all(&mut *conn)
            .await?
            .iter()
            .map(token_json)
            .collect::<ApiResult<Vec<_>>>()?;
    let (active, deactivated): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE deactivated_at IS NULL),
                count(*) FILTER (WHERE deactivated_at IS NOT NULL)
         FROM directory_users JOIN organization_members USING (organization_id, user_id)
         WHERE organization_id = $1",
    )
    .bind(org_id)
    .fetch_one(&mut *conn)
    .await?;
    let groups: i64 =
        sqlx::query_scalar("SELECT count(*) FROM directory_groups WHERE organization_id = $1")
            .bind(org_id)
            .fetch_one(&mut *conn)
            .await?;
    let by_hand: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM memberships m JOIN organization_members USING (organization_id, user_id)
            WHERE organization_id = $1 AND role = 'org_admin' AND deactivated_at IS NULL
              AND NOT EXISTS (SELECT 1 FROM directory_users d
                  WHERE d.organization_id = m.organization_id AND d.user_id = m.user_id))",
    )
    .bind(org_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok((
        r.try_get("revision")?,
        json!({
            "id": r.try_get::<String, _>("id")?,
            "organization_id": org_id,
            "created_at": ts(r.try_get("created_at")?),
            "updated_at": ts(r.try_get("updated_at")?),
            "display_name": r.try_get::<String, _>("display_name")?,
            "base_url": state.scim_url(),
            "group_role_mappings": r.try_get::<Value, _>("group_role_mappings")?,
            "tokens": tokens,
            "people": {"active": active, "deactivated": deactivated},
            "groups": groups,
            "only_managed_administrators": !by_hand,
        }),
    ))
}

fn valid_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::validation("/display_name", "1 to 200 characters"));
    }
    plain_name("/display_name", name)?;
    Ok(name.to_string())
}

async fn check_mappings(
    conn: &mut PgConnection,
    org_id: &str,
    mappings: &mut [GroupMapping],
) -> ApiResult<()> {
    if mappings.len() > MAPPINGS_MAX {
        return Err(ApiError::validation(
            "/group_role_mappings",
            format!("at most {MAPPINGS_MAX}"),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, m) in mappings.iter_mut().enumerate() {
        let pointer = format!("/group_role_mappings/{i}/");
        m.group = m.group.trim().to_string();
        if m.group.is_empty() || m.group.chars().count() > 256 {
            return Err(ApiError::validation(
                &format!("{pointer}group"),
                "1 to 256 characters",
            ));
        }
        if !seen.insert(m.group.to_lowercase()) {
            return Err(ApiError::validation(
                &format!("{pointer}group"),
                "one mapping per group",
            ));
        }
        check_grants(conn, org_id, &m.roles, &m.projects, &pointer).await?;
    }
    Ok(())
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let (rev, body) = shown(&state, &mut conn, &org_id).await?;
    Ok(resource(StatusCode::OK, rev, None, None, body))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryInput {
    display_name: String,
    #[serde(default)]
    group_role_mappings: Vec<GroupMapping>,
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut input: DirectoryInput = parse_body(body)?;
    let name = valid_name(&input.display_name)?;
    let mut tx = state.pool.begin().await?;
    check_mappings(&mut tx, &org_id, &mut input.group_role_mappings).await?;
    let id = new_id("dir");
    let created = sqlx::query(
        "INSERT INTO directories (organization_id, id, display_name, group_role_mappings)
         VALUES ($1, $2, $3, $4) ON CONFLICT (organization_id) DO NOTHING",
    )
    .bind(&org_id)
    .bind(&id)
    .bind(&name)
    .bind(json!(input.group_role_mappings))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if created == 0 {
        return Err(ApiError::conflict(
            "directory_exists",
            "The organization already has a directory.",
        ));
    }
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("directory.created", "directory")
            .resource(&id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    let (rev, body) = shown(&state, &mut tx, &org_id).await?;
    tx.commit().await?;
    Ok(resource(
        StatusCode::CREATED,
        rev,
        None,
        Some(format!("/admin/v1/organizations/{org_id}/directory")),
        body,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectoryPatch {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    group_role_mappings: Option<Vec<GroupMapping>>,
}

/// Id and revision of the directory, locked.
async fn locked(conn: &mut PgConnection, org_id: &str) -> ApiResult<(String, i64)> {
    sqlx::query_as("SELECT id, revision FROM directories WHERE organization_id = $1 FOR UPDATE")
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut input: DirectoryPatch = parse_body(body)?;
    let name = input.display_name.as_deref().map(valid_name).transpose()?;
    let mut tx = state.pool.begin().await?;
    let (id, rev) = locked(&mut tx, &org_id).await?;
    check_if_match(&headers, rev)?;
    if let Some(m) = &mut input.group_role_mappings {
        check_mappings(&mut tx, &org_id, m).await?;
    }
    let mappings: Value = sqlx::query_scalar(
        "UPDATE directories SET display_name = COALESCE($2, display_name),
           group_role_mappings = COALESCE($3, group_role_mappings),
           revision = revision + 1, updated_at = now()
         WHERE organization_id = $1 RETURNING group_role_mappings",
    )
    .bind(&org_id)
    .bind(name)
    .bind(input.group_role_mappings.as_ref().map(|m| json!(m)))
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("directory.updated", "directory")
            .resource(&id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    if input.group_role_mappings.is_some() {
        let mappings = stored_mappings(mappings)?;
        let people: Vec<String> = sqlx::query_scalar(
            "SELECT user_id FROM directory_users WHERE organization_id = $1 ORDER BY user_id",
        )
        .bind(&org_id)
        .fetch_all(&mut *tx)
        .await?;
        let author = Author::person(&who);
        for user_id in &people {
            directory::apply_roles(&mut tx, &author, &org_id, user_id, &mappings).await?;
        }
        directory::settle_admins(&mut tx, &author, &org_id).await?;
    }
    let (rev, body) = shown(&state, &mut tx, &org_id).await?;
    tx.commit().await?;
    Ok(resource(StatusCode::OK, rev, None, None, body))
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let (id, rev) = locked(&mut tx, &org_id).await?;
    check_if_match(&headers, rev)?;
    // Tokens, people and groups of the directory go with it; the members stay.
    sqlx::query("DELETE FROM directories WHERE organization_id = $1")
        .bind(&org_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("directory.deleted", "directory")
            .resource(&id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

pub async fn create_token(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    locked(&mut tx, &org_id).await?;
    let have: i64 =
        sqlx::query_scalar("SELECT count(*) FROM directory_tokens WHERE organization_id = $1")
            .bind(&org_id)
            .fetch_one(&mut *tx)
            .await?;
    if have >= TOKENS_MAX {
        return Err(ApiError::conflict(
            "too_many_tokens",
            "A directory has at most two tokens: revoke one first.",
        ));
    }
    let t = new_token(TOKEN_KIND);
    let id = new_id("dtk");
    let row = sqlx::query(
        "INSERT INTO directory_tokens (id, organization_id, token_hash, prefix, last_four, created_by)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
    )
    .bind(&id)
    .bind(&org_id)
    .bind(&t.hash)
    .bind(&t.prefix)
    .bind(&t.last_four)
    .bind(&who.user_id)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("directory_token.created", "directory_token")
            .resource(&id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    tx.commit().await?;
    let mut body = token_json(&row)?;
    body["secret"] = Value::String(t.secret);
    Ok(resource(StatusCode::CREATED, 1, None, None, body))
}

pub async fn revoke_token(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, token_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let n = sqlx::query("DELETE FROM directory_tokens WHERE id = $1 AND organization_id = $2")
        .bind(&token_id)
        .bind(&org_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("directory_token.revoked", "directory_token")
            .resource(&token_id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

pub async fn groups(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let mappings: Value = sqlx::query_scalar(
        "SELECT group_role_mappings FROM directories WHERE organization_id = $1",
    )
    .bind(&org_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(ApiError::not_found)?;
    let mappings = stored_mappings(mappings)?;
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT g.id, g.display_name,
            (SELECT count(*) FROM directory_group_members gm WHERE gm.group_id = g.id)
         FROM directory_groups g WHERE g.organization_id = $1 AND ($2::text IS NULL OR g.id > $2)
         ORDER BY g.id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.0.clone()).collect();
    let items = rows
        .into_iter()
        .map(|(id, name, members)| {
            let mapped = mappings.iter().any(|m| m.names(&name));
            json!({"id": id, "display_name": name, "members": members, "mapped": mapped})
        })
        .collect();
    Ok(Json(page(items, ids, limit)))
}
