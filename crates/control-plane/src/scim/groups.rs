//! `/Groups`: who is together in the directory. A group gives roles only if a mapping of the
//! directory names it.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Postgres, QueryBuilder, Row};

use super::path::Condition;
use super::resource::Group;
use super::{
    Caller, ListQuery, ScimError, ScimResult, answer, body, invalid_filter, list_response, meta,
    page,
};
use crate::audit::Event;
use crate::crypto::new_id;
use crate::directory::{self, GroupMapping};
use crate::state::AppState;

const COLUMNS: &str = "g.id, g.display_name, g.external_id, g.created_at, g.updated_at";
const FROM: &str = "FROM directory_groups g WHERE g.organization_id = ";

fn restrict(q: &mut QueryBuilder<Postgres>, c: &Condition) -> ScimResult<()> {
    if !c.path.filter.is_empty() {
        return Err(invalid_filter());
    }
    match (c.path.attr.as_str(), c.path.sub.as_deref()) {
        ("id", None) => q.push(" AND g.id = ").push_bind(c.value.clone()),
        ("displayname", None) => q
            .push(" AND lower(g.display_name) = lower(")
            .push_bind(c.value.clone())
            .push(")"),
        ("externalid", None) => q.push(" AND g.external_id = ").push_bind(c.value.clone()),
        ("members", None | Some("value")) => q
            .push(
                " AND EXISTS (SELECT 1 FROM directory_group_members gm
                   WHERE gm.group_id = g.id AND gm.user_id = ",
            )
            .push_bind(c.value.clone())
            .push(")"),
        _ => return Err(invalid_filter()),
    };
    Ok(())
}

/// The members of some groups, as `{value, display}`.
async fn members(
    conn: &mut PgConnection,
    groups: &[String],
) -> ScimResult<HashMap<String, Vec<Value>>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT gm.group_id, gm.user_id, d.user_name FROM directory_group_members gm
         JOIN directory_users d USING (organization_id, user_id)
         WHERE gm.group_id = ANY($1) ORDER BY gm.group_id, gm.user_id",
    )
    .bind(groups)
    .fetch_all(conn)
    .await?;
    let mut all: HashMap<String, Vec<Value>> = HashMap::new();
    for (group, user, name) in rows {
        all.entry(group)
            .or_default()
            .push(json!({"value": user, "display": name}));
    }
    Ok(all)
}

/// The groups of `rows`; `members` left out when nobody asked for them.
async fn shown(
    state: &AppState,
    conn: &mut PgConnection,
    rows: &[PgRow],
    without_members: bool,
) -> ScimResult<Vec<Value>> {
    let ids: Vec<String> = rows.iter().map(|r| r.get("id")).collect();
    let mut people = if without_members {
        HashMap::new()
    } else {
        members(conn, &ids).await?
    };
    let mut groups = Vec::with_capacity(rows.len());
    for (r, id) in rows.iter().zip(&ids) {
        let mut g = json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
            "id": id,
            "displayName": r.try_get::<String, _>("display_name")?,
            "meta": meta(state, "Group", id, r.try_get("created_at")?, r.try_get("updated_at")?),
        });
        if let Some(e) = r.try_get::<Option<String>, _>("external_id")? {
            g["externalId"] = json!(e);
        }
        if !without_members {
            g["members"] = people.remove(id).unwrap_or_default().into();
        }
        groups.push(g);
    }
    Ok(groups)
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
    let (total, rows) = page(&state, COLUMNS, &from, "g.id", window).await?;
    let mut conn = state.pool.acquire().await?;
    let groups = shown(&state, &mut conn, &rows, q.without_members()).await?;
    Ok(list_response(total, window.0, groups))
}

async fn read(conn: &mut PgConnection, org_id: &str, id: &str) -> ScimResult<PgRow> {
    let mut q = QueryBuilder::<Postgres>::new(format!("SELECT {COLUMNS} {FROM}"));
    q.push_bind(org_id)
        .push(" AND g.id = ")
        .push_bind(id)
        .build()
        .fetch_optional(conn)
        .await?
        .ok_or_else(ScimError::not_found)
}

async fn show_one(
    state: &AppState,
    conn: &mut PgConnection,
    row: PgRow,
    without_members: bool,
) -> ScimResult<Value> {
    let mut one = shown(state, conn, &[row], without_members).await?;
    one.pop().ok_or_else(ScimError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
) -> ScimResult<Response> {
    let mut conn = state.pool.acquire().await?;
    let row = read(&mut conn, &caller.organization_id, &id).await?;
    let group = show_one(&state, &mut conn, row, q.without_members()).await?;
    Ok(answer(StatusCode::OK, &group))
}

async fn lock(conn: &mut PgConnection, org_id: &str) -> ScimResult<Vec<GroupMapping>> {
    directory::lock(conn, org_id)
        .await?
        .ok_or_else(ScimError::unauthorized)
}

/// Writes the members that change, and says who they are.
async fn write_members(
    conn: &mut PgConnection,
    org_id: &str,
    id: &str,
    before: &BTreeSet<String>,
    after: &BTreeSet<String>,
) -> ScimResult<BTreeSet<String>> {
    let added: Vec<String> = after.difference(before).cloned().collect();
    let removed: Vec<String> = before.difference(after).cloned().collect();
    if !added.is_empty() {
        let known: Vec<String> = sqlx::query_scalar(
            "INSERT INTO directory_group_members (organization_id, group_id, user_id)
             SELECT $1, $2, user_id FROM directory_users
             WHERE organization_id = $1 AND user_id = ANY($3) RETURNING user_id",
        )
        .bind(org_id)
        .bind(id)
        .bind(&added)
        .fetch_all(&mut *conn)
        .await?;
        if let Some(unknown) = added.iter().find(|a| !known.contains(a)) {
            return Err(ScimError::bad(
                "invalidValue",
                format!("members: {unknown} is not a user of this directory"),
            ));
        }
    }
    if !removed.is_empty() {
        sqlx::query(
            "DELETE FROM directory_group_members WHERE group_id = $1 AND user_id = ANY($2)",
        )
        .bind(id)
        .bind(&removed)
        .execute(&mut *conn)
        .await?;
    }
    Ok(added.into_iter().chain(removed).collect())
}

fn mapped(mappings: &[GroupMapping], name: &str) -> bool {
    mappings.iter().any(|m| m.names(name))
}

async fn recompute(
    conn: &mut PgConnection,
    caller: &Caller,
    people: &BTreeSet<String>,
    mappings: &[GroupMapping],
) -> ScimResult<()> {
    let author = caller.author();
    for id in people {
        directory::apply_roles(conn, &author, &caller.organization_id, id, mappings).await?;
    }
    directory::settle_admins(conn, &author, &caller.organization_id).await?;
    Ok(())
}

async fn audit(conn: &mut PgConnection, caller: &Caller, action: &str, id: &str) -> ScimResult<()> {
    Ok(caller
        .author()
        .audit(
            conn,
            Event::new(action, "directory_group")
                .resource(id)
                .org(&caller.organization_id),
        )
        .await?)
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    raw: Bytes,
) -> ScimResult<Response> {
    let group = Group::parse(&body(&raw)?, None)?;
    let org = &caller.organization_id;
    let mut tx = state.pool.begin().await?;
    let mappings = lock(&mut tx, org).await?;
    let id = new_id("grp");
    sqlx::query(
        "INSERT INTO directory_groups (id, organization_id, display_name, external_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&id)
    .bind(org)
    .bind(&group.display_name)
    .bind(&group.external_id)
    .execute(&mut *tx)
    .await?;
    write_members(&mut tx, org, &id, &BTreeSet::new(), &group.members).await?;
    audit(&mut tx, &caller, "directory_group.created", &id).await?;
    if mapped(&mappings, &group.display_name) {
        recompute(&mut tx, &caller, &group.members, &mappings).await?;
    }
    let row = read(&mut tx, org, &id).await?;
    let shown = show_one(&state, &mut tx, row, false).await?;
    tx.commit().await?;
    let location = [(
        header::LOCATION,
        format!("{}/Groups/{id}", state.scim_url()),
    )];
    Ok((location, answer(StatusCode::CREATED, &shown)).into_response())
}

async fn stored(conn: &mut PgConnection, org_id: &str, id: &str) -> ScimResult<Group> {
    let row = read(conn, org_id, id).await?;
    let members: Vec<String> =
        sqlx::query_scalar("SELECT user_id FROM directory_group_members WHERE group_id = $1")
            .bind(id)
            .fetch_all(conn)
            .await?;
    Ok(Group {
        display_name: row.try_get("display_name")?,
        external_id: row.try_get("external_id")?,
        members: members.into_iter().collect(),
    })
}

async fn update(
    conn: &mut PgConnection,
    caller: &Caller,
    id: &str,
    change: impl FnOnce(&Group) -> ScimResult<Group>,
) -> ScimResult<()> {
    let org = &caller.organization_id;
    let mappings = lock(conn, org).await?;
    let before = stored(conn, org, id).await?;
    let after = change(&before)?;
    if after == before {
        return Ok(());
    }
    sqlx::query(
        "UPDATE directory_groups SET display_name = $2, external_id = $3, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(&after.display_name)
    .bind(&after.external_id)
    .execute(&mut *conn)
    .await?;
    let mut people = write_members(conn, org, id, &before.members, &after.members).await?;
    audit(conn, caller, "directory_group.updated", id).await?;
    if after.display_name != before.display_name {
        // Another name may have another mapping: everybody in it is concerned.
        people.extend(after.members);
    }
    if mapped(&mappings, &before.display_name) || mapped(&mappings, &after.display_name) {
        recompute(conn, caller, &people, &mappings).await?;
    }
    Ok(())
}

pub async fn put(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
    raw: Bytes,
) -> ScimResult<Response> {
    let body = body(&raw)?;
    let mut tx = state.pool.begin().await?;
    update(&mut tx, &caller, &id, |before| {
        Group::parse(&body, Some(before))
    })
    .await?;
    let row = read(&mut tx, &caller.organization_id, &id).await?;
    let shown = show_one(&state, &mut tx, row, false).await?;
    tx.commit().await?;
    Ok(answer(StatusCode::OK, &shown))
}

/// Answers without a body: a group may have thousands of members, and nobody reads them.
pub async fn patch(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
    raw: Bytes,
) -> ScimResult<Response> {
    let body = body(&raw)?;
    let mut tx = state.pool.begin().await?;
    update(&mut tx, &caller, &id, |before| {
        let mut group = before.clone();
        group.patch(&body)?;
        Ok(group)
    })
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(id): Path<String>,
) -> ScimResult<Response> {
    let org = &caller.organization_id;
    let mut tx = state.pool.begin().await?;
    let mappings = lock(&mut tx, org).await?;
    let before = stored(&mut tx, org, &id).await?;
    sqlx::query("DELETE FROM directory_groups WHERE id = $1")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &caller, "directory_group.deleted", &id).await?;
    if mapped(&mappings, &before.display_name) {
        recompute(&mut tx, &caller, &before.members, &mappings).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
