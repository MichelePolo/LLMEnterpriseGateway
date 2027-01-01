//! Members, roles and invitations of an organization (6.3). Membership is not part of the
//! data plane configuration: writes leave an audit event, not a configuration version.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Event};
use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::crypto::new_id;
use crate::directory::{self, Author};
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, no_content, page, parse_body, resource, ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;

use super::setup::valid_email;

#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectGrant {
    pub project_id: String,
    pub role: String,
}

/// Validates organization roles and project grants of a request.
pub async fn check_grants(
    conn: &mut PgConnection,
    org_id: &str,
    roles: &[String],
    projects: &[ProjectGrant],
    pointer: &str,
) -> ApiResult<()> {
    for (i, r) in roles.iter().enumerate() {
        if !matches!(r.as_str(), "org_admin" | "auditor") {
            return Err(ApiError::validation(
                &format!("{pointer}roles/{i}"),
                "org_admin or auditor",
            ));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for (i, g) in projects.iter().enumerate() {
        if ProjectRole::parse(&g.role).is_none() {
            return Err(ApiError::validation(
                &format!("{pointer}projects/{i}/role"),
                "project_admin, project_member or project_viewer",
            ));
        }
        if !seen.insert(g.project_id.as_str()) {
            return Err(ApiError::validation(
                &format!("{pointer}projects/{i}/project_id"),
                "one role per project",
            ));
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND organization_id = $2)",
        )
        .bind(&g.project_id)
        .bind(org_id)
        .fetch_one(&mut *conn)
        .await?;
        if !exists {
            return Err(ApiError::validation(
                &format!("{pointer}projects/{i}/project_id"),
                "no such project in this organization",
            ));
        }
    }
    Ok(())
}

/// Makes `user_id` a member of `org_id` (if not already) and adds roles and project
/// grants. Existing grants on the same projects are replaced.
pub async fn grant(
    conn: &mut PgConnection,
    org_id: &str,
    user_id: &str,
    roles: &[String],
    projects: &[ProjectGrant],
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(org_id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    for r in roles {
        sqlx::query(
            "INSERT INTO memberships (organization_id, user_id, role) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(org_id)
        .bind(user_id)
        .bind(r)
        .execute(&mut *conn)
        .await?;
    }
    for g in projects {
        sqlx::query(
            "INSERT INTO project_members (organization_id, project_id, user_id, role)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (project_id, user_id) DO UPDATE SET role = EXCLUDED.role",
        )
        .bind(org_id)
        .bind(&g.project_id)
        .bind(user_id)
        .bind(&g.role)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn member_json(
    conn: &mut PgConnection,
    org_id: &str,
    user_id: &str,
) -> ApiResult<(i64, Value)> {
    let r = sqlx::query(
        "SELECT u.id, u.email, u.display_name, u.last_login_at, m.payload_reader, m.deactivated_at,
            m.revision, m.updated_at, EXISTS (SELECT 1 FROM directory_users d
                WHERE d.organization_id = m.organization_id AND d.user_id = m.user_id) AS managed
         FROM organization_members m JOIN users u ON u.id = m.user_id
         WHERE m.organization_id = $1 AND m.user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(ApiError::not_found)?;
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE organization_id = $1 AND user_id = $2 ORDER BY role",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?;
    let projects: Vec<Value> = sqlx::query(
        "SELECT project_id, role FROM project_members WHERE organization_id = $1 AND user_id = $2
         ORDER BY project_id",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|p| json!({"project_id": p.get::<String, _>("project_id"), "role": p.get::<String, _>("role")}))
    .collect();
    // They outlive who created them, who may have kept a copy (ADR-0068).
    let active_keys: Vec<Value> = sqlx::query(
        "SELECT project_id, count(*) AS n FROM api_keys
         WHERE organization_id = $1 AND created_by = $2 AND status <> 'revoked'
           AND (expires_at IS NULL OR expires_at > now())
         GROUP BY project_id ORDER BY project_id",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|k| json!({"project_id": k.get::<String, _>("project_id"), "count": k.get::<i64, _>("n")}))
    .collect();
    let deactivated_at: Option<OffsetDateTime> = r.try_get("deactivated_at")?;
    Ok((
        r.try_get("revision")?,
        json!({
            "user_id": r.try_get::<String, _>("id")?,
            "active": deactivated_at.is_none(),
            "deactivated_at": ts_opt(deactivated_at),
            "managed": r.try_get::<bool, _>("managed")?,
            "active_keys": active_keys,
            "email": r.try_get::<String, _>("email")?,
            "display_name": r.try_get::<String, _>("display_name")?,
            "roles": roles,
            "payload_reader": r.try_get::<bool, _>("payload_reader")?,
            "projects": projects,
            "last_login_at": ts_opt(r.try_get("last_login_at")?),
            "updated_at": ts(r.try_get("updated_at")?),
        }),
    ))
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT user_id FROM organization_members WHERE organization_id = $1
           AND ($2::text IS NULL OR user_id > $2) ORDER BY user_id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let mut conn = state.pool.acquire().await?;
    let mut items = Vec::new();
    for id in &ids {
        items.push(member_json(&mut conn, &org_id, id).await?.1);
    }
    Ok(Json(page(items, ids, limit)))
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, user_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let (rev, body) = member_json(&mut conn, &org_id, &user_id).await?;
    Ok(resource(StatusCode::OK, rev, None, None, body))
}

/// What ended with a deactivation.
pub struct Ended {
    pub sessions: u64,
    pub tokens: u64,
}

/// Takes the access of a member away, for a person who leaves (ADR-0068). Their roles stay,
/// without effect. Their personal tokens are revoked when nothing is left for them to reach:
/// a token belongs to the person, not to the organization.
pub async fn deactivate(conn: &mut PgConnection, org_id: &str, user_id: &str) -> ApiResult<Ended> {
    sqlx::query(
        "UPDATE organization_members SET deactivated_at = now(), payload_reader = false
         WHERE organization_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
    )
    .bind(org_id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    let sessions = super::sessions::close_all(&mut *conn, user_id, Some(org_id), None).await?;
    let tokens = sqlx::query(
        "UPDATE access_tokens SET revoked_at = now(), updated_at = now()
         WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now()
           AND NOT EXISTS (SELECT 1 FROM users WHERE id = $1 AND installation_admin)
           AND NOT EXISTS (SELECT 1 FROM organization_members
                           WHERE user_id = $1 AND deactivated_at IS NULL)",
    )
    .bind(user_id)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(Ended { sessions, tokens })
}

/// A change that only the directory can make.
fn managed() -> ApiError {
    ApiError::conflict(
        "member_managed",
        "The company directory manages this person: make the change there.",
    )
}

/// Refuses a change that leaves the organization without an active administrator.
async fn keep_an_admin(conn: &mut PgConnection, org_id: &str, leaving: &str) -> ApiResult<()> {
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships JOIN organization_members USING (organization_id, user_id)
         WHERE organization_id = $1 AND role = 'org_admin' AND user_id <> $2
           AND deactivated_at IS NULL",
    )
    .bind(org_id)
    .bind(leaving)
    .fetch_one(&mut *conn)
    .await?;
    if others == 0 {
        Err(ApiError::conflict(
            "last_org_admin",
            "The organization would be left without an administrator.",
        ))
    } else {
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MembershipPatch {
    #[serde(default)]
    active: Option<bool>,
    #[serde(default)]
    roles: Option<Vec<String>>,
    #[serde(default)]
    payload_reader: Option<bool>,
    #[serde(default)]
    projects: Option<Vec<ProjectGrant>>,
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, user_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: MembershipPatch = parse_body(body)?;
    let mut tx = state.pool.begin().await?;
    let (rev, was_payload_reader, was_active): (i64, bool, bool) = sqlx::query_as(
        "SELECT revision, payload_reader, deactivated_at IS NULL FROM organization_members
         WHERE organization_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(&org_id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, rev)?;
    check_grants(
        &mut tx,
        &org_id,
        input.roles.as_deref().unwrap_or_default(),
        input.projects.as_deref().unwrap_or_default(),
        "/",
    )
    .await?;
    let active = input.active.unwrap_or(was_active);
    // An urgent exit can be done here too; only the directory takes it back (ADR-0068).
    if (input.roles.is_some() || input.projects.is_some() || (active && !was_active))
        && directory::is_managed(&mut tx, &org_id, &user_id).await?
    {
        return Err(managed());
    }
    if !active && input.payload_reader == Some(true) {
        return Err(ApiError::validation(
            "/payload_reader",
            "a deactivated member reads no payloads",
        ));
    }
    if was_active && !active {
        keep_an_admin(&mut tx, &org_id, &user_id).await?;
    }
    if let Some(roles) = &input.roles {
        if !roles.iter().any(|r| r == "org_admin") {
            keep_an_admin(&mut tx, &org_id, &user_id).await?;
        }
        sqlx::query("DELETE FROM memberships WHERE organization_id = $1 AND user_id = $2")
            .bind(&org_id)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;
    }
    if input.projects.is_some() {
        sqlx::query("DELETE FROM project_members WHERE organization_id = $1 AND user_id = $2")
            .bind(&org_id)
            .bind(&user_id)
            .execute(&mut *tx)
            .await?;
    }
    grant(
        &mut tx,
        &org_id,
        &user_id,
        input.roles.as_deref().unwrap_or_default(),
        input.projects.as_deref().unwrap_or_default(),
    )
    .await?;
    sqlx::query(
        "UPDATE organization_members SET payload_reader = COALESCE($3, payload_reader),
           deactivated_at = CASE WHEN $4 THEN NULL ELSE deactivated_at END,
           revision = revision + 1, updated_at = now()
         WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(&org_id)
    .bind(&user_id)
    .bind(input.payload_reader)
    .bind(active)
    .execute(&mut *tx)
    .await?;
    let ended = if was_active && !active {
        Some(deactivate(&mut tx, &org_id, &user_id).await?)
    } else {
        None
    };
    let reason = change_reason(&headers);
    audit::write(
        &mut tx,
        &who,
        Event::new("member.updated", "membership")
            .resource(&user_id)
            .org(&org_id)
            .reason(reason.as_deref()),
    )
    .await?;
    if active != was_active {
        let details =
            ended.map(|e| json!({"sessions_closed": e.sessions, "tokens_revoked": e.tokens}));
        let mut event = Event::new(
            if active {
                "member.reactivated"
            } else {
                "member.deactivated"
            },
            "membership",
        )
        .resource(&user_id)
        .org(&org_id)
        .reason(reason.as_deref());
        event.details = details.as_ref();
        audit::write(&mut tx, &who, event).await?;
    }
    // Reading payloads opens recorded conversations, so granting or revoking it gets its own
    // action: "who could read payloads, and since when" stays a query on the audit log.
    let now_reader = active && input.payload_reader.unwrap_or(was_payload_reader);
    if now_reader != was_payload_reader {
        let action = if now_reader {
            "member.payload_reader_granted"
        } else {
            "member.payload_reader_revoked"
        };
        audit::write(
            &mut tx,
            &who,
            Event::new(action, "membership")
                .resource(&user_id)
                .org(&org_id)
                .reason(reason.as_deref()),
        )
        .await?;
    }
    directory::settle_admins(&mut tx, &Author::person(&who), &org_id).await?;
    let (rev, body) = member_json(&mut tx, &org_id, &user_id).await?;
    tx.commit().await?;
    Ok(resource(StatusCode::OK, rev, None, None, body))
}

pub async fn remove(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, user_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let rev: i64 = sqlx::query_scalar(
        "SELECT revision FROM organization_members WHERE organization_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(&org_id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, rev)?;
    if directory::is_managed(&mut tx, &org_id, &user_id).await? {
        return Err(managed());
    }
    keep_an_admin(&mut tx, &org_id, &user_id).await?;
    sqlx::query("DELETE FROM organization_members WHERE organization_id = $1 AND user_id = $2")
        .bind(&org_id)
        .bind(&user_id)
        .execute(&mut *tx)
        .await?;
    // Their console sessions in this organization end now.
    super::sessions::close_all(&mut tx, &user_id, Some(&org_id), None).await?;
    audit::write(
        &mut tx,
        &who,
        Event::new("member.removed", "membership")
            .resource(&user_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nomination {
    email: String,
}

/// The installation administrator gives an organization an administrator (ADR-0009): a way out
/// when it is left without one.
pub async fn nominate_admin(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_installation_admin()?;
    let input: Nomination = parse_body(body)?;
    let email = input.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::validation("/email", "not an email address"));
    }
    let admin = ["org_admin".to_string()];
    let mut tx = state.pool.begin().await?;
    if !owns_domain(&mut tx, &org_id, &email)
        .await?
        .ok_or_else(ApiError::not_found)?
    {
        return Err(domain_not_allowed());
    }
    let member: Option<(String, bool)> = sqlx::query_as(
        "SELECT m.user_id, m.deactivated_at IS NULL
         FROM organization_members m JOIN users u ON u.id = m.user_id
         WHERE m.organization_id = $1 AND u.email = $2 FOR UPDATE OF m",
    )
    .bind(&org_id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;
    let (outcome, kind, id) = match member {
        Some((_, false)) => {
            return Err(ApiError::conflict(
                "member_deactivated",
                "This person was deactivated in the organization: nominate somebody else.",
            ));
        }
        Some((user_id, true)) => {
            if directory::is_managed(&mut tx, &org_id, &user_id).await? {
                return Err(managed());
            }
            grant(&mut tx, &org_id, &user_id, &admin, &[]).await?;
            directory::touch(&mut tx, &org_id, &user_id).await?;
            ("granted", "membership", user_id)
        }
        None => {
            sqlx::query(
                "UPDATE invitations SET status = 'cancelled', updated_at = now()
                 WHERE organization_id = $1 AND email = $2 AND status = 'pending'",
            )
            .bind(&org_id)
            .bind(&email)
            .execute(&mut *tx)
            .await?;
            let id = new_id("inv");
            sqlx::query(
                "INSERT INTO invitations (id, organization_id, email, roles, projects, expires_at, created_by)
                 VALUES ($1, $2, $3, $4, '[]'::jsonb, $5, $6)",
            )
            .bind(&id)
            .bind(&org_id)
            .bind(&email)
            .bind(json!(admin))
            .bind(OffsetDateTime::now_utc() + Duration::days(14))
            .bind(&who.user_id)
            .execute(&mut *tx)
            .await?;
            ("invited", "invitation", id)
        }
    };
    let reason = change_reason(&headers);
    let answer = json!({"email": email, "outcome": outcome});
    audit::write(
        &mut tx,
        &who,
        Event::new("organization.administrator_nominated", kind)
            .resource(&id)
            .org(&org_id)
            .reason(reason.as_deref())
            .details(&answer),
    )
    .await?;
    directory::settle_admins(&mut tx, &Author::person(&who), &org_id).await?;
    tx.commit().await?;
    Ok(Json(answer))
}

// ------------------------------------------------------------- invitations

fn invitation_json(r: &sqlx::postgres::PgRow) -> ApiResult<Value> {
    let mut status: String = r.try_get("status")?;
    let expires_at: OffsetDateTime = r.try_get("expires_at")?;
    if status == "pending" && expires_at <= OffsetDateTime::now_utc() {
        status = "expired".into();
    }
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "email": r.try_get::<String, _>("email")?,
        "roles": r.try_get::<Value, _>("roles")?,
        "projects": r.try_get::<Value, _>("projects")?,
        "status": status,
        "expires_at": ts(expires_at),
        "created_by": r.try_get::<Option<String>, _>("created_by")?,
        "created_at": ts(r.try_get("created_at")?),
    }))
}

#[derive(Deserialize)]
pub struct InvitationFilter {
    #[serde(flatten)]
    page: PageParams,
    status: Option<String>,
}

pub async fn list_invitations(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(f): Query<InvitationFilter>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = f.page.limit()?;
    let rows = sqlx::query(
        "SELECT * FROM invitations WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2)
         ORDER BY id LIMIT $3",
    )
    .bind(&org_id)
    .bind(f.page.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let mut ids = Vec::new();
    let mut items = Vec::new();
    for r in &rows {
        let inv = invitation_json(r)?;
        if f.status.as_deref().is_none_or(|s| inv["status"] == s) {
            ids.push(r.get::<String, _>("id"));
            items.push(inv);
        }
    }
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvitationInput {
    email: String,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    projects: Vec<ProjectGrant>,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

/// Domain of an email, lowercase.
pub fn email_domain(email: &str) -> &str {
    email.rsplit_once('@').map(|(_, d)| d).unwrap_or_default()
}

/// Whether the domain of `email` belongs to the organization; `None` without the organization.
pub async fn owns_domain(
    conn: &mut PgConnection,
    org_id: &str,
    email: &str,
) -> ApiResult<Option<bool>> {
    Ok(
        sqlx::query_scalar("SELECT allowed_email_domains ? $2 FROM organizations WHERE id = $1")
            .bind(org_id)
            .bind(email_domain(email))
            .fetch_optional(conn)
            .await?,
    )
}

fn domain_not_allowed() -> ApiError {
    ApiError::unprocessable(
        "domain_not_allowed",
        "The email domain is not among the organization's domains.",
    )
    .field("/email", "domain not owned by the organization")
}

pub async fn create_invitation(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let fingerprint = format!("POST /organizations/{org_id}/invitations {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: InvitationInput = parse_body(body)?;
        let email = input.email.trim().to_lowercase();
        if !valid_email(&email) {
            return Err(ApiError::validation("/email", "not an email address"));
        }
        let days = input.expires_in_days.unwrap_or(14);
        if !(1..=90).contains(&days) {
            return Err(ApiError::validation("/expires_in_days", "between 1 and 90"));
        }
        let mut tx = state.pool.begin().await?;
        check_grants(&mut tx, &org_id, &input.roles, &input.projects, "/").await?;
        // Only an identity provider of this organization can accept the invitation, and
        // it admits only the organization's domains.
        if owns_domain(&mut tx, &org_id, &email).await? != Some(true) {
            return Err(domain_not_allowed());
        }
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM organization_members m JOIN users u ON u.id = m.user_id
             WHERE m.organization_id = $1 AND u.email = $2)",
        )
        .bind(&org_id)
        .bind(&email)
        .fetch_one(&mut *tx)
        .await?;
        if member {
            return Err(ApiError::conflict("already_member", "This person is already a member."));
        }
        // An expired pending invitation gives way to the new one.
        sqlx::query(
            "UPDATE invitations SET status = 'cancelled', updated_at = now()
             WHERE organization_id = $1 AND email = $2 AND status = 'pending' AND expires_at <= now()",
        )
        .bind(&org_id)
        .bind(&email)
        .execute(&mut *tx)
        .await?;
        let id = new_id("inv");
        let row = sqlx::query(
            "INSERT INTO invitations (id, organization_id, email, roles, projects, expires_at, created_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (organization_id, email) WHERE status = 'pending' DO NOTHING RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(&email)
        .bind(json!(input.roles))
        .bind(json!(input.projects))
        .bind(OffsetDateTime::now_utc() + Duration::days(days))
        .bind(&who.user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::conflict("invitation_pending", "A pending invitation for this email exists."))?;
        audit::write(
            &mut tx,
            &who,
            Event::new("invitation.created", "invitation").resource(&id).org(&org_id),
        )
        .await?;
        tx.commit().await?;
        Ok(resource(
            StatusCode::CREATED,
            1,
            None,
            Some(format!("/admin/v1/organizations/{org_id}/invitations/{id}")),
            invitation_json(&row)?,
        ))
    })
    .await
}

pub async fn cancel_invitation(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, invitation_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let n = sqlx::query(
        "UPDATE invitations SET status = 'cancelled', updated_at = now()
         WHERE id = $1 AND organization_id = $2 AND status = 'pending'",
    )
    .bind(&invitation_id)
    .bind(&org_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    audit::write(
        &mut tx,
        &who,
        Event::new("invitation.cancelled", "invitation")
            .resource(&invitation_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

/// Accepts the pending invitation of `email` in `org_id`, if any: membership with the
/// invited roles, bound to the user (and so to their identity), not to the email.
/// Returns the invitation id.
pub async fn accept_invitation(
    conn: &mut PgConnection,
    org_id: &str,
    user_id: &str,
    email: &str,
) -> ApiResult<Option<String>> {
    let Some(row) = sqlx::query(
        "SELECT id, roles, projects FROM invitations
         WHERE organization_id = $1 AND email = $2 AND status = 'pending' AND expires_at > now()
         FOR UPDATE",
    )
    .bind(org_id)
    .bind(email)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let id: String = row.try_get("id")?;
    let roles: Vec<String> =
        serde_json::from_value(row.try_get("roles")?).map_err(|_| ApiError::internal())?;
    let projects: Vec<ProjectGrant> =
        serde_json::from_value(row.try_get("projects")?).map_err(|_| ApiError::internal())?;
    // Projects archived or deleted since the invitation are skipped.
    let mut live = Vec::new();
    for g in projects {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND organization_id = $2)",
        )
        .bind(&g.project_id)
        .bind(org_id)
        .fetch_one(&mut *conn)
        .await?;
        if exists {
            live.push(g);
        }
    }
    grant(conn, org_id, user_id, &roles, &live).await?;
    sqlx::query(
        "UPDATE invitations SET status = 'accepted', accepted_by = $2, updated_at = now() WHERE id = $1",
    )
    .bind(&id)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    Ok(Some(id))
}
