//! Organizations and projects (ADR-0004, ADR-0009).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::crypto::new_id;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, no_content, page, parse_body,
    plain_name, resource, ts,
};
use crate::idempotency;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrgSettings {
    #[serde(default = "yes")]
    pub members_can_create_keys: bool,
    #[serde(default)]
    pub disclose_deployment_header: bool,
    /// The console chat (ADR-0036); on by default.
    #[serde(default = "yes")]
    pub chat_enabled: bool,
    /// ISO 4217 currency of price lists, budgets and costs.
    #[serde(default = "usd")]
    pub currency: String,
}

fn yes() -> bool {
    true
}

fn usd() -> String {
    "USD".into()
}

/// Three uppercase ASCII letters (ISO 4217 shape).
pub fn valid_currency(c: &str) -> bool {
    c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase())
}

/// Currency of an organization.
pub async fn currency_of(conn: &mut sqlx::PgConnection, org_id: &str) -> ApiResult<String> {
    let v: Option<Value> = sqlx::query_scalar("SELECT settings FROM organizations WHERE id = $1")
        .bind(org_id)
        .fetch_optional(conn)
        .await?;
    let v = v.ok_or_else(ApiError::not_found)?;
    let s: OrgSettings = serde_json::from_value(v).map_err(|_| ApiError::internal())?;
    Ok(s.currency)
}

/// Lowercase letters, digits and dashes, at most 63, starting with a letter or digit.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_end_matches('-').chars().take(63).collect();
    if out.is_empty() { "org".into() } else { out }
}

pub fn valid_slug(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 63
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Canonical form only (docs/spec/admin-api.md): lowercase ASCII (IDNA A-labels), no
/// trailing dot, at least two labels.
pub fn canonical_domain(d: &str) -> bool {
    !d.ends_with('.')
        && d.contains('.')
        && d.len() <= 253
        && d.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

pub fn org_json(r: &PgRow) -> ApiResult<Value> {
    let settings: OrgSettings =
        serde_json::from_value(r.try_get("settings")?).map_err(|_| ApiError::internal())?;
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "name": r.try_get::<String, _>("name")?,
        "slug": r.try_get::<String, _>("slug")?,
        "status": r.try_get::<String, _>("status")?,
        "is_default": r.try_get::<bool, _>("is_default")?,
        "allowed_email_domains": r.try_get::<Value, _>("allowed_email_domains")?,
        "settings": settings,
    }))
}

pub async fn list_orgs(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    let limit = p.limit()?;
    // The installation administrator manages every organization; others see theirs.
    let rows = sqlx::query(
        "SELECT o.* FROM organizations o
         WHERE ($1 OR EXISTS (SELECT 1 FROM memberships m JOIN organization_members USING (organization_id, user_id)
                           WHERE organization_id = o.id AND user_id = $2 AND deactivated_at IS NULL))
           AND ($3::text IS NULL OR o.id > $3)
         ORDER BY o.id LIMIT $4",
    )
    .bind(who.installation_admin)
    .bind(&who.user_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(org_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrgInput {
    name: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    allowed_email_domains: Vec<String>,
}

pub async fn create_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let fingerprint = format!("POST /organizations {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: OrgInput = parse_body(body)?;
        let name = input.name.trim();
        if name.is_empty() || name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &input.name)?;
        let slug = input.slug.unwrap_or_else(|| slugify(name));
        if !valid_slug(&slug) {
            return Err(ApiError::validation("/slug", "lowercase letters, digits and dashes"));
        }
        for (i, d) in input.allowed_email_domains.iter().enumerate() {
            if !canonical_domain(d) {
                return Err(ApiError::unprocessable("domain_not_canonical", format!("{d} is not in canonical form"))
                    .field(format!("/allowed_email_domains/{i}"), "lowercase A-label without trailing dot"));
            }
        }
        let mut tx = state.pool.begin().await?;
        for d in &input.allowed_email_domains {
            let claimed: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM organizations WHERE allowed_email_domains ? $1)",
            )
            .bind(d)
            .fetch_one(&mut *tx)
            .await?;
            if claimed {
                return Err(ApiError::conflict("domain_claimed", format!("{d} belongs to another organization")));
            }
        }
        let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM organizations WHERE slug = $1)")
            .bind(&slug)
            .fetch_one(&mut *tx)
            .await?;
        if taken {
            return Err(ApiError::conflict("slug_taken", "Another organization uses this slug."));
        }
        let id = new_id("org");
        let row = sqlx::query(
            "INSERT INTO organizations (id, name, slug, allowed_email_domains) VALUES ($1, $2, $3, $4) RETURNING *",
        )
        .bind(&id)
        .bind(name)
        .bind(&slug)
        .bind(json!(input.allowed_email_domains))
        .fetch_one(&mut *tx)
        .await?;
        // The creator is the first administrator of the new organization, and the audit
        // says so; they can invite others and then leave.
        super::members::grant(&mut tx, &id, &who.user_id, &["org_admin".into()], &[]).await?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("organization.created", "organization").resource(&id).org(&id),
        )
        .await?;
        audit::write(
            &mut tx,
            &who,
            Event::new("membership.created", "membership").resource(&who.user_id).org(&id),
        )
        .await?;
        tx.commit().await?;
        Ok(resource(StatusCode::CREATED, 1, Some(v), Some(format!("/admin/v1/organizations/{id}")), org_json(&row)?))
    })
    .await
}

async fn fetch_org(state: &AppState, org_id: &str) -> ApiResult<PgRow> {
    sqlx::query("SELECT * FROM organizations WHERE id = $1")
        .bind(org_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    if !who.installation_admin {
        who.require_org(&state, &org_id, OrgRole::Member).await?;
    }
    let row = fetch_org(&state, &org_id).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        org_json(&row)?,
    ))
}

pub async fn patch_org(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    let obj = patch
        .as_object()
        .ok_or_else(|| ApiError::validation("", "expected a JSON object"))?;
    for k in obj.keys() {
        if !matches!(k.as_str(), "name" | "status" | "settings") {
            return Err(ApiError::validation(&format!("/{k}"), "unknown field"));
        }
    }
    // ADR-0009: the installation administrator disables organizations; the rest is the
    // organization administrator's.
    let only_status = obj.keys().all(|k| k == "status");
    if obj.contains_key("status") {
        who.require_installation_admin()?;
    }
    if !(only_status && who.installation_admin) {
        who.require_org(&state, &org_id, OrgRole::Admin).await?;
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query("SELECT * FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(&org_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let current = org_json(&row)?;
    let mut target = json!({
        "name": current["name"],
        "status": current["status"],
        "settings": current["settings"],
    });
    merge_patch(&mut target, &patch);
    let name = target["name"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    if name.is_empty() || name.len() > 200 {
        return Err(ApiError::validation("/name", "1 to 200 characters"));
    }
    plain_name("/name", target["name"].as_str().unwrap_or_default())?;
    let status = target["status"].as_str().unwrap_or_default().to_string();
    if !matches!(status.as_str(), "active" | "disabled") {
        return Err(ApiError::validation("/status", "active or disabled"));
    }
    let settings: OrgSettings = parse_body(target["settings"].take())?;
    if !valid_currency(&settings.currency) {
        return Err(ApiError::validation(
            "/settings/currency",
            "an ISO 4217 code such as EUR or USD",
        ));
    }
    let old_currency = current["settings"]["currency"].as_str().unwrap_or("USD");
    if settings.currency != old_currency
        && crate::api::pricing::currency_in_use(&mut tx, &org_id).await?
    {
        return Err(ApiError::conflict(
            "currency_in_use",
            "Price lists or budgets of this organization already use its currency.",
        ));
    }
    let updated = sqlx::query(
        "UPDATE organizations SET name = $2, status = $3, settings = $4, revision = revision + 1,
         updated_at = now() WHERE id = $1 RETURNING *",
    )
    .bind(&org_id)
    .bind(&name)
    .bind(&status)
    .bind(serde_json::to_value(&settings).map_err(|_| ApiError::internal())?)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("organization.updated", "organization")
            .resource(&org_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    let body = org_json(&updated)?;
    // Re-read the revision after the config version bump touched nothing on this row.
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        body,
    ))
}

// ---------------------------------------------------------------- projects

fn project_json(r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "name": r.try_get::<String, _>("name")?,
        "slug": r.try_get::<String, _>("slug")?,
        "description": r.try_get::<Option<String>, _>("description")?,
        "status": r.try_get::<String, _>("status")?,
        "is_default": r.try_get::<bool, _>("is_default")?,
    }))
}

pub async fn list_projects(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    let access = who.require_org(&state, &org_id, OrgRole::Member).await?;
    let limit = p.limit()?;
    // Everyone sees the projects they have a role on; organization administrators and
    // auditors see them all.
    let visible: Option<Vec<String>> = (!access.is_admin() && !access.is_auditor())
        .then(|| access.projects.keys().cloned().collect());
    let rows = sqlx::query(
        "SELECT * FROM projects WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2)
           AND ($4::text[] IS NULL OR id = ANY($4))
         ORDER BY id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .bind(visible)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(project_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectInput {
    name: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

pub async fn create_project(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let fingerprint = format!("POST /organizations/{org_id}/projects {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: ProjectInput = parse_body(body)?;
        let name = input.name.trim();
        if name.is_empty() || name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &input.name)?;
        let slug = input.slug.unwrap_or_else(|| slugify(name));
        if !valid_slug(&slug) {
            return Err(ApiError::validation("/slug", "lowercase letters, digits and dashes"));
        }
        let id = new_id("prj");
        let mut tx = state.pool.begin().await?;
        let row = sqlx::query(
            "INSERT INTO projects (id, organization_id, name, slug, description) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (organization_id, slug) DO NOTHING RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(name)
        .bind(&slug)
        .bind(&input.description)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| ApiError::conflict("slug_taken", "Another project of this organization uses this slug."))?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("project.created", "project").resource(&id).org(&org_id).project(&id),
        )
        .await?;
        tx.commit().await?;
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!("/admin/v1/organizations/{org_id}/projects/{id}")),
            project_json(&row)?,
        ))
    })
    .await
}

pub async fn fetch_project(state: &AppState, org_id: &str, project_id: &str) -> ApiResult<PgRow> {
    sqlx::query("SELECT * FROM projects WHERE id = $1 AND organization_id = $2")
        .bind(project_id)
        .bind(org_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get_project(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, project_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Viewer)
        .await?;
    let row = fetch_project(&state, &org_id, &project_id).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        project_json(&row)?,
    ))
}

pub async fn patch_project(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id)): Path<(String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_project(&state, &org_id, &project_id, ProjectRole::Admin)
        .await?;
    let mut tx = state.pool.begin().await?;
    let row =
        sqlx::query("SELECT * FROM projects WHERE id = $1 AND organization_id = $2 FOR UPDATE")
            .bind(&project_id)
            .bind(&org_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let current = project_json(&row)?;
    let mut target = json!({"name": current["name"], "description": current["description"]});
    merge_patch(&mut target, &patch);
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ProjectPatch {
        name: String,
        #[serde(default)]
        description: Option<String>,
    }
    let p: ProjectPatch = parse_body(target)?;
    if p.name.trim().is_empty() || p.name.len() > 200 {
        return Err(ApiError::validation("/name", "1 to 200 characters"));
    }
    plain_name("/name", &p.name)?;
    let updated = sqlx::query(
        "UPDATE projects SET name = $2, description = $3, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&project_id)
    .bind(p.name.trim())
    .bind(&p.description)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("project.updated", "project")
            .resource(&project_id)
            .org(&org_id)
            .project(&project_id),
    )
    .await?;
    tx.commit().await?;
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        project_json(&updated)?,
    ))
}

/// Archives the project: its keys stop working with the next snapshot.
pub async fn delete_project(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, project_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query("SELECT revision, is_default, status FROM projects WHERE id = $1 AND organization_id = $2 FOR UPDATE")
        .bind(&project_id)
        .bind(&org_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, row.try_get("revision")?)?;
    if row.try_get::<bool, _>("is_default")? {
        return Err(ApiError::conflict(
            "default_project",
            "The default project cannot be deleted.",
        ));
    }
    if row.try_get::<String, _>("status")? == "archived" {
        return Err(ApiError::not_found());
    }
    sqlx::query("UPDATE projects SET status = 'archived', revision = revision + 1, updated_at = now() WHERE id = $1")
        .bind(&project_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("project.deleted", "project")
            .resource(&project_id)
            .org(&org_id)
            .project(&project_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}

// ------------------------------------------------------------ email domains

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailDomainsInput {
    allowed_email_domains: Vec<String>,
}

/// Replaces the domains of an organization. Reserved to the installation administrator:
/// domains decide whom the organization's identity providers may log in.
pub async fn set_email_domains(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_installation_admin()?;
    let input: EmailDomainsInput = parse_body(body)?;
    let mut seen = std::collections::HashSet::new();
    for (i, d) in input.allowed_email_domains.iter().enumerate() {
        let pointer = format!("/allowed_email_domains/{i}");
        if !canonical_domain(d) {
            return Err(ApiError::unprocessable(
                "domain_not_canonical",
                format!("{d} is not in canonical form"),
            )
            .field(pointer, "lowercase A-label without trailing dot"));
        }
        if !seen.insert(d.as_str()) {
            return Err(ApiError::validation(&pointer, "duplicate domain"));
        }
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query("SELECT * FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(&org_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(ApiError::not_found)?;
    check_if_match(&headers, row.try_get("revision")?)?;
    for d in &input.allowed_email_domains {
        let claimed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM organizations WHERE id <> $1 AND allowed_email_domains ? $2)",
        )
        .bind(&org_id)
        .bind(d)
        .fetch_one(&mut *tx)
        .await?;
        if claimed {
            return Err(ApiError::conflict(
                "domain_claimed",
                format!("{d} belongs to another organization"),
            ));
        }
    }
    let used: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT d FROM identity_providers, jsonb_array_elements_text(allowed_email_domains) AS d
         WHERE organization_id = $1 ORDER BY d",
    )
    .bind(&org_id)
    .fetch_all(&mut *tx)
    .await?;
    if let Some(d) = used
        .iter()
        .find(|d| !input.allowed_email_domains.contains(d))
    {
        return Err(ApiError::conflict(
            "domain_in_use",
            format!("{d} is used by an identity provider of the organization"),
        ));
    }
    let updated = sqlx::query(
        "UPDATE organizations SET allowed_email_domains = $2, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&org_id)
    .bind(json!(input.allowed_email_domains))
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("organization.email_domains_updated", "organization")
            .resource(&org_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        org_json(&updated)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_domains() {
        assert_eq!(slugify("Acme  S.p.A."), "acme-s-p-a");
        assert!(valid_slug(&slugify("Ünïcode Org")));
        assert!(canonical_domain("example.it"));
        assert!(!canonical_domain("Example.it"));
        assert!(!canonical_domain("example.it."));
        assert!(!canonical_domain("bücher.de"));
    }
}
