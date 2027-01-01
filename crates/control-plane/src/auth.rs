//! Who is calling, and what they may do. The Admin API accepts personal access tokens
//! (ADR-0019) and, from 6.3, console sessions created by an OIDC login (ADR-0022). Roles
//! are checked here, close to the data they protect.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{Method, header};
use serde_json::{Value, json};
use sqlx::Row;
use time::{Duration, OffsetDateTime};

use crate::audit;
use crate::crypto::hash_token;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const ACCESS_TOKEN_PREFIX: &str = "lgw_adm_";
/// Name of the console session cookie (ADR-0022).
pub const SESSION_COOKIE: &str = "lgw_session";
/// Header that every cookie-authenticated write must carry. A cross-site page cannot set
/// a custom header without a CORS preflight, which the control plane never grants.
pub const CSRF_HEADER: &str = "x-gateway-csrf";
/// A session ends this long after the login, whatever happens.
pub const SESSION_LIFETIME: Duration = Duration::hours(12);
/// A session ends after this long without requests.
pub const SESSION_IDLE: Duration = Duration::hours(2);

/// How the caller proved who they are.
#[derive(Debug, Clone)]
pub enum Credential {
    AccessToken {
        id: String,
        expires_at: OffsetDateTime,
    },
    /// A console session. It is bound to the organization of the identity provider that
    /// created it: organization roles count only there.
    Session { id: String, organization_id: String },
}

/// The authenticated user of a request, with the request facts that go into the audit.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user_id: String,
    pub email: String,
    pub installation_admin: bool,
    pub credential: Credential,
    pub meta: RequestMeta,
}

#[derive(Debug, Clone, Default)]
pub struct RequestMeta {
    /// The client address behind trusted proxies (ADR-0040), as text for the audit.
    pub ip: Option<String>,
    /// The same address, for the access limits.
    pub client: Option<std::net::IpAddr>,
    pub user_agent: Option<String>,
    pub request_id: String,
}

impl RequestMeta {
    pub fn from_parts(parts: &Parts) -> Self {
        // Set by the `access::client_address` middleware; the socket address otherwise.
        let client = parts
            .extensions
            .get::<crate::access::ClientAddr>()
            .map(|c| c.0)
            .or_else(|| {
                parts
                    .extensions
                    .get::<ConnectInfo<SocketAddr>>()
                    .map(|c| c.0.ip().to_canonical())
            });
        Self {
            ip: client.map(|c| c.to_string()),
            client,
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

/// Value of a cookie of the request, if any.
pub fn cookie<'a>(parts: &'a Parts, name: &str) -> Option<&'a str> {
    parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

impl FromRequestParts<Arc<AppState>> for Principal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let meta = RequestMeta::from_parts(parts);
        if let Some(token) = bearer(parts) {
            if !token.starts_with(ACCESS_TOKEN_PREFIX) {
                return Err(ApiError::unauthorized());
            }
            return from_access_token(state, token, meta).await;
        }
        let Some(session) = cookie(parts, SESSION_COOKIE) else {
            return Err(ApiError::unauthorized());
        };
        let safe = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS);
        if !safe && !parts.headers.contains_key(CSRF_HEADER) {
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "csrf_header_missing",
                "Writes with the session cookie need the x-gateway-csrf header.",
            ));
        }
        from_session(state, session, meta).await
    }
}

async fn from_access_token(
    state: &AppState,
    token: &str,
    meta: RequestMeta,
) -> ApiResult<Principal> {
    let row = sqlx::query(
        "SELECT t.id, t.expires_at, t.last_used_ip, u.id AS user_id, u.email, u.installation_admin
         FROM access_tokens t JOIN users u ON u.id = t.user_id
         WHERE t.token_hash = $1 AND t.revoked_at IS NULL AND t.expires_at > now()",
    )
    .bind(hash_token(token))
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(ApiError::unauthorized)?;
    let token_id: String = row.try_get("id")?;
    let principal = Principal {
        user_id: row.try_get("user_id")?,
        email: row.try_get("email")?,
        installation_admin: row.try_get("installation_admin")?,
        credential: Credential::AccessToken {
            id: token_id.clone(),
            expires_at: row.try_get("expires_at")?,
        },
        meta,
    };
    let last_ip: Option<String> = row.try_get("last_used_ip")?;
    sqlx::query("UPDATE access_tokens SET last_used_at = now(), last_used_ip = $2 WHERE id = $1")
        .bind(&token_id)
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
                .resource(&token_id),
        )
        .await?;
    }
    Ok(principal)
}

async fn from_session(state: &AppState, token: &str, meta: RequestMeta) -> ApiResult<Principal> {
    let row = sqlx::query(
        "SELECT s.id, s.organization_id, s.last_seen_at, u.id AS user_id, u.email, u.installation_admin
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now()
           AND s.last_seen_at > now() - $2",
    )
    .bind(hash_token(token))
    .bind(SESSION_IDLE)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(ApiError::unauthorized)?;
    let id: String = row.try_get("id")?;
    let last_seen: OffsetDateTime = row.try_get("last_seen_at")?;
    // One write a minute is enough for the idle timeout.
    if OffsetDateTime::now_utc() - last_seen > Duration::minutes(1) {
        sqlx::query("UPDATE sessions SET last_seen_at = now() WHERE id = $1")
            .bind(&id)
            .execute(&state.pool)
            .await?;
    }
    Ok(Principal {
        user_id: row.try_get("user_id")?,
        email: row.try_get("email")?,
        installation_admin: row.try_get("installation_admin")?,
        credential: Credential::Session {
            id,
            organization_id: row.try_get("organization_id")?,
        },
        meta,
    })
}

/// Organization-level permission needed by an operation (`x-required-role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgRole {
    /// Any member of the organization (`org_viewer`).
    Member,
    /// Reads configuration that every project sees, such as logical models: an
    /// organization administrator, an auditor or anyone with a project role.
    Reader,
    /// Reads the audit log: organization administrator or auditor.
    Auditor,
    Admin,
}

/// Project-level permission, in increasing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProjectRole {
    Viewer,
    Member,
    Admin,
}

impl ProjectRole {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "project_viewer" => Some(Self::Viewer),
            "project_member" => Some(Self::Member),
            "project_admin" => Some(Self::Admin),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "project_viewer",
            Self::Member => "project_member",
            Self::Admin => "project_admin",
        }
    }
}

/// What a member may do in one organization.
#[derive(Debug, Clone, Default)]
pub struct OrgAccess {
    /// `org_admin`, `auditor`.
    pub roles: Vec<String>,
    pub payload_reader: bool,
    /// Explicit project roles.
    pub projects: HashMap<String, ProjectRole>,
}

impl OrgAccess {
    pub fn is_admin(&self) -> bool {
        self.roles.iter().any(|r| r == "org_admin")
    }

    pub fn is_auditor(&self) -> bool {
        self.roles.iter().any(|r| r == "auditor")
    }

    pub fn allows(&self, role: OrgRole) -> bool {
        match role {
            OrgRole::Member => true,
            OrgRole::Reader => self.is_admin() || self.is_auditor() || !self.projects.is_empty(),
            OrgRole::Auditor => self.is_admin() || self.is_auditor(),
            OrgRole::Admin => self.is_admin(),
        }
    }

    /// Effective role on a project: an organization administrator administers every
    /// project, an auditor reads every project.
    pub fn project_role(&self, project_id: &str) -> Option<ProjectRole> {
        if self.is_admin() {
            return Some(ProjectRole::Admin);
        }
        let explicit = self.projects.get(project_id).copied();
        if self.is_auditor() {
            return explicit.max(Some(ProjectRole::Viewer));
        }
        explicit
    }
}

impl Principal {
    pub fn actor(&self) -> Value {
        json!({"type": "user", "id": self.user_id, "email": self.email})
    }

    /// Id of the credential: scope of idempotency keys.
    pub fn credential_id(&self) -> &str {
        match &self.credential {
            Credential::AccessToken { id, .. } | Credential::Session { id, .. } => id,
        }
    }

    pub fn require_installation_admin(&self) -> ApiResult<()> {
        if self.installation_admin {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }

    /// Whether this credential may act in an organization at all: a session only in the
    /// organization of its identity provider.
    pub fn can_reach(&self, org_id: &str) -> bool {
        match &self.credential {
            Credential::Session {
                organization_id, ..
            } => organization_id == org_id,
            Credential::AccessToken { .. } => true,
        }
    }

    /// Roles of the caller in an organization; `None` if not a member or not reachable.
    pub async fn org_access(&self, state: &AppState, org_id: &str) -> ApiResult<Option<OrgAccess>> {
        if !self.can_reach(org_id) {
            return Ok(None);
        }
        load_access(state, org_id, &self.user_id).await
    }

    /// Checks a role in an organization. Someone who is not a member gets 404, so the
    /// existence of other tenants does not leak; a member without the role gets 403.
    pub async fn require_org(
        &self,
        state: &AppState,
        org_id: &str,
        role: OrgRole,
    ) -> ApiResult<OrgAccess> {
        let access = self
            .org_access(state, org_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        if access.allows(role) {
            Ok(access)
        } else {
            Err(ApiError::forbidden())
        }
    }

    /// Checks a role on a project. A member who cannot see the project gets 404.
    pub async fn require_project(
        &self,
        state: &AppState,
        org_id: &str,
        project_id: &str,
        role: ProjectRole,
    ) -> ApiResult<OrgAccess> {
        // Organization roles reach every project of the organization, so the project must
        // be checked to be one of them: never trust the pair given by the caller.
        let in_org: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND organization_id = $2)",
        )
        .bind(project_id)
        .bind(org_id)
        .fetch_one(&state.pool)
        .await?;
        if !in_org {
            return Err(ApiError::not_found());
        }
        let access = self
            .org_access(state, org_id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        match access.project_role(project_id) {
            None => Err(ApiError::not_found()),
            Some(r) if r >= role => Ok(access),
            Some(_) => Err(ApiError::forbidden()),
        }
    }
}

/// Roles of a user in an organization, `None` if not a member or deactivated (ADR-0068).
pub async fn load_access(
    state: &AppState,
    org_id: &str,
    user_id: &str,
) -> ApiResult<Option<OrgAccess>> {
    let member = sqlx::query(
        "SELECT m.payload_reader FROM organization_members m
         JOIN organizations o ON o.id = m.organization_id
         WHERE m.organization_id = $1 AND m.user_id = $2 AND m.deactivated_at IS NULL",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(member) = member else {
        return Ok(None);
    };
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE organization_id = $1 AND user_id = $2 ORDER BY role",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?;
    let projects = sqlx::query(
        "SELECT project_id, role FROM project_members WHERE organization_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .filter_map(|r| {
        let role: String = r.get("role");
        Some((r.get("project_id"), ProjectRole::parse(&role)?))
    })
    .collect();
    Ok(Some(OrgAccess {
        roles,
        payload_reader: member.try_get("payload_reader")?,
        projects,
    }))
}
