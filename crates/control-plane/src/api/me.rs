//! Current user and personal access tokens (ADR-0019).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::{Duration, OffsetDateTime};

use crate::audit::{self, Event};
use crate::auth::{Credential, Principal};
use crate::crypto::{NewToken, new_id, new_token};
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, no_content, page, parse_body, plain_name, resource, ts, ts_opt};
use crate::idempotency;
use crate::state::AppState;

pub const ACCESS_TOKEN_KIND: &str = crate::auth::ACCESS_TOKEN_PREFIX;

pub async fn me(State(state): State<Arc<AppState>>, who: Principal) -> ApiResult<Json<Value>> {
    let display_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(&who.user_id)
        .fetch_one(&state.pool)
        .await?;
    let rows = sqlx::query(
        "SELECT o.id, o.name FROM organization_members m
         JOIN organizations o ON o.id = m.organization_id
         WHERE m.user_id = $1 ORDER BY o.id",
    )
    .bind(&who.user_id)
    .fetch_all(&state.pool)
    .await?;
    let mut orgs = Vec::new();
    for r in rows {
        let org_id: String = r.try_get("id")?;
        // A session sees only the organization of its identity provider.
        let Some(access) = who.org_access(&state, &org_id).await? else {
            continue;
        };
        let projects = sqlx::query(
            "SELECT id, name FROM projects WHERE organization_id = $1 AND status = 'active' ORDER BY id",
        )
        .bind(&org_id)
        .fetch_all(&state.pool)
        .await?
        .into_iter()
        .filter_map(|p| {
            let id: String = p.get("id");
            let role = access.project_role(&id)?;
            Some(json!({
                "project_id": id,
                "name": p.get::<String, _>("name"),
                "role": role.as_str(),
            }))
        })
        .collect::<Vec<_>>();
        orgs.push(json!({
            "organization_id": org_id,
            "name": r.try_get::<String, _>("name")?,
            "roles": access.roles,
            "payload_reader": access.payload_reader,
            "projects": projects,
        }));
    }
    let authentication = match &who.credential {
        Credential::AccessToken { id, expires_at } => json!({
            "type": "access_token",
            "credential_id": id,
            "expires_at": ts(*expires_at),
            "organization_id": null,
        }),
        Credential::Session {
            id,
            organization_id,
        } => {
            let expires_at: OffsetDateTime =
                sqlx::query_scalar("SELECT expires_at FROM sessions WHERE id = $1")
                    .bind(id)
                    .fetch_one(&state.pool)
                    .await?;
            json!({
                "type": "session",
                "credential_id": id,
                "expires_at": ts(expires_at),
                "organization_id": organization_id,
            })
        }
    };
    Ok(Json(json!({
        "id": who.user_id,
        "email": who.email,
        "display_name": display_name,
        "installation_admin": who.installation_admin,
        "organizations": orgs,
        "authentication": authentication,
    })))
}

pub fn access_token_json(r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "user_id": r.try_get::<String, _>("user_id")?,
        "name": r.try_get::<String, _>("name")?,
        "prefix": r.try_get::<String, _>("prefix")?,
        "last_four": r.try_get::<String, _>("last_four")?,
        "expires_at": ts(r.try_get("expires_at")?),
        "revoked": r.try_get::<Option<OffsetDateTime>, _>("revoked_at")?.is_some(),
        "last_used_at": ts_opt(r.try_get("last_used_at")?),
    }))
}

pub async fn insert_access_token(
    conn: &mut PgConnection,
    user_id: &str,
    name: &str,
    expires_in_days: i64,
    t: &NewToken,
) -> ApiResult<PgRow> {
    insert_access_token_until(
        conn,
        user_id,
        name,
        OffsetDateTime::now_utc() + Duration::days(expires_in_days),
        t,
    )
    .await
}

async fn insert_access_token_until(
    conn: &mut PgConnection,
    user_id: &str,
    name: &str,
    expires_at: OffsetDateTime,
    t: &NewToken,
) -> ApiResult<PgRow> {
    Ok(sqlx::query(
        "INSERT INTO access_tokens (id, user_id, name, token_hash, prefix, last_four, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *",
    )
    .bind(new_id("tok"))
    .bind(user_id)
    .bind(name)
    .bind(&t.hash)
    .bind(&t.prefix)
    .bind(&t.last_four)
    .bind(expires_at)
    .fetch_one(conn)
    .await?)
}

pub async fn list_tokens(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    let limit = p.limit()?;
    let rows = sqlx::query(
        "SELECT * FROM access_tokens WHERE user_id = $1 AND ($2::text IS NULL OR id > $2)
         ORDER BY id LIMIT $3",
    )
    .bind(&who.user_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows
        .iter()
        .map(access_token_json)
        .collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessTokenInput {
    name: String,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

pub async fn create_token(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let fingerprint = format!("POST /me/access-tokens {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: AccessTokenInput = parse_body(body)?;
        if input.name.trim().is_empty() || input.name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &input.name)?;
        let days = input.expires_in_days.unwrap_or(90);
        if !(1..=365).contains(&days) {
            return Err(ApiError::validation(
                "/expires_in_days",
                "between 1 and 365",
            ));
        }
        // ADR-0019: a token made with another token never outlives it.
        // With a console session the limit is the maximum lifetime alone.
        let mut expires_at = OffsetDateTime::now_utc() + Duration::days(days);
        if let Credential::AccessToken {
            expires_at: parent, ..
        } = &who.credential
        {
            expires_at = expires_at.min(*parent);
        }
        let t = new_token(ACCESS_TOKEN_KIND);
        let mut tx = state.pool.begin().await?;
        let row =
            insert_access_token_until(&mut tx, &who.user_id, input.name.trim(), expires_at, &t)
                .await?;
        let id: String = row.try_get("id")?;
        audit::write(
            &mut tx,
            &who,
            Event::new("access_token.created", "access_token").resource(&id),
        )
        .await?;
        tx.commit().await?;
        let mut body = access_token_json(&row)?;
        body["secret"] = Value::String(t.secret);
        Ok(resource(
            StatusCode::CREATED,
            1,
            None,
            Some(format!("/admin/v1/me/access-tokens/{id}")),
            body,
        ))
    })
    .await
}

pub async fn revoke_token(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(token_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = state.pool.begin().await?;
    let n = sqlx::query(
        "UPDATE access_tokens SET revoked_at = now(), updated_at = now()
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL",
    )
    .bind(&token_id)
    .bind(&who.user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    audit::write(
        &mut tx,
        &who,
        Event::new("access_token.revoked", "access_token").resource(&token_id),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}

pub async fn revoke_all_tokens(
    State(state): State<Arc<AppState>>,
    who: Principal,
) -> ApiResult<Response> {
    let mut tx = state.pool.begin().await?;
    sqlx::query("UPDATE access_tokens SET revoked_at = now(), updated_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(&who.user_id)
        .execute(&mut *tx)
        .await?;
    audit::write(
        &mut tx,
        &who,
        Event::new("access_token.revoked_all", "user").resource(&who.user_id),
    )
    .await?;
    tx.commit().await?;
    Ok(no_content(None))
}
