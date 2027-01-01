//! `/Users`: the members of the organization that the directory manages.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};

use super::path::Condition;
use super::resource::{User, boolean};
use super::{
    Caller, ListQuery, ScimError, ScimResult, answer, body, invalid_filter, list_response, meta,
    page,
};
use crate::api::login::reaches_beyond;
use crate::api::members::{deactivate, owns_domain};
use crate::audit::Event;
use crate::crypto::new_id;
use crate::directory::{self, GroupMapping};
use crate::error::ApiError;
use crate::state::AppState;

const COLUMNS: &str = "d.user_id, d.user_name, d.external_id, d.display_name, d.name, d.emails,
    d.created_at, d.updated_at, m.deactivated_at IS NULL AS active";
const FROM: &str = "FROM directory_users d
    JOIN organization_members m ON m.organization_id = d.organization_id AND m.user_id = d.user_id
    WHERE d.organization_id = ";

fn stored(r: &PgRow) -> ScimResult<User> {
    let json = |column: &str| -> ScimResult<Value> { Ok(r.try_get(column)?) };
    let broken = |_| ScimError::from(ApiError::internal());
    Ok(User {
        user_name: r.try_get("user_name")?,
        external_id: r.try_get("external_id")?,
        display_name: r.try_get("display_name")?,
        name: serde_json::from_value(json("name")?).map_err(broken)?,
        emails: serde_json::from_value(json("emails")?).map_err(broken)?,
        active: r.try_get("active")?,
    })
}

fn shown(state: &AppState, r: &PgRow) -> ScimResult<Value> {
    let id: String = r.try_get("user_id")?;
    let meta = meta(
        state,
        "User",
        &id,
        r.try_get("created_at")?,
        r.try_get("updated_at")?,
    );
    Ok(stored(r)?.json(&id, meta))
}

fn restrict(q: &mut QueryBuilder<Postgres>, c: &Condition) -> ScimResult<()> {
    let sub = c.path.sub.as_deref();
    match (c.path.attr.as_str(), c.path.filter.as_slice(), sub) {
        ("id", [], None) => q.push(" AND d.user_id = ").push_bind(c.value.clone()),
        ("username", [], None) => q
            .push(" AND lower(d.user_name) = lower(")
            .push_bind(c.value.clone())
            .push(")"),
        ("externalid", [], None) => q.push(" AND d.external_id = ").push_bind(c.value.clone()),
        ("active", [], None) => q
            .push(" AND (m.deactivated_at IS NULL) = ")
            .push_bind(boolean("active", &json!(c.value)).map_err(|_| invalid_filter())?),
        ("emails", kind, None | Some("value")) => {
            let kind = match kind {
                [] => None,
                [k] if k.path.attr == "type" && sub.is_some() => Some(k.value.clone()),
                _ => return Err(invalid_filter()),
            };
            q.push(
                " AND EXISTS (SELECT 1 FROM jsonb_array_elements(d.emails) e
                   WHERE lower(e->>'value') = lower(",
            )
            .push_bind(c.value.clone())
            .push(")");
            if let Some(kind) = kind {
                q.push(" AND lower(e->>'type') = lower(")
                    .push_bind(kind)
                    .push(")");
            }
            q.push(")")
        }
        _ => return Err(invalid_filter()),
    };
    Ok(())
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Query(q): Query<ListQuery>,
) -> ScimResult<Response> {
    let conditions = q.filter()?;
    let from = |b: &mut QueryBuilder<Postgres>| {
        b.push(FROM).push_bind(caller.organization_id.clone());
        conditions.iter().try_for_each(|c| restrict(b, c))
    };
    let window = q.window();
    let (total, rows) = page(&state, COLUMNS, &from, "d.user_id", window).await?;
    let users = rows
        .iter()
        .map(|r| shown(&state, r))
        .collect::<ScimResult<Vec<_>>>()?;
    Ok(list_response(total, window.0, users))
}

async fn read(conn: &mut PgConnection, org_id: &str, id: &str) -> ScimResult<PgRow> {
    let mut q = QueryBuilder::<Postgres>::new(format!("SELECT {COLUMNS} {FROM}"));
    q.push_bind(org_id)
        .push(" AND d.user_id = ")
        .push_bind(id)
        .build()
        .fetch_optional(conn)
        .await?
        .ok_or_else(ScimError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ScimResult<Response> {
    let mut conn = state.pool.acquire().await?;
    let row = read(&mut conn, &caller.organization_id, &id).await?;
    Ok(answer(StatusCode::OK, &shown(&state, &row)?))
}

/// The email of somebody who has access: only in the domains of the organization, so that
/// one directory never brings in the people of another organization.
async fn allowed_email(conn: &mut PgConnection, org_id: &str, user: &User) -> ScimResult<String> {
    let email = user.email().ok_or_else(|| {
        ScimError::bad(
            "invalidValue",
            "emails, or userName, must have an email address",
        )
    })?;
    if owns_domain(conn, org_id, &email).await? != Some(true) {
        return Err(ScimError::bad(
            "invalidValue",
            format!("The domain of {email} is not among the organization's domains."),
        ));
    }
    Ok(email)
}

async fn mappings(conn: &mut PgConnection, org_id: &str) -> ScimResult<Vec<GroupMapping>> {
    // The directory was removed between the check of the token and now.
    directory::lock(conn, org_id)
        .await?
        .ok_or_else(ScimError::unauthorized)
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    raw: Bytes,
) -> ScimResult<Response> {
    let user = User::parse(&body(&raw)?, None)?;
    let org = &caller.organization_id;
    let author = caller.author();
    let mut tx = state.pool.begin().await?;
    let mappings = mappings(&mut tx, org).await?;
    let email = allowed_email(&mut tx, org, &user).await?;
    let known: Option<String> =
        sqlx::query_scalar("SELECT id FROM users WHERE email = $1 FOR UPDATE")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    let id = match known {
        Some(id) => id,
        None => {
            let id = new_id("usr");
            sqlx::query("INSERT INTO users (id, email, display_name) VALUES ($1, $2, $3)")
                .bind(&id)
                .bind(&email)
                .bind(user.shown_name())
                .execute(&mut *tx)
                .await?;
            id
        }
    };
    if directory::is_managed(&mut tx, org, &id).await? {
        return Err(ScimError::taken("This person is already here."));
    }
    let joined = sqlx::query(
        "INSERT INTO organization_members (organization_id, user_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(org)
    .bind(&id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    sqlx::query(
        "INSERT INTO directory_users (organization_id, user_id, user_name, external_id,
            display_name, name, emails)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(org)
    .bind(&id)
    .bind(&user.user_name)
    .bind(&user.external_id)
    .bind(&user.display_name)
    .bind(json!(user.name))
    .bind(json!(user.emails))
    .execute(&mut *tx)
    .await?;
    let action = if joined {
        "member.provisioned"
    } else {
        "member.adopted"
    };
    author
        .audit(
            &mut tx,
            Event::new(action, "membership").resource(&id).org(org),
        )
        .await?;
    follow(&mut tx, &caller, &id, &user, &mappings).await?;
    let row = read(&mut tx, org, &id).await?;
    let shown = shown(&state, &row)?;
    tx.commit().await?;
    let location = [(header::LOCATION, format!("{}/Users/{id}", state.scim_url()))];
    Ok((location, answer(StatusCode::CREATED, &shown)).into_response())
}

/// Brings the member and the account to what the directory says: access, account, roles.
async fn follow(
    conn: &mut PgConnection,
    caller: &Caller,
    id: &str,
    user: &User,
    mappings: &[GroupMapping],
) -> ScimResult<()> {
    let org = &caller.organization_id;
    let author = caller.author();
    let was_active: bool = sqlx::query_scalar(
        "SELECT deactivated_at IS NULL FROM organization_members
         WHERE organization_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(org)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    if user.active {
        // Somebody who leaves is not stopped by an address that is no longer good.
        let email = allowed_email(conn, org, user).await?;
        if !reaches_beyond(conn, org, id).await? {
            sqlx::query(
                "UPDATE users SET email = $2, display_name = $3, updated_at = now()
                 WHERE id = $1 AND (email, display_name) IS DISTINCT FROM ($2, $3)",
            )
            .bind(id)
            .bind(&email)
            .bind(user.shown_name())
            .execute(&mut *conn)
            .await?;
        }
    }
    if was_active && !user.active {
        let ended = deactivate(conn, org, id).await?;
        directory::touch(conn, org, id).await?;
        let details = json!({"sessions_closed": ended.sessions, "tokens_revoked": ended.tokens});
        author
            .audit(
                conn,
                Event::new("member.deactivated", "membership")
                    .resource(id)
                    .org(org)
                    .details(&details),
            )
            .await?;
    } else if user.active && !was_active {
        sqlx::query(
            "UPDATE organization_members SET deactivated_at = NULL
             WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(org)
        .bind(id)
        .execute(&mut *conn)
        .await?;
        directory::touch(conn, org, id).await?;
        author
            .audit(
                conn,
                Event::new("member.reactivated", "membership")
                    .resource(id)
                    .org(org),
            )
            .await?;
    }
    directory::apply_roles(conn, &author, org, id, mappings).await?;
    directory::settle_admins(conn, &author, org).await?;
    Ok(())
}

async fn update(
    state: &AppState,
    caller: &Caller,
    id: &str,
    change: impl FnOnce(&User) -> ScimResult<User>,
) -> ScimResult<Response> {
    let org = &caller.organization_id;
    let mut tx = state.pool.begin().await?;
    let mappings = mappings(&mut tx, org).await?;
    let before = stored(&read(&mut tx, org, id).await?)?;
    let mut user = change(&before)?;
    if !user.active {
        // The same for a name that somebody else has: the exit counts more.
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM directory_users WHERE organization_id = $1
               AND user_id <> $2 AND lower(user_name) = lower($3))",
        )
        .bind(org)
        .bind(id)
        .bind(&user.user_name)
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            user.user_name.clone_from(&before.user_name);
        }
    }
    let profile_changed = User {
        active: before.active,
        ..user.clone()
    } != before;
    if user != before {
        sqlx::query(
            "UPDATE directory_users SET user_name = $3, external_id = $4, display_name = $5,
               name = $6, emails = $7, updated_at = now()
             WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(org)
        .bind(id)
        .bind(&user.user_name)
        .bind(&user.external_id)
        .bind(&user.display_name)
        .bind(json!(user.name))
        .bind(json!(user.emails))
        .execute(&mut *tx)
        .await?;
        if profile_changed {
            caller
                .author()
                .audit(
                    &mut tx,
                    Event::new("directory_user.updated", "directory_user")
                        .resource(id)
                        .org(org),
                )
                .await?;
        }
        follow(&mut tx, caller, id, &user, &mappings).await?;
    }
    let row = read(&mut tx, org, id).await?;
    let shown = shown(state, &row)?;
    tx.commit().await?;
    Ok(answer(StatusCode::OK, &shown))
}

pub async fn put(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
    raw: Bytes,
) -> ScimResult<Response> {
    let body = body(&raw)?;
    update(&state, &caller, &id, |before| {
        User::parse(&body, Some(before))
    })
    .await
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
    raw: Bytes,
) -> ScimResult<Response> {
    let body = body(&raw)?;
    update(&state, &caller, &id, |before| {
        let mut user = before.clone();
        user.patch(&body)?;
        Ok(user)
    })
    .await
}

/// The person left: deactivated, and no longer of the directory. The member stays, so a
/// mapped group or an invitation does not let them in again.
pub async fn delete(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ScimResult<Response> {
    let org = &caller.organization_id;
    let mut tx = state.pool.begin().await?;
    let mappings = mappings(&mut tx, org).await?;
    let gone = User {
        active: false,
        ..stored(&read(&mut tx, org, &id).await?)?
    };
    follow(&mut tx, &caller, &id, &gone, &mappings).await?;
    sqlx::query("DELETE FROM directory_users WHERE organization_id = $1 AND user_id = $2")
        .bind(org)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    directory::touch(&mut tx, org, &id).await?;
    caller
        .author()
        .audit(
            &mut tx,
            Event::new("directory_user.deleted", "directory_user")
                .resource(&id)
                .org(org),
        )
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
