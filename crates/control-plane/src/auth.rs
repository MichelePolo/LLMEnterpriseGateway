//! Who is calling. In 6.1 the Admin API accepts personal access tokens (ADR-0019); OIDC
//! login arrives in 6.3. Roles are checked here, close to the data they protect.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header;
use axum::http::request::Parts;
use serde_json::{Value, json};
use sqlx::Row;
use time::OffsetDateTime;

use crate::audit;
use crate::crypto::hash_token;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const ACCESS_TOKEN_PREFIX: &str = "lgw_adm_";

/// The authenticated user of a request, with the request facts that go into the audit.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user_id: String,
    pub email: String,
    pub installation_admin: bool,
    /// The access token used for this request.
    pub token_id: String,
    pub token_expires_at: OffsetDateTime,
    pub meta: RequestMeta,
}

#[derive(Debug, Clone, Default)]
pub struct RequestMeta {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: String,
}

impl RequestMeta {
    pub fn from_parts(parts: &Parts) -> Self {
        Self {
            ip: parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip().to_string()),
            user_agent: parts
                .headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.chars().take(300).collect()),
            request_id: uuid::Uuid::now_v7().to_string(),
        }
    }
}

/// The bearer token of a request, if any.
pub fn bearer(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
}

impl FromRequestParts<Arc<AppState>> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let token = bearer(parts)
            .filter(|t| t.starts_with(ACCESS_TOKEN_PREFIX))
            .ok_or_else(ApiError::unauthorized)?;
        let meta = RequestMeta::from_parts(parts);
        let row = sqlx::query(
            "SELECT t.id, t.expires_at, t.last_used_ip, u.id AS user_id, u.email, u.installation_admin
             FROM access_tokens t JOIN users u ON u.id = t.user_id
             WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND t.expires_at > now()",
        )
        .bind(hash_token(token))
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
        let principal = Principal {
            user_id: row.try_get("user_id")?,
            email: row.try_get("email")?,
            installation_admin: row.try_get("installation_admin")?,
            token_id: row.try_get("id")?,
            token_expires_at: row.try_get("expires_at")?,
            meta,
        };
        let last_ip: Option<String> = row.try_get("last_used_ip")?;
        sqlx::query(
            "UPDATE access_tokens SET last_used_at = now(), last_used_ip = $2 WHERE id = $1",
        )
        .bind(&principal.token_id)
        .bind(&principal.meta.ip)
        .execute(&state.pool)
        .await?;
        if last_ip.is_some() && last_ip != principal.meta.ip {
            // ADR-0019: use from a new address goes into the audit.
            let mut conn = state.pool.acquire().await?;
            audit::write(
                &mut conn,
                &principal,
                audit::Event::new("access_token.used_from_new_address", "access_token")
                    .resource(&principal.token_id),
            )
            .await?;
        }
        Ok(principal)
    }
}

/// Organization roles of 6.1. Project roles arrive with members (6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgRole {
    /// Reads the organization's configuration (org_admin or auditor).
    Viewer,
    Admin,
}

impl Principal {
    pub fn actor(&self) -> Value {
        json!({"type": "user", "id": self.user_id, "email": self.email})
    }

    pub fn require_installation_admin(&self) -> ApiResult<()> {
        if self.installation_admin {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }

    /// Checks a role in an organization. Someone who is not a member gets 404, so the
    /// existence of other tenants does not leak; a member without the role gets 403.
    pub async fn require_org(
        &self,
        state: &AppState,
        org_id: &str,
        role: OrgRole,
    ) -> ApiResult<()> {
        let roles: Vec<String> = sqlx::query_scalar(
            "SELECT m.role FROM memberships m JOIN organizations o ON o.id = m.organization_id
             WHERE m.organization_id = $1 AND m.user_id = $2",
        )
        .bind(org_id)
        .bind(&self.user_id)
        .fetch_all(&state.pool)
        .await?;
        if roles.is_empty() {
            return Err(ApiError::not_found());
        }
        let ok = match role {
            OrgRole::Admin => roles.iter().any(|r| r == "org_admin"),
            OrgRole::Viewer => roles.iter().any(|r| r == "org_admin" || r == "auditor"),
        };
        if ok {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
}
