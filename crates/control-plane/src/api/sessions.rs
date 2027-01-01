//! Open console sessions: who sees them and who closes them (ADR-0068). The cookie is stored
//! only as a hash, so a session is named by its id.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::audit::{self, Event};
use crate::auth::{Credential, OrgRole, Principal, SESSION_IDLE};
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, no_content, page, ts};
use crate::state::AppState;

/// Open sessions of a person ($1), of an organization ($2) or of both, from the latest and
/// before a given id ($3), at most $4. A session is open as `auth::from_session` says.
const OPEN: &str = "SELECT s.id, s.user_id, u.email, u.display_name, s.organization_id,
        i.display_name AS identity_provider, s.created_at, s.last_seen_at, s.expires_at, s.ip,
        s.user_agent
     FROM sessions s JOIN users u ON u.id = s.user_id
     LEFT JOIN identity_providers i ON i.id = s.identity_provider_id
     WHERE s.revoked_at IS NULL AND s.expires_at > now() AND s.last_seen_at > now() - $5
       AND ($1::text IS NULL OR s.user_id = $1) AND ($2::text IS NULL OR s.organization_id = $2)
       AND ($3::text IS NULL OR s.id < $3)
     ORDER BY s.id DESC LIMIT $4";

fn session_json(who: &Principal, r: &PgRow) -> ApiResult<Value> {
    let id: String = r.try_get("id")?;
    let current =
        matches!(&who.credential, Credential::Session { id: current, .. } if *current == id);
    Ok(json!({
        "id": id,
        "user_id": r.try_get::<String, _>("user_id")?,
        "email": r.try_get::<String, _>("email")?,
        "display_name": r.try_get::<String, _>("display_name")?,
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "identity_provider": r.try_get::<Option<String>, _>("identity_provider")?,
        "current": current,
        "created_at": ts(r.try_get("created_at")?),
        "last_seen_at": ts(r.try_get("last_seen_at")?),
        "expires_at": ts(r.try_get("expires_at")?),
        "ip": r.try_get::<Option<String>, _>("ip")?,
        "user_agent": r.try_get::<Option<String>, _>("user_agent")?,
    }))
}

/// Ends open sessions of a person, in one organization or in all, except `keep`. Returns how
/// many.
pub async fn close_all(
    conn: &mut PgConnection,
    user_id: &str,
    org_id: Option<&str>,
    keep: Option<&str>,
) -> ApiResult<u64> {
    Ok(sqlx::query(
        "UPDATE sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL
           AND expires_at > now() AND ($2::text IS NULL OR organization_id = $2)
           AND ($3::text IS NULL OR id <> $3)",
    )
    .bind(user_id)
    .bind(org_id)
    .bind(keep)
    .execute(conn)
    .await?
    .rows_affected())
}

/// Ends one session, of a person, of an organization or of both. Not theirs: 404.
async fn close_one(
    state: &AppState,
    who: &Principal,
    session_id: &str,
    user_id: Option<&str>,
    org_id: Option<&str>,
) -> ApiResult<Response> {
    let mut tx = state.pool.begin().await?;
    let org: String = sqlx::query_scalar(
        "UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL
           AND ($2::text IS NULL OR user_id = $2) AND ($3::text IS NULL OR organization_id = $3)
         RETURNING organization_id",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(org_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    audit::write(
        &mut tx,
        who,
        Event::new("session.revoked", "session")
            .resource(session_id)
            .org(&org),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

/// The organization a caller may look at: a session never sees beyond its own.
fn own_scope(who: &Principal) -> (Option<&str>, Option<&str>) {
    match &who.credential {
        Credential::Session {
            id,
            organization_id,
        } => (Some(organization_id), Some(id)),
        Credential::AccessToken { .. } => (None, None),
    }
}

pub async fn list_own(
    State(state): State<Arc<AppState>>,
    who: Principal,
) -> ApiResult<Json<Value>> {
    let rows = sqlx::query(OPEN)
        .bind(&who.user_id)
        .bind(own_scope(&who).0)
        .bind(None::<String>)
        .bind(200_i64)
        .bind(SESSION_IDLE)
        .fetch_all(&state.pool)
        .await?;
    let data = rows
        .iter()
        .map(|r| session_json(&who, r))
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({ "data": data })))
}

pub async fn close_own(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(session_id): Path<String>,
) -> ApiResult<Response> {
    let org = own_scope(&who).0;
    close_one(&state, &who, &session_id, Some(&who.user_id), org).await
}

pub async fn close_others(
    State(state): State<Arc<AppState>>,
    who: Principal,
) -> ApiResult<Response> {
    let (org, keep) = own_scope(&who);
    let mut tx = state.pool.begin().await?;
    let closed = close_all(&mut tx, &who.user_id, org, keep).await?;
    let details = json!({ "sessions_closed": closed });
    let mut event = Event::new("session.revoked_all", "user")
        .resource(&who.user_id)
        .details(&details);
    event.organization_id = org;
    audit::write(&mut tx, &who, event).await?;
    tx.commit().await?;
    Ok(no_content(None))
}

pub async fn list_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let rows = sqlx::query(OPEN)
        .bind(None::<String>)
        .bind(&org_id)
        .bind(p.after()?)
        .bind(limit + 1)
        .bind(SESSION_IDLE)
        .fetch_all(&state.pool)
        .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows
        .iter()
        .map(|r| session_json(&who, r))
        .collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

pub async fn close_in_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, session_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    close_one(&state, &who, &session_id, None, Some(&org_id)).await
}

pub async fn close_of_member(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, user_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM organization_members WHERE organization_id = $1 AND user_id = $2)",
    )
    .bind(&org_id)
    .bind(&user_id)
    .fetch_one(&mut *tx)
    .await?;
    if !member {
        return Err(ApiError::not_found());
    }
    let closed = close_all(&mut tx, &user_id, Some(&org_id), None).await?;
    let details = json!({ "sessions_closed": closed });
    audit::write(
        &mut tx,
        &who,
        Event::new("session.revoked_all", "user")
            .resource(&user_id)
            .org(&org_id)
            .details(&details),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}
