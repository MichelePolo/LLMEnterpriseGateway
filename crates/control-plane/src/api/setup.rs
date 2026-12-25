//! First-run setup (ADR-0009, ADR-0019): one-time token from the logs, first
//! administrator, `default` organization and project, first access token.

use std::sync::Arc;

use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::access::Limit;
use crate::audit::{self, Change, Event};
use crate::auth::{RequestMeta, bearer};
use crate::crypto::{hash_token, new_id, new_token};
use crate::error::{ApiError, ApiResult};
use crate::http::{parse_body, plain_name, resource};
use crate::state::AppState;

use super::me::{access_token_json, insert_access_token};

pub const SETUP_TOKEN_PREFIX: &str = "lgw_setup_";

pub async fn status(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let done: Option<bool> =
        sqlx::query_scalar("SELECT setup_completed_at IS NOT NULL FROM installation")
            .fetch_optional(&state.pool)
            .await?;
    Ok(Json(json!({"required": !done.unwrap_or(false)})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupRequest {
    administrator: Administrator,
    #[serde(default)]
    organization_name: Option<String>,
    #[serde(default)]
    identity_provider: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Administrator {
    email: String,
    #[serde(default)]
    display_name: Option<String>,
}

/// Raw bearer token and request facts, without looking up an access token.
pub struct SetupCaller {
    token: Option<String>,
    meta: RequestMeta,
}

impl<S: Send + Sync> FromRequestParts<S> for SetupCaller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> ApiResult<Self> {
        Ok(Self {
            token: bearer(parts).map(str::to_string),
            meta: RequestMeta::from_parts(parts),
        })
    }
}

/// Run a rough email check: the identity provider (6.3) is what really proves an address.
pub fn valid_email(email: &str) -> bool {
    let mut parts = email.split('@');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(l), Some(d), None) if !l.is_empty() && d.contains('.') && !d.starts_with('.') && !email.contains(char::is_whitespace)
    )
}

pub async fn complete(
    State(state): State<Arc<AppState>>,
    caller: SetupCaller,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    state.access.check(Limit::Setup, caller.meta.client)?;
    let req: SetupRequest = parse_body(body)?;
    let token = caller
        .token
        .filter(|t| t.starts_with(SETUP_TOKEN_PREFIX))
        .ok_or_else(ApiError::unauthorized)?;
    let email = req.administrator.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::validation(
            "/administrator/email",
            "not an email address",
        ));
    }
    // With an identity provider, its domains become the default organization's, and the
    // administrator must be able to log in through it.
    let idp_domains: Option<Vec<String>> = match &req.identity_provider {
        Some(idp) => {
            let domains: Vec<String> = idp
                .get("allowed_email_domains")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            if !domains
                .iter()
                .any(|d| d == super::members::email_domain(&email))
            {
                return Err(ApiError::validation(
                    "/administrator/email",
                    "must be in identity_provider.allowed_email_domains",
                ));
            }
            Some(domains)
        }
        None => None,
    };
    let org_name = req.organization_name.unwrap_or_else(|| "default".into());
    if org_name.trim().is_empty() || org_name.len() > 200 {
        return Err(ApiError::validation(
            "/organization_name",
            "1 to 200 characters",
        ));
    }
    plain_name("/organization_name", &org_name)?;
    if let Some(display_name) = &req.administrator.display_name {
        plain_name("/administrator/display_name", display_name)?;
    }

    let mut tx = state.pool.begin().await?;
    let row = sqlx::query("SELECT setup_token_hash, setup_completed_at IS NOT NULL AS done FROM installation FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    if row.try_get::<bool, _>("done")? {
        return Err(ApiError::conflict(
            "setup_completed",
            "Setup has already been completed.",
        ));
    }
    let expected: Option<String> = row.try_get("setup_token_hash")?;
    if expected.as_deref() != Some(hash_token(&token).as_str()) {
        return Err(ApiError::unauthorized());
    }

    let user_id = new_id("usr");
    let org_id = new_id("org");
    let project_id = new_id("prj");
    let display_name = req
        .administrator
        .display_name
        .unwrap_or_else(|| email.split('@').next().unwrap_or("admin").to_string());
    sqlx::query(
        "INSERT INTO users (id, email, display_name, installation_admin) VALUES ($1, $2, $3, true)",
    )
    .bind(&user_id)
    .bind(&email)
    .bind(&display_name)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO organizations (id, name, slug, is_default) VALUES ($1, $2, 'default', true)",
    )
    .bind(&org_id)
    .bind(org_name.trim())
    .execute(&mut *tx)
    .await?;
    super::members::grant(&mut tx, &org_id, &user_id, &["org_admin".into()], &[]).await?;
    let mut idp_id = None;
    if let (Some(idp), Some(domains)) = (req.identity_provider, idp_domains) {
        for (i, d) in domains.iter().enumerate() {
            if !super::orgs::canonical_domain(d) {
                return Err(ApiError::unprocessable(
                    "domain_not_canonical",
                    format!("{d} is not in canonical form"),
                )
                .field(
                    format!("/identity_provider/allowed_email_domains/{i}"),
                    "lowercase A-label without trailing dot",
                ));
            }
        }
        sqlx::query("UPDATE organizations SET allowed_email_domains = $2 WHERE id = $1")
            .bind(&org_id)
            .bind(json!(domains))
            .execute(&mut *tx)
            .await?;
        let row = super::identity_providers::insert(&state, &mut tx, &org_id, idp, true).await?;
        idp_id = Some(row.try_get::<String, _>("id")?);
    }
    sqlx::query("INSERT INTO projects (id, organization_id, name, slug, is_default) VALUES ($1, $2, 'default', 'default', true)")
        .bind(&project_id)
        .bind(&org_id)
        .execute(&mut *tx)
        .await?;
    let t = new_token(super::me::ACCESS_TOKEN_KIND);
    let token_row = insert_access_token(&mut tx, &user_id, "setup", 90, &t).await?;
    sqlx::query("UPDATE installation SET setup_token_hash = NULL, setup_completed_at = now()")
        .execute(&mut *tx)
        .await?;

    let actor = json!({"type": "setup", "id": null, "email": null});
    let mut created = vec![
        ("organization", org_id.as_str(), "organization.created"),
        ("project", project_id.as_str(), "project.created"),
    ];
    if let Some(id) = &idp_id {
        created.push((
            "identity_provider",
            id.as_str(),
            "identity_provider.created",
        ));
    }
    for (rtype, rid, action) in created {
        audit::config_change_as(
            &mut tx,
            &actor,
            None,
            Some("first-run setup"),
            Change::Created,
            Event::new(action, rtype).resource(rid).org(&org_id),
        )
        .await?;
    }
    audit::write_as(
        &mut tx,
        &actor,
        None,
        Event::new("setup.completed", "installation").resource(&user_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    tracing::info!(user = %user_id, request_id = %caller.meta.request_id, "first-run setup completed");

    let mut token_json = access_token_json(&token_row)?;
    token_json["secret"] = Value::String(t.secret);
    Ok(resource(
        StatusCode::CREATED,
        1,
        None,
        None,
        json!({
            "organization_id": org_id,
            "project_id": project_id,
            "administrator_id": user_id,
            "access_token": token_json,
            "identity_provider_id": idp_id,
            "login_url": idp_id.as_ref().map(|_| format!("{}/login", state.public_url.trim_end_matches('/'))),
        }),
    ))
}
