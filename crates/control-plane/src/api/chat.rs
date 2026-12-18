//! Console chat (ADR-0036): the short token with which the chat calls the nodes, and the
//! signing key behind it.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use ed25519_dalek::SigningKey;
use lgw_config::chat_token::{self, AUDIENCE, Claims, MAX_LIFETIME_SECONDS};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;

use crate::auth::{OrgRole, Principal, ProjectRole};
use crate::crypto::{Vault, new_id, random_bytes};
use crate::error::{ApiError, ApiResult};
use crate::http::{parse_body, ts};
use crate::state::AppState;

/// Sealing context of the signing key, bound to its id.
fn key_context(kid: &str) -> String {
    format!("chat-token-key:{kid}")
}

/// `iss` of the tokens and `installation.chat.issuer` of the snapshot: the public URL.
pub fn issuer(public_url: &str) -> String {
    public_url.trim_end_matches('/').to_string()
}

/// Origin of the console (scheme, host and port of the public URL), the only one the
/// nodes answer CORS to; `None` if the URL has no usable origin.
pub fn console_origin(public_url: &str) -> Option<String> {
    let origin = url::Url::parse(public_url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// Creates the signing key at the first start that finds it missing, on new and on
/// existing installations.
pub async fn ensure_key(pool: &PgPool, vault: &Vault) -> anyhow::Result<()> {
    let missing: bool = sqlx::query_scalar("SELECT chat_key_id IS NULL FROM installation")
        .fetch_one(pool)
        .await?;
    if missing {
        let key = SigningKey::from_bytes(&random_bytes::<32>());
        let kid = new_id("csk");
        sqlx::query(
            "UPDATE installation SET chat_key_id = $1, chat_key_enc = $2, chat_public_key = $3
             WHERE chat_key_id IS NULL",
        )
        .bind(&kid)
        .bind(vault.seal(&key_context(&kid), &key.to_bytes()))
        .bind(key.verifying_key().to_bytes().to_vec())
        .execute(pool)
        .await?;
        tracing::info!(kid, "created the signing key of the console chat tokens");
    }
    Ok(())
}

/// Public key of the tokens, as the snapshot carries it; `None` before [`ensure_key`].
pub async fn public_key(
    conn: &mut sqlx::PgConnection,
) -> anyhow::Result<Option<lgw_config::ChatTokenKey>> {
    let r = sqlx::query("SELECT chat_key_id, chat_public_key FROM installation")
        .fetch_one(conn)
        .await?;
    let (Some(kid), Some(raw)) = (
        r.try_get::<Option<String>, _>("chat_key_id")?,
        r.try_get::<Option<Vec<u8>>, _>("chat_public_key")?,
    ) else {
        return Ok(None);
    };
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| anyhow::anyhow!("chat public key has the wrong length"))?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&bytes)?;
    Ok(Some(chat_token::public_jwk(&kid, &key)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChatTokenRequest {
    project_id: Option<String>,
}

/// `POST /organizations/{org_id}/chat-tokens`: a token of 15 minutes for the project.
/// Neither a configuration version nor an audit entry: the requests made with it are in
/// the usage ledger.
pub async fn create(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    // Not a member: 404, before anything about the organization is read.
    who.require_org(&state, &org_id, OrgRole::Member).await?;
    let input: ChatTokenRequest = if body.iter().all(u8::is_ascii_whitespace) {
        ChatTokenRequest::default()
    } else {
        parse_body(serde_json::from_slice(&body).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "The body is not valid JSON.",
            )
        })?)?
    };
    let project_id = match input.project_id {
        Some(p) => p,
        None => sqlx::query_scalar(
            "SELECT id FROM projects WHERE organization_id = $1 AND is_default AND status = 'active'",
        )
        .bind(&org_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(|| ApiError::validation("/project_id", "the organization has no default project: choose one"))?,
    };
    who.require_project(&state, &org_id, &project_id, ProjectRole::Member)
        .await?;
    let row = sqlx::query(
        "SELECT o.status AS org_status, o.settings, p.status AS project_status
         FROM organizations o JOIN projects p ON p.organization_id = o.id
         WHERE o.id = $1 AND p.id = $2",
    )
    .bind(&org_id)
    .bind(&project_id)
    .fetch_one(&state.pool)
    .await?;
    let settings: crate::api::orgs::OrgSettings =
        serde_json::from_value(row.try_get("settings")?).map_err(|_| ApiError::internal())?;
    if !settings.chat_enabled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "chat_disabled",
            "The organization turned the console chat off.",
        ));
    }
    if row.try_get::<String, _>("org_status")? != "active" {
        return Err(ApiError::conflict(
            "organization_inactive",
            "The organization is not active.",
        ));
    }
    if row.try_get::<String, _>("project_status")? != "active" {
        return Err(ApiError::conflict(
            "project_archived",
            "The project is archived.",
        ));
    }

    let key = sqlx::query("SELECT chat_key_id, chat_key_enc FROM installation")
        .fetch_one(&state.pool)
        .await?;
    let (Some(kid), Some(sealed)) = (
        key.try_get::<Option<String>, _>("chat_key_id")?,
        key.try_get::<Option<Vec<u8>>, _>("chat_key_enc")?,
    ) else {
        tracing::error!("the chat signing key is missing");
        return Err(ApiError::internal());
    };
    let secret: [u8; 32] = state
        .vault
        .open(&key_context(&kid), &sealed)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| {
            tracing::error!("the chat signing key does not decrypt: wrong GATEWAY_MASTER_KEY?");
            ApiError::internal()
        })?;
    let now = OffsetDateTime::now_utc();
    let claims = Claims {
        iss: issuer(&state.public_url),
        aud: AUDIENCE.into(),
        sub: who.user_id.clone(),
        org: org_id.clone(),
        prj: project_id.clone(),
        iat: now.unix_timestamp(),
        exp: now.unix_timestamp() + MAX_LIFETIME_SECONDS,
        jti: new_id("ctk"),
    };
    let token = chat_token::sign(&claims, &kid, &SigningKey::from_bytes(&secret));
    let expires_at =
        OffsetDateTime::from_unix_timestamp(claims.exp).map_err(|_| ApiError::internal())?;
    let mut resp = (
        StatusCode::CREATED,
        axum::Json(json!({
            "token": token,
            "token_type": "Bearer",
            "expires_at": ts(expires_at),
            "organization_id": org_id,
            "project_id": project_id,
        })),
    )
        .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_console_origin_is_scheme_host_and_port() {
        assert_eq!(
            console_origin("http://localhost:9173").as_deref(),
            Some("http://localhost:9173")
        );
        assert_eq!(
            console_origin("https://gw.example.com/console/").as_deref(),
            Some("https://gw.example.com")
        );
        assert_eq!(
            console_origin("https://gw.example.com:443").as_deref(),
            Some("https://gw.example.com")
        );
        assert_eq!(issuer("https://gw.example.com/"), "https://gw.example.com");
    }
}
