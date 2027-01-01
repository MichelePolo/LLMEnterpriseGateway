//! Console login through OIDC (ADR-0022): email first, then the identity provider of the
//! organization that owns the domain; the callback opens a session held in an HttpOnly
//! cookie. Personal access tokens stay for scripts and as emergency access (ADR-0019).

use std::sync::Arc;

use axum::Json;
use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::{Duration, OffsetDateTime};

use crate::access::Limit;
use crate::audit::{self, Event};
use crate::auth::{Credential, Principal, RequestMeta, SESSION_COOKIE, SESSION_LIFETIME, cookie};
use crate::crypto::{hash_token, new_id, random_secret};
use crate::error::{ApiError, ApiResult};
use crate::http::{hidden_char, parse_body};
use crate::oidc::{self, VerifiedIdentity};
use crate::state::AppState;

use super::identity_providers::{GroupRoleMapping, idp_config};
use super::installation::load_settings;
use super::members::{accept_invitation, email_domain, grant};
use super::setup::valid_email;

/// Short cookie that binds a login in progress to the browser that started it.
const LOGIN_COOKIE: &str = "lgw_login";
const LOGIN_TTL: Duration = Duration::minutes(10);
const SESSION_COOKIE_PATH: &str = "/admin/v1";
const LOGIN_COOKIE_PATH: &str = "/admin/v1/auth";

/// Request facts and cookies, without authentication.
pub struct Caller {
    meta: RequestMeta,
    login_cookie: Option<String>,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> ApiResult<Self> {
        Ok(Self {
            meta: RequestMeta::from_parts(parts),
            login_cookie: cookie(parts, LOGIN_COOKIE).map(str::to_string),
        })
    }
}

fn set_cookie(state: &AppState, name: &str, value: &str, path: &str, extra: &str) -> HeaderValue {
    let secure = if state.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path={path}; HttpOnly{secure}{extra}"
    ))
    .expect("cookie characters")
}

fn clear_cookie(state: &AppState, name: &str, path: &str) -> HeaderValue {
    set_cookie(state, name, "", path, "; Max-Age=0; SameSite=Lax")
}

/// Only paths of this site: no scheme, no host, no `//` or backslash tricks.
fn safe_return_to(r: Option<&str>) -> String {
    match r {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && !p.starts_with("/admin/")
                && p.len() <= 500
                && p.chars().all(|c| c.is_ascii_graphic()) =>
        {
            p.to_string()
        }
        _ => "/".into(),
    }
}

/// The identity providers of the login page: one button each (ADR-0022). Public, like
/// the page itself; it lists only enabled providers of active organizations.
pub async fn providers(State(state): State<Arc<AppState>>) -> ApiResult<Response> {
    let rows = sqlx::query(
        "SELECT i.id, i.display_name, i.kind, o.name AS organization_name
         FROM identity_providers i JOIN organizations o ON o.id = i.organization_id
         WHERE i.enabled AND o.status = 'active'
         ORDER BY o.name, i.display_name, i.id",
    )
    .fetch_all(&state.pool)
    .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<String, _>("id"),
                "display_name": r.get::<String, _>("display_name"),
                "kind": r.get::<String, _>("kind"),
                "organization_name": r.get::<String, _>("organization_name"),
            })
        })
        .collect();
    let mut res = Json(json!({ "data": data })).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginInput {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    identity_provider_id: Option<String>,
    #[serde(default)]
    return_to: Option<String>,
}

fn no_provider() -> ApiError {
    ApiError::unprocessable(
        "no_identity_provider",
        "No identity provider can log in this email address.",
    )
}

/// Starts a login. With one identity provider for the email domain, answers the URL to
/// send the browser to; with several, lists them so the person can choose.
pub async fn start(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    state.access.check(Limit::Login, caller.meta.client)?;
    let input: LoginInput = parse_body(body)?;
    let email = input.email.as_deref().map(|e| e.trim().to_lowercase());
    if let Some(e) = &email
        && !valid_email(e)
    {
        return Err(ApiError::validation("/email", "not an email address"));
    }
    let rows: Vec<PgRow> = match (&input.identity_provider_id, &email) {
        (Some(id), _) => sqlx::query(
            "SELECT i.* FROM identity_providers i JOIN organizations o ON o.id = i.organization_id
             WHERE i.id = $1 AND i.enabled AND o.status = 'active'
               AND ($2::text IS NULL OR (i.allowed_email_domains ? $2 AND o.allowed_email_domains ? $2))",
        )
        .bind(id)
        .bind(email.as_deref().map(email_domain))
        .fetch_all(&state.pool)
        .await?,
        (None, Some(e)) => sqlx::query(
            "SELECT i.* FROM identity_providers i JOIN organizations o ON o.id = i.organization_id
             WHERE i.enabled AND o.status = 'active'
               AND i.allowed_email_domains ? $1 AND o.allowed_email_domains ? $1
             ORDER BY i.id",
        )
        .bind(email_domain(e))
        .fetch_all(&state.pool)
        .await?,
        (None, None) => {
            return Err(ApiError::validation(
                "/email",
                "email or identity_provider_id is required",
            ));
        }
    };
    let row = match rows.as_slice() {
        [] => return Err(no_provider()),
        [one] => one,
        many => {
            let list: Vec<Value> = many
                .iter()
                .map(|r| {
                    json!({
                        "id": r.get::<String, _>("id"),
                        "display_name": r.get::<String, _>("display_name"),
                        "kind": r.get::<String, _>("kind"),
                    })
                })
                .collect();
            return Ok(
                Json(json!({"authorization_url": null, "identity_providers": list}))
                    .into_response(),
            );
        }
    };
    let idp = idp_config(&state, row)?;
    let settings = load_settings(&state).await?;
    let started = oidc::start(
        &state.oidc,
        settings,
        &idp,
        &state.redirect_uri(),
        email.as_deref(),
    )
    .await
    .map_err(|e| {
        tracing::warn!(idp = %idp.id, error = ?e, "login start failed");
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            e.code(),
            "The identity provider could not be reached.",
        )
    })?;
    let browser = random_secret();
    let mut tx = state.pool.begin().await?;
    sqlx::query("DELETE FROM login_requests WHERE expires_at < now()")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO login_requests (state_hash, browser_hash, identity_provider_id, nonce,
            pkce_verifier_enc, return_to, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(hash_token(&started.state))
    .bind(hash_token(&browser))
    .bind(&idp.id)
    .bind(&started.nonce)
    .bind(
        state
            .vault
            .seal("login_request", started.pkce_verifier.as_bytes()),
    )
    .bind(safe_return_to(input.return_to.as_deref()))
    .bind(OffsetDateTime::now_utc() + LOGIN_TTL)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(idp = %idp.id, request_id = %caller.meta.request_id, "login started");
    let mut res = Json(json!({
        "authorization_url": started.authorization_url,
        "identity_providers": [{
            "id": idp.id,
            "display_name": row.get::<String, _>("display_name"),
            "kind": row.get::<String, _>("kind"),
        }],
    }))
    .into_response();
    res.headers_mut().insert(
        header::SET_COOKIE,
        set_cookie(
            &state,
            LOGIN_COOKIE,
            &browser,
            LOGIN_COOKIE_PATH,
            &format!("; Max-Age={}; SameSite=Lax", LOGIN_TTL.whole_seconds()),
        ),
    );
    Ok(res)
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Where the browser goes after a failed login: the console login page with a code.
fn failed(state: &AppState, code: &str) -> Response {
    redirect(state, &format!("/login?error={code}"), None)
}

fn redirect(state: &AppState, to: &str, session: Option<&str>) -> Response {
    let mut res = (StatusCode::SEE_OTHER, [(header::LOCATION, to.to_string())]).into_response();
    let h = res.headers_mut();
    h.append(
        header::SET_COOKIE,
        clear_cookie(state, LOGIN_COOKIE, LOGIN_COOKIE_PATH),
    );
    if let Some(token) = session {
        // No Max-Age: the cookie ends with the browser session; the control plane ends
        // the session itself after SESSION_LIFETIME or SESSION_IDLE.
        h.append(
            header::SET_COOKIE,
            set_cookie(
                state,
                SESSION_COOKIE,
                token,
                SESSION_COOKIE_PATH,
                "; SameSite=Strict",
            ),
        );
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Why a login was refused, for the audit and the login page.
struct Denied {
    code: &'static str,
    detail: String,
}

fn denied(code: &'static str, detail: impl Into<String>) -> Denied {
    Denied {
        code,
        detail: detail.into(),
    }
}

/// The identity provider redirects the browser here with the code.
pub async fn callback(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Query(q): Query<CallbackQuery>,
) -> Response {
    if let Err(e) = state.access.check(Limit::Callback, caller.meta.client) {
        return e.into_response();
    }
    match finish(&state, &caller, q).await {
        Ok((token, return_to)) => redirect(&state, &return_to, Some(&token)),
        Err(Ok(code)) => failed(&state, code),
        Err(Err(e)) => {
            tracing::error!(code = e.code, "login callback failed");
            failed(&state, "login_failed")
        }
    }
}

type Outcome = Result<(String, String), Result<&'static str, ApiError>>;

async fn finish(state: &AppState, caller: &Caller, q: CallbackQuery) -> Outcome {
    let Some(st) = q.state.as_deref() else {
        return Err(Ok("login_expired"));
    };
    // Single use: the login request is deleted whatever happens next.
    let req = sqlx::query(
        "DELETE FROM login_requests WHERE state_hash = $1 AND expires_at > now() RETURNING *",
    )
    .bind(hash_token(st))
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| Err(e.into()))?
    .ok_or(Ok("login_expired"))?;
    let browser_ok = caller
        .login_cookie
        .as_deref()
        .is_some_and(|c| hash_token(c) == req.get::<String, _>("browser_hash"));
    if !browser_ok {
        return Err(Ok("login_expired"));
    }
    let idp_id: String = req.get("identity_provider_id");
    let row = sqlx::query(
        "SELECT i.*, o.allowed_email_domains AS org_domains, o.status AS org_status
         FROM identity_providers i JOIN organizations o ON o.id = i.organization_id
         WHERE i.id = $1 AND i.enabled",
    )
    .bind(&idp_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| Err(e.into()))?
    .ok_or(Ok("login_failed"))?;
    if q.error.is_some() {
        return Err(Ok("identity_provider_denied"));
    }
    let code = q.code.as_deref().ok_or(Ok("login_failed"))?;
    let idp = idp_config(state, &row).map_err(Err)?;
    let verifier = state
        .vault
        .open("login_request", &req.get::<Vec<u8>, _>("pkce_verifier_enc"))
        .map_err(|_| Err(ApiError::internal()))?;
    let settings = load_settings(state).await.map_err(Err)?;
    let identity = oidc::finish(
        &state.oidc,
        settings,
        &idp,
        &state.redirect_uri(),
        code,
        &String::from_utf8_lossy(&verifier),
        &req.get::<String, _>("nonce"),
    )
    .await
    .map_err(|e| {
        tracing::warn!(idp = %idp.id, error = ?e, "login verification failed");
        Ok(e.code())
    })?;
    let return_to: String = req.get("return_to");
    let mut tx = state.pool.begin().await.map_err(|e| Err(e.into()))?;
    match admit(&mut tx, &row, &idp.organization_id, &identity, &caller.meta).await {
        Ok(token) => {
            tx.commit().await.map_err(|e| Err(e.into()))?;
            Ok((token, return_to))
        }
        Err(Ok(d)) => {
            drop(tx);
            // The refusal is audited outside the rolled back transaction.
            let mut conn = state.pool.acquire().await.map_err(|e| Err(e.into()))?;
            let actor = json!({"type": "user", "id": null, "email": identity.email});
            audit::write_with_meta(
                &mut conn,
                &actor,
                Some(&caller.meta),
                Event::new("login.failed", "identity_provider")
                    .resource(&idp.id)
                    .org(&idp.organization_id)
                    .outcome("denied")
                    .reason(Some(&d.detail)),
            )
            .await
            .map_err(Err)?;
            Err(Ok(d.code))
        }
        Err(Err(e)) => Err(Err(e)),
    }
}

/// Decides who the verified identity is and opens a session. The identity is the pair
/// (issuer, sub); the email only finds a user who has never logged in with OIDC (the
/// first administrator, people created before 6.3) or an invitation.
async fn admit(
    tx: &mut PgConnection,
    idp_row: &PgRow,
    org_id: &str,
    id: &VerifiedIdentity,
    meta: &RequestMeta,
) -> Result<String, Result<Denied, ApiError>> {
    let db = |e: sqlx::Error| Err(ApiError::from(e));
    if idp_row.get::<String, _>("org_status") != "active" {
        return Err(Ok(denied("organization_disabled", "organization disabled")));
    }
    let email = match (&id.email, id.email_verified) {
        (Some(e), true) => e.clone(),
        _ => {
            return Err(Ok(denied(
                "email_not_verified",
                "the identity provider gave no verified email",
            )));
        }
    };
    let domain = email_domain(&email).to_string();
    let in_list = |col: &str| {
        idp_row
            .get::<Value, _>(col)
            .as_array()
            .is_some_and(|a| a.iter().any(|d| d.as_str() == Some(&domain)))
    };
    if !in_list("allowed_email_domains") || !in_list("org_domains") {
        return Err(Ok(denied(
            "domain_not_allowed",
            format!("{domain} is not allowed by this identity provider"),
        )));
    }
    let idp_id: String = idp_row.get("id");

    let linked: Option<String> = sqlx::query_scalar(
        "SELECT user_id FROM user_identities WHERE issuer = $1 AND subject = $2",
    )
    .bind(&id.issuer)
    .bind(&id.subject)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let mut new_link = false;
    let user_id = match linked {
        Some(u) => u,
        None => {
            let existing = sqlx::query(
                "SELECT u.id, EXISTS (SELECT 1 FROM user_identities i WHERE i.user_id = u.id) AS has_identity
                 FROM users u WHERE u.email = $1",
            )
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
            let uid = match existing {
                Some(r) if r.get::<bool, _>("has_identity") => {
                    // Same email, another identity: never merged silently.
                    return Err(Ok(denied(
                        "identity_conflict",
                        "this email already belongs to another identity",
                    )));
                }
                Some(r) => {
                    let uid: String = r.get("id");
                    if !may_link_by_email(&mut *tx, idp_row, org_id, &uid)
                        .await
                        .map_err(|e| Err(ApiError::from(e)))?
                    {
                        // An organization admin's own provider must not take over an
                        // installation admin or someone who belongs elsewhere.
                        return Err(Ok(denied(
                            "identity_conflict",
                            "this provider may not link an account that reaches beyond its organization",
                        )));
                    }
                    uid
                }
                None => {
                    let invited: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM invitations WHERE organization_id = $1 AND email = $2
                         AND status = 'pending' AND expires_at > now())",
                    )
                    .bind(org_id)
                    .bind(&email)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db)?;
                    if !invited && mappings(idp_row, &id.claims).is_empty() {
                        return Err(Ok(denied("not_a_member", "not invited")));
                    }
                    let uid = new_id("usr");
                    // The name comes from the identity provider: drop the characters
                    // the Admin API refuses in names instead of failing the login.
                    let name = id
                        .name
                        .as_deref()
                        .map(|n| n.chars().filter(|c| !hidden_char(*c)).collect::<String>())
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| email.split('@').next().unwrap_or("user").to_string());
                    sqlx::query("INSERT INTO users (id, email, display_name) VALUES ($1, $2, $3)")
                        .bind(&uid)
                        .bind(&email)
                        .bind(name.chars().take(200).collect::<String>())
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                    uid
                }
            };
            new_link = true;
            uid
        }
    };
    if new_link {
        sqlx::query(
            "INSERT INTO user_identities (issuer, subject, user_id, identity_provider_id, email_at_link)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(&id.issuer)
        .bind(&id.subject)
        .bind(&user_id)
        .bind(&idp_id)
        .bind(&email)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    }

    let user = sqlx::query("SELECT email, installation_admin FROM users WHERE id = $1")
        .bind(&user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    let principal = Principal {
        user_id: user_id.clone(),
        email: user.get("email"),
        installation_admin: user.get("installation_admin"),
        credential: Credential::Session {
            id: new_id("ses"),
            organization_id: org_id.to_string(),
        },
        meta: meta.clone(),
    };
    if new_link {
        audit::write(
            &mut *tx,
            &principal,
            Event::new("identity.linked", "user")
                .resource(&user_id)
                .org(org_id),
        )
        .await
        .map_err(Err)?;
    }

    // Membership: already a member, or an invitation, or a group mapping.
    // The lock keeps a deactivation from passing between this check and the session below.
    let member: Option<bool> = sqlx::query_scalar(
        "SELECT deactivated_at IS NULL FROM organization_members
         WHERE organization_id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(org_id)
    .bind(&user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if member == Some(false) {
        // Whatever the invitations, the groups or the installation roles say (ADR-0068).
        return Err(Ok(denied(
            "member_deactivated",
            "deactivated in the organization",
        )));
    }
    if member.is_none() {
        if let Some(inv) = accept_invitation(tx, org_id, &user_id, &email)
            .await
            .map_err(Err)?
        {
            audit::write(
                &mut *tx,
                &principal,
                Event::new("invitation.accepted", "invitation")
                    .resource(&inv)
                    .org(org_id),
            )
            .await
            .map_err(Err)?;
        } else {
            let matched = mappings(idp_row, &id.claims);
            if !matched.is_empty() {
                for m in &matched {
                    grant(tx, org_id, &user_id, &m.roles, &m.projects)
                        .await
                        .map_err(Err)?;
                }
                audit::write(
                    &mut *tx,
                    &principal,
                    Event::new("member.provisioned", "membership")
                        .resource(&user_id)
                        .org(org_id),
                )
                .await
                .map_err(Err)?;
            } else if !principal.installation_admin {
                return Err(Ok(denied(
                    "not_a_member",
                    "not a member of the organization",
                )));
            }
        }
    }

    // Somebody new may be an administrator: who kept the role for lack of one gives it back.
    if member.is_none() {
        crate::directory::settle_admins(
            &mut *tx,
            &crate::directory::Author::person(&principal),
            org_id,
        )
        .await
        .map_err(Err)?;
    }

    let token = format!("lgw_ses_{}", random_secret());
    let Credential::Session { id: session_id, .. } = &principal.credential else {
        unreachable!("built above as a session");
    };
    sqlx::query(
        "INSERT INTO sessions (id, token_hash, user_id, organization_id, identity_provider_id,
            expires_at, ip, user_agent)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(session_id)
    .bind(hash_token(&token))
    .bind(&user_id)
    .bind(org_id)
    .bind(&idp_id)
    .bind(OffsetDateTime::now_utc() + SESSION_LIFETIME)
    .bind(&meta.ip)
    .bind(&meta.user_agent)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    sqlx::query("DELETE FROM sessions WHERE expires_at < now() - interval '7 days'")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1")
        .bind(&user_id)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query(
        "UPDATE user_identities SET last_login_at = now() WHERE issuer = $1 AND subject = $2",
    )
    .bind(&id.issuer)
    .bind(&id.subject)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    audit::write(
        &mut *tx,
        &principal,
        Event::new("login.succeeded", "session")
            .resource(session_id)
            .org(org_id),
    )
    .await
    .map_err(Err)?;
    Ok(token)
}

/// Whether a first login from this provider may link the existing account `user_id`,
/// found by email. Google and providers configured by an installation admin are trusted
/// for any account; a provider configured by an organization admin only for accounts that
/// belong to its organization alone and are not installation admins.
async fn may_link_by_email(
    conn: &mut PgConnection,
    idp_row: &PgRow,
    org_id: &str,
    user_id: &str,
) -> Result<bool, sqlx::Error> {
    if idp_row.get::<String, _>("kind") == "google"
        || idp_row.get::<bool, _>("created_by_installation_admin")
    {
        return Ok(true);
    }
    Ok(!reaches_beyond(conn, org_id, user_id).await?)
}

/// Whether an account is more than a member of `org_id`: an installation administrator, or a
/// member elsewhere. One organization alone does not decide about such an account.
pub async fn reaches_beyond(
    conn: &mut PgConnection,
    org_id: &str,
    user_id: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT u.installation_admin OR EXISTS (
             SELECT 1 FROM organization_members m WHERE m.user_id = u.id AND m.organization_id <> $2)
         FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .bind(org_id)
    .fetch_one(&mut *conn)
    .await
}

/// Group mappings of the identity provider that match the verified claims.
fn mappings(idp_row: &PgRow, claims: &Value) -> Vec<GroupRoleMapping> {
    serde_json::from_value::<Vec<GroupRoleMapping>>(idp_row.get("group_role_mappings"))
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.matches(claims))
        .collect()
}

/// Ends the console session of the caller. With an access token it does nothing: tokens
/// are revoked under `/me/access-tokens`.
pub async fn logout(
    State(state): State<Arc<AppState>>,
    who: Principal,
    _headers: HeaderMap,
) -> ApiResult<Response> {
    if let Credential::Session {
        id,
        organization_id,
    } = &who.credential
    {
        let mut tx = state.pool.begin().await?;
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        audit::write(
            &mut tx,
            &who,
            Event::new("logout", "session")
                .resource(id)
                .org(organization_id),
        )
        .await?;
        tx.commit().await?;
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(
        header::SET_COOKIE,
        clear_cookie(&state, SESSION_COOKIE, SESSION_COOKIE_PATH),
    );
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::safe_return_to;

    #[test]
    fn return_to_stays_on_this_site() {
        assert_eq!(safe_return_to(Some("/keys?x=1")), "/keys?x=1");
        for bad in [
            "https://evil.example",
            "//evil.example",
            "/\\evil.example",
            "/admin/v1/me",
            "keys",
            "/a b",
        ] {
            assert_eq!(safe_return_to(Some(bad)), "/", "{bad}");
        }
        assert_eq!(safe_return_to(None), "/");
    }
}
