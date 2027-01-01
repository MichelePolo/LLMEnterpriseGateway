//! OIDC identity providers of an organization (6.3, ADR-0022). An identity provider logs
//! people only into its organization, only with a verified email in its domains, which
//! must be among the organization's own (docs/spec/admin-api.md#regole-di-sicurezza).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::egress;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    change_reason, check_if_match, no_content, parse_body, plain_name, resource, ts, ts_opt,
};
use crate::idempotency;
use crate::oidc::{self, GOOGLE_ISSUER, IdpConfig};
use crate::state::AppState;

use super::installation::load_settings;
use super::members::{ProjectGrant, check_grants};
use super::orgs::canonical_domain;

const DEFAULT_SCOPES: [&str; 3] = ["openid", "email", "profile"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GroupRoleMapping {
    #[serde(default = "groups")]
    pub claim: String,
    pub value: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub projects: Vec<ProjectGrant>,
}

fn groups() -> String {
    "groups".into()
}

impl GroupRoleMapping {
    /// Whether the verified claims carry this value: a string equal to it, or an array
    /// that contains it.
    pub fn matches(&self, claims: &Value) -> bool {
        match claims.get(&self.claim) {
            Some(Value::String(s)) => s == &self.value,
            Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(&self.value)),
            _ => false,
        }
    }
}

fn secret_context(id: &str) -> String {
    format!("identity_provider:{id}")
}

pub fn idp_json(state: &AppState, r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "kind": r.try_get::<String, _>("kind")?,
        "display_name": r.try_get::<String, _>("display_name")?,
        "issuer": r.try_get::<String, _>("issuer")?,
        "client_id": r.try_get::<String, _>("client_id")?,
        "client_secret": {
            "configured": true,
            "last_four": r.try_get::<String, _>("client_secret_last_four")?,
            "updated_at": ts_opt(r.try_get("client_secret_updated_at")?),
        },
        "scopes": r.try_get::<Value, _>("scopes")?,
        "allowed_email_domains": r.try_get::<Value, _>("allowed_email_domains")?,
        "group_role_mappings": r.try_get::<Value, _>("group_role_mappings")?,
        "enabled": r.try_get::<bool, _>("enabled")?,
        "redirect_uri": state.redirect_uri(),
    }))
}

/// Settings of an identity provider row, with the client secret decrypted.
pub fn idp_config(state: &AppState, r: &PgRow) -> ApiResult<IdpConfig> {
    let id: String = r.try_get("id")?;
    let secret = state
        .vault
        .open(
            &secret_context(&id),
            &r.try_get::<Vec<u8>, _>("client_secret_enc")?,
        )
        .map_err(|_| ApiError::internal())?;
    Ok(IdpConfig {
        organization_id: r.try_get("organization_id")?,
        issuer: r.try_get("issuer")?,
        client_id: r.try_get("client_id")?,
        client_secret: String::from_utf8(secret).map_err(|_| ApiError::internal())?,
        scopes: serde_json::from_value(r.try_get("scopes")?).map_err(|_| ApiError::internal())?,
        id,
    })
}

/// The validated, complete settings of an identity provider.
struct Fields {
    display_name: String,
    client_id: String,
    scopes: Vec<String>,
    allowed_email_domains: Vec<String>,
    group_role_mappings: Vec<GroupRoleMapping>,
    enabled: bool,
}

async fn validate(conn: &mut PgConnection, org_id: &str, f: &mut Fields) -> ApiResult<()> {
    f.display_name = f.display_name.trim().to_string();
    if f.display_name.is_empty() || f.display_name.len() > 200 {
        return Err(ApiError::validation("/display_name", "1 to 200 characters"));
    }
    plain_name("/display_name", &f.display_name)?;
    f.client_id = f.client_id.trim().to_string();
    if f.client_id.is_empty() || f.client_id.len() > 500 {
        return Err(ApiError::validation("/client_id", "1 to 500 characters"));
    }
    if !f.scopes.iter().any(|s| s == "openid") {
        f.scopes.insert(0, "openid".into());
    }
    for (i, s) in f.scopes.iter().enumerate() {
        if s.is_empty() || s.len() > 100 || !s.chars().all(|c| c.is_ascii_graphic()) {
            return Err(ApiError::validation(
                &format!("/scopes/{i}"),
                "a scope token",
            ));
        }
    }
    if f.allowed_email_domains.is_empty() {
        return Err(ApiError::validation(
            "/allowed_email_domains",
            "at least one domain",
        ));
    }
    let owned: Vec<String> = serde_json::from_value(
        sqlx::query_scalar::<_, Value>(
            "SELECT allowed_email_domains FROM organizations WHERE id = $1",
        )
        .bind(org_id)
        .fetch_one(&mut *conn)
        .await?,
    )
    .map_err(|_| ApiError::internal())?;
    for (i, d) in f.allowed_email_domains.iter().enumerate() {
        let pointer = format!("/allowed_email_domains/{i}");
        if !canonical_domain(d) {
            return Err(ApiError::unprocessable(
                "domain_not_canonical",
                format!("{d} is not in canonical form"),
            )
            .field(pointer, "lowercase A-label without trailing dot"));
        }
        if !owned.contains(d) {
            return Err(ApiError::unprocessable(
                "domain_not_allowed",
                format!("{d} is not among the organization's domains"),
            )
            .field(pointer, "ask the installation administrator to assign it"));
        }
    }
    for (i, m) in f.group_role_mappings.iter().enumerate() {
        if m.claim.is_empty() || m.value.is_empty() {
            return Err(ApiError::validation(
                &format!("/group_role_mappings/{i}"),
                "claim and value are required",
            ));
        }
        check_grants(
            conn,
            org_id,
            &m.roles,
            &m.projects,
            &format!("/group_role_mappings/{i}/"),
        )
        .await?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdpInput {
    kind: String,
    display_name: String,
    #[serde(default)]
    issuer: Option<String>,
    client_id: String,
    client_secret: String,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    allowed_email_domains: Vec<String>,
    #[serde(default)]
    group_role_mappings: Vec<GroupRoleMapping>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// Creates an identity provider inside an open transaction. Used by the Admin API and by
/// the first-run setup. Returns the row.
pub async fn insert(
    state: &AppState,
    conn: &mut PgConnection,
    org_id: &str,
    input: Value,
    by_installation_admin: bool,
) -> ApiResult<PgRow> {
    let input: IdpInput = parse_body(input)?;
    let issuer = match input.kind.as_str() {
        "google" => {
            if input
                .issuer
                .as_deref()
                .is_some_and(|i| i.trim_end_matches('/') != GOOGLE_ISSUER)
            {
                return Err(ApiError::validation(
                    "/issuer",
                    "the google kind uses https://accounts.google.com",
                ));
            }
            GOOGLE_ISSUER.to_string()
        }
        "oidc" => input
            .issuer
            .clone()
            .ok_or_else(|| ApiError::validation("/issuer", "required for the oidc kind"))?
            .trim_end_matches('/')
            .to_string(),
        _ => return Err(ApiError::validation("/kind", "google or oidc")),
    };
    oidc::validate_issuer(&issuer)?;
    egress::check(&load_settings(state).await?, org_id, &issuer)
        .await
        .map_err(|e| {
            if e.code == "egress_denied" {
                e.field("/issuer", "destination refused by the egress rules")
            } else {
                ApiError::validation("/issuer", "https URL of the OpenID provider")
            }
        })?;
    if input.client_secret.is_empty() {
        return Err(ApiError::validation("/client_secret", "required"));
    }
    let mut f = Fields {
        display_name: input.display_name,
        client_id: input.client_id,
        scopes: input
            .scopes
            .unwrap_or_else(|| DEFAULT_SCOPES.map(String::from).to_vec()),
        allowed_email_domains: input.allowed_email_domains,
        group_role_mappings: input.group_role_mappings,
        enabled: input.enabled.unwrap_or(true),
    };
    validate(conn, org_id, &mut f).await?;
    let id = new_id("idp");
    let sealed = state
        .vault
        .seal(&secret_context(&id), input.client_secret.as_bytes());
    Ok(sqlx::query(
        "INSERT INTO identity_providers (id, organization_id, kind, display_name, issuer, client_id,
            client_secret_enc, client_secret_last_four, scopes, allowed_email_domains,
            group_role_mappings, enabled, created_by_installation_admin)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING *",
    )
    .bind(&id)
    .bind(org_id)
    .bind(&input.kind)
    .bind(&f.display_name)
    .bind(&issuer)
    .bind(&f.client_id)
    .bind(sealed)
    .bind(last_four(&input.client_secret))
    .bind(json!(f.scopes))
    .bind(json!(f.allowed_email_domains))
    .bind(json!(f.group_role_mappings))
    .bind(f.enabled)
    .bind(by_installation_admin)
    .fetch_one(&mut *conn)
    .await?)
}

fn parse_stored<T: serde::de::DeserializeOwned>(v: Value) -> ApiResult<T> {
    serde_json::from_value(v).map_err(|_| ApiError::internal())
}

fn last_four(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let rows =
        sqlx::query("SELECT * FROM identity_providers WHERE organization_id = $1 ORDER BY id")
            .bind(&org_id)
            .fetch_all(&state.pool)
            .await?;
    let data = rows
        .iter()
        .map(|r| idp_json(&state, r))
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({"data": data})))
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let fingerprint = format!("POST /organizations/{org_id}/identity-providers {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let mut tx = state.pool.begin().await?;
        let row = insert(&state, &mut tx, &org_id, body, who.installation_admin).await?;
        let id: String = row.try_get("id")?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("identity_provider.created", "identity_provider")
                .resource(&id)
                .org(&org_id),
        )
        .await?;
        tx.commit().await?;
        state.config_changed();
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!(
                "/admin/v1/organizations/{org_id}/identity-providers/{id}"
            )),
            idp_json(&state, &row)?,
        ))
    })
    .await
}

async fn lock(conn: &mut PgConnection, org_id: &str, idp_id: &str) -> ApiResult<PgRow> {
    sqlx::query(
        "SELECT * FROM identity_providers WHERE id = $1 AND organization_id = $2 FOR UPDATE",
    )
    .bind(idp_id)
    .bind(org_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(ApiError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, idp_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let row =
        sqlx::query("SELECT * FROM identity_providers WHERE id = $1 AND organization_id = $2")
            .bind(&idp_id)
            .bind(&org_id)
            .fetch_optional(&state.pool)
            .await?
            .ok_or_else(ApiError::not_found)?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        idp_json(&state, &row)?,
    ))
}

/// Refuses to leave the organization without an enabled identity provider when its
/// administrators log in through one (`409 last_identity_provider`).
async fn keep_a_login(conn: &mut PgConnection, org_id: &str, leaving: &str) -> ApiResult<()> {
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM identity_providers WHERE organization_id = $1 AND enabled AND id <> $2",
    )
    .bind(org_id)
    .bind(leaving)
    .fetch_one(&mut *conn)
    .await?;
    if others > 0 {
        return Ok(());
    }
    let admins_use_oidc: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM user_identities ui
            JOIN memberships m ON m.user_id = ui.user_id AND m.organization_id = $1 AND m.role = 'org_admin'
            JOIN organization_members om ON om.user_id = ui.user_id AND om.organization_id = $1
                AND om.deactivated_at IS NULL
            JOIN identity_providers i ON i.id = ui.identity_provider_id AND i.organization_id = $1)",
    )
    .bind(org_id)
    .fetch_one(&mut *conn)
    .await?;
    if admins_use_oidc {
        Err(ApiError::conflict(
            "last_identity_provider",
            "The organization administrators log in through this identity provider; add another one first.",
        ))
    } else {
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdpPatch {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    allowed_email_domains: Option<Vec<String>>,
    #[serde(default)]
    group_role_mappings: Option<Vec<GroupRoleMapping>>,
    #[serde(default)]
    enabled: Option<bool>,
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, idp_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: IdpPatch = parse_body(body)?;
    let mut tx = state.pool.begin().await?;
    let row = lock(&mut tx, &org_id, &idp_id).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let mut f = Fields {
        display_name: input.display_name.unwrap_or(row.try_get("display_name")?),
        client_id: input.client_id.unwrap_or(row.try_get("client_id")?),
        scopes: match input.scopes {
            Some(s) => s,
            None => parse_stored(row.try_get("scopes")?)?,
        },
        allowed_email_domains: match input.allowed_email_domains {
            Some(d) => d,
            None => parse_stored(row.try_get("allowed_email_domains")?)?,
        },
        group_role_mappings: match input.group_role_mappings {
            Some(m) => m,
            None => parse_stored(row.try_get("group_role_mappings")?)?,
        },
        enabled: input.enabled.unwrap_or(row.try_get("enabled")?),
    };
    validate(&mut tx, &org_id, &mut f).await?;
    if !f.enabled {
        keep_a_login(&mut tx, &org_id, &idp_id).await?;
    }
    let (sealed, four): (Vec<u8>, String) = match &input.client_secret {
        Some(s) if s.is_empty() => {
            return Err(ApiError::validation("/client_secret", "must not be empty"));
        }
        Some(s) => (
            state.vault.seal(&secret_context(&idp_id), s.as_bytes()),
            last_four(s),
        ),
        None => (
            row.try_get("client_secret_enc")?,
            row.try_get("client_secret_last_four")?,
        ),
    };
    let updated = sqlx::query(
        "UPDATE identity_providers SET display_name = $2, client_id = $3, client_secret_enc = $4,
            client_secret_last_four = $5,
            client_secret_updated_at = CASE WHEN $6 THEN now() ELSE client_secret_updated_at END,
            scopes = $7, allowed_email_domains = $8, group_role_mappings = $9, enabled = $10,
            revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&idp_id)
    .bind(&f.display_name)
    .bind(&f.client_id)
    .bind(sealed)
    .bind(four)
    .bind(input.client_secret.is_some())
    .bind(json!(f.scopes))
    .bind(json!(f.allowed_email_domains))
    .bind(json!(f.group_role_mappings))
    .bind(f.enabled)
    .fetch_one(&mut *tx)
    .await?;
    if !f.enabled {
        // Sessions created through a disabled provider end now.
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE identity_provider_id = $1 AND revoked_at IS NULL")
            .bind(&idp_id)
            .execute(&mut *tx)
            .await?;
    }
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("identity_provider.updated", "identity_provider")
            .resource(&idp_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    state.oidc.forget(&row.try_get::<String, _>("issuer")?);
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        idp_json(&state, &updated)?,
    ))
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, idp_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = lock(&mut tx, &org_id, &idp_id).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    keep_a_login(&mut tx, &org_id, &idp_id).await?;
    // Sessions go with the provider (ON DELETE CASCADE); identities stay, unbound.
    sqlx::query("DELETE FROM identity_providers WHERE id = $1")
        .bind(&idp_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("identity_provider.deleted", "identity_provider")
            .resource(&idp_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    state.oidc.forget(&row.try_get::<String, _>("issuer")?);
    Ok(no_content(Some(v)))
}
