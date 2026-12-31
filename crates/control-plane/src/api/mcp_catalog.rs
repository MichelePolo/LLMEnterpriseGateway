//! What an MCP server declares and what an administrator approved of it (ADR-0064,
//! docs/spec/mcp.md, «Il catalogo»). Only the approved definitions reach the nodes. An
//! approval names the digest of the definition that was on the screen, so that a reading in
//! between cannot swap the text.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use lgw_mcp::{Kind, MAX_APPROVED, MAX_APPROVED_BYTES, Problem, keep, problem};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::error::{ApiError, ApiResult};
use crate::http::{CONFIG_VERSION_HEADER, change_reason, parse_body, ts};
use crate::mcp_reads;
use crate::state::AppState;

use super::mcp_servers::fetch;
use super::providers::TestQuery;

/// Most elements in one approval or withdrawal.
const MAX_ITEMS: usize = 200;

fn sha256(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

/// The digest of a definition: the order of the members does not count.
fn definition_digest(definition: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut members: Vec<_> = m.iter().collect();
                members.sort_by_key(|(name, _)| *name);
                let members = members.into_iter().map(|(k, v)| (k.clone(), sorted(v)));
                Value::Object(members.collect())
            }
            Value::Array(items) => items.iter().map(sorted).collect(),
            other => other.clone(),
        }
    }
    sha256(&sorted(definition).to_string())
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Tool => "tool",
        Kind::Resource => "resource",
        Kind::ResourceTemplate => "resource_template",
        Kind::Prompt => "prompt",
    }
}

/// `McpElementState` from the digests of what is approved and what is declared.
fn state_of(approved: Option<&str>, declared: Option<&str>) -> &'static str {
    match (approved, declared) {
        (None, _) => "new",
        (Some(_), None) => "missing",
        (Some(a), Some(d)) if a == d => "approved",
        _ => "changed",
    }
}

/// One row of `mcp_elements`.
struct Stored {
    kind: Kind,
    key: String,
    declared: Option<Value>,
    declared_digest: Option<String>,
    duplicate: bool,
    approved: Option<Value>,
    approved_digest: Option<String>,
    approval: Option<(String, Value)>,
}

impl Stored {
    fn from_row(r: &PgRow) -> ApiResult<Self> {
        let json = |column: &str| -> ApiResult<Option<Value>> {
            let text: Option<String> = r.try_get(column)?;
            text.map(|t| serde_json::from_str(&t).map_err(|_| ApiError::internal()))
                .transpose()
        };
        let approval = match r.try_get("approved_at")? {
            Some(at) => Some((ts(at), r.try_get("approved_by")?)),
            None => None,
        };
        Ok(Self {
            kind: serde_json::from_value(Value::String(r.try_get("kind")?))
                .map_err(|_| ApiError::internal())?,
            key: r.try_get("key")?,
            declared: json("declared")?,
            declared_digest: r.try_get("declared_digest")?,
            duplicate: r.try_get("duplicate")?,
            approved: json("approved")?,
            approved_digest: r.try_get("approved_digest")?,
            approval,
        })
    }

    /// Why what the server declares now cannot be approved.
    fn problem(&self) -> Option<Problem> {
        let declared = self.declared.as_ref()?;
        if self.duplicate {
            return Some(Problem::Duplicate);
        }
        problem(self.kind, declared)
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("kind".into(), json!(self.kind));
        out.insert("key".into(), json!(self.key));
        let state = state_of(
            self.approved_digest.as_deref(),
            self.declared_digest.as_deref(),
        );
        out.insert("state".into(), json!(state));
        if let Some(declared) = &self.declared {
            out.insert("digest".into(), json!(self.declared_digest));
            out.insert("declared".into(), declared.clone());
        }
        if let Some(approved) = &self.approved {
            out.insert("approved".into(), approved.clone());
        }
        if let Some((at, by)) = &self.approval {
            out.insert("approved_at".into(), json!(at));
            out.insert("approved_by".into(), by.clone());
        }
        if let Some(problem) = self.problem() {
            out.insert("problem".into(), json!(problem));
        }
        Value::Object(out)
    }
}

fn instructions_json(declared: Option<&str>, approved: Option<&str>) -> Value {
    if declared.is_none() && approved.is_none() {
        return Value::Null;
    }
    let mut out = Map::new();
    out.insert("state".into(), json!(state_of(approved, declared)));
    if let Some(text) = declared {
        out.insert("digest".into(), json!(sha256(text)));
        out.insert("declared".into(), json!(text));
    }
    if let Some(text) = approved {
        out.insert("approved".into(), json!(text));
    }
    Value::Object(out)
}

/// The `McpCatalog` of a server.
async fn catalog(conn: &mut PgConnection, org_id: &str, server_id: &str) -> ApiResult<Value> {
    let server = fetch(&mut *conn, org_id, server_id, false).await?;
    let rows = sqlx::query("SELECT * FROM mcp_elements WHERE server_id = $1")
        .bind(server_id)
        .fetch_all(&mut *conn)
        .await?;
    let mut elements = rows
        .iter()
        .map(Stored::from_row)
        .collect::<ApiResult<Vec<_>>>()?;
    elements.sort_by(|a, b| (a.kind, &a.key).cmp(&(b.kind, &b.key)));
    let declared: Option<String> = server.try_get("instructions_declared")?;
    let approved: Option<String> = server.try_get("instructions_approved")?;
    Ok(json!({
        "last_read": server.try_get::<Option<Value>, _>("last_read")?,
        "instructions": instructions_json(declared.as_deref(), approved.as_deref()),
        "elements": elements.iter().map(Stored::to_json).collect::<Vec<_>>(),
    }))
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, server_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(catalog(&mut conn, &org_id, &server_id).await?))
}

/// `POST .../catalog/read`: reads the catalog from the server now, a failure included.
pub async fn read(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, server_id)): Path<(String, String)>,
    Query(q): Query<TestQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if q.node_id.is_some() {
        who.require_installation_admin()?;
    }
    mcp_reads::read(
        &state,
        Some(&who),
        &org_id,
        &server_id,
        q.node_id.as_deref(),
    )
    .await?;
    let mut conn = state.pool.acquire().await?;
    Ok(Json(catalog(&mut conn, &org_id, &server_id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    #[serde(default)]
    instructions_digest: Option<String>,
    #[serde(default)]
    items: Option<Vec<ApprovedItem>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovedItem {
    kind: Kind,
    key: String,
    digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Withdrawal {
    #[serde(default)]
    instructions: Option<bool>,
    #[serde(default)]
    items: Option<Vec<WithdrawnItem>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WithdrawnItem {
    kind: Kind,
    key: String,
}

fn check_items<T>(items: Option<&Vec<T>>, instructions: bool) -> ApiResult<()> {
    match items {
        Some(i) if i.is_empty() || i.len() > MAX_ITEMS => Err(ApiError::validation(
            "/items",
            format!("1 to {MAX_ITEMS} elements"),
        )),
        None if !instructions => Err(ApiError::validation("", "nothing to change")),
        _ => Ok(()),
    }
}

/// The catalog after a change, with its configuration version.
fn changed(catalog: Value, version: i64) -> Response {
    let mut res = Json(catalog).into_response();
    res.headers_mut()
        .insert(CONFIG_VERSION_HEADER, version.into());
    res
}

pub async fn approve(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, server_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: Approval = parse_body(body)?;
    check_items(input.items.as_ref(), input.instructions_digest.is_some())?;
    let mut tx = state.pool.begin().await?;
    let server = fetch(&mut tx, &org_id, &server_id, true).await?;
    let changed_since = |pointer: String| {
        ApiError::conflict(
            "mcp_definition_changed",
            "A reading changed a definition after you saw it: nothing was approved.",
        )
        .field(pointer, "no longer the definition last read")
    };
    let not_approvable = |pointer: String, why: String| {
        ApiError::unprocessable(
            "mcp_element_not_approvable",
            format!("Nothing was approved: {why}."),
        )
        .field(pointer, why)
    };

    if let Some(digest) = &input.instructions_digest {
        let pointer = "/instructions_digest".to_string();
        let declared: Option<String> = server.try_get("instructions_declared")?;
        let Some(declared) = declared else {
            return Err(not_approvable(
                pointer,
                "the server declares no instructions".into(),
            ));
        };
        if sha256(&declared) != *digest {
            return Err(changed_since(pointer));
        }
        sqlx::query(
            "UPDATE mcp_servers SET instructions_approved = instructions_declared WHERE id = $1",
        )
        .bind(&server_id)
        .execute(&mut *tx)
        .await?;
    }
    let mut details = Vec::new();
    for (i, item) in input.items.iter().flatten().enumerate() {
        let pointer = format!("/items/{i}");
        let row = sqlx::query(
            "SELECT * FROM mcp_elements WHERE server_id = $1 AND kind = $2 AND key_digest = $3",
        )
        .bind(&server_id)
        .bind(kind_name(item.kind))
        .bind(sha256(&item.key))
        .fetch_optional(&mut *tx)
        .await?;
        let stored = row.as_ref().map(Stored::from_row).transpose()?;
        let Some(stored) = stored.filter(|s| s.declared.is_some()) else {
            return Err(not_approvable(
                pointer,
                "the server does not declare this element".into(),
            ));
        };
        if stored.declared_digest.as_deref() != Some(item.digest.as_str()) {
            return Err(changed_since(format!("{pointer}/digest")));
        }
        if let Some(problem) = stored.problem() {
            let name = json!(problem);
            let name = name.as_str().unwrap_or_default();
            return Err(not_approvable(pointer, name.into()));
        }
        sqlx::query(
            "UPDATE mcp_elements SET approved = declared, approved_digest = declared_digest,
                approved_at = now(), approved_by = $4
             WHERE server_id = $1 AND kind = $2 AND key_digest = $3",
        )
        .bind(&server_id)
        .bind(kind_name(item.kind))
        .bind(sha256(&item.key))
        .bind(who.actor())
        .execute(&mut *tx)
        .await?;
        details.push(json!({"kind": item.kind, "key": item.key, "digest": item.digest}));
    }
    let (count, bytes): (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(octet_length(approved)), 0)::bigint FROM mcp_elements
         WHERE server_id = $1 AND approved IS NOT NULL",
    )
    .bind(&server_id)
    .fetch_one(&mut *tx)
    .await?;
    let over = |n: i64, max: usize| usize::try_from(n).is_ok_and(|n| n > max);
    if over(count, MAX_APPROVED) || over(bytes, MAX_APPROVED_BYTES) {
        return Err(ApiError::unprocessable(
            "mcp_catalog_too_large",
            format!(
                "A server has at most {MAX_APPROVED} approved elements and {} KiB of definitions: nothing was approved.",
                MAX_APPROVED_BYTES / 1024
            ),
        ));
    }
    let mut facts = json!({"elements": details});
    if let Some(digest) = &input.instructions_digest {
        facts["instructions_digest"] = json!(digest);
    }
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("mcp_server.approved", "mcp_server")
            .resource(&server_id)
            .org(&org_id)
            .details(&facts),
    )
    .await?;
    let catalog = catalog(&mut tx, &org_id, &server_id).await?;
    tx.commit().await?;
    state.config_changed();
    Ok(changed(catalog, v))
}

pub async fn revoke(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, server_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: Withdrawal = parse_body(body)?;
    if input.instructions == Some(false) {
        return Err(ApiError::validation("/instructions", "true, or absent"));
    }
    check_items(input.items.as_ref(), input.instructions.is_some())?;
    let mut tx = state.pool.begin().await?;
    let server = fetch(&mut tx, &org_id, &server_id, true).await?;
    let mut facts = json!({});
    let mut elements = Vec::new();
    for item in input.items.iter().flatten() {
        // An element that the server no longer declares has nothing left to show.
        let digest: Option<String> = sqlx::query_scalar(
            "WITH gone AS (
                 DELETE FROM mcp_elements WHERE server_id = $1 AND kind = $2 AND key_digest = $3
                     AND declared IS NULL RETURNING approved_digest),
             kept AS (
                 SELECT approved_digest FROM mcp_elements WHERE server_id = $1 AND kind = $2
                     AND key_digest = $3 AND declared IS NOT NULL AND approved IS NOT NULL),
             withdrawn AS (
                 UPDATE mcp_elements SET approved = NULL, approved_digest = NULL,
                     approved_at = NULL, approved_by = NULL
                 WHERE server_id = $1 AND kind = $2 AND key_digest = $3
                     AND declared IS NOT NULL AND approved IS NOT NULL)
             SELECT approved_digest FROM gone UNION ALL SELECT approved_digest FROM kept",
        )
        .bind(&server_id)
        .bind(kind_name(item.kind))
        .bind(sha256(&item.key))
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(digest) = digest {
            elements.push(json!({"kind": item.kind, "key": item.key, "digest": digest}));
        }
    }
    let approved: Option<String> = server.try_get("instructions_approved")?;
    if let Some(text) = approved.filter(|_| input.instructions.is_some()) {
        facts["instructions_digest"] = json!(sha256(&text));
        sqlx::query("UPDATE mcp_servers SET instructions_approved = NULL WHERE id = $1")
            .bind(&server_id)
            .execute(&mut *tx)
            .await?;
    }
    if elements.is_empty() && facts.get("instructions_digest").is_none() {
        // Nothing was approved: no version and no audit event.
        return Ok(Json(catalog(&mut tx, &org_id, &server_id).await?).into_response());
    }
    facts["elements"] = json!(elements);
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("mcp_server.approval_revoked", "mcp_server")
            .resource(&server_id)
            .org(&org_id)
            .details(&facts),
    )
    .await?;
    let catalog = catalog(&mut tx, &org_id, &server_id).await?;
    tx.commit().await?;
    state.config_changed();
    Ok(changed(catalog, v))
}

/// PostgreSQL has no NUL in its texts, and a server could send one.
fn storable(text: &str) -> String {
    text.replace('\0', "\u{FFFD}")
}

/// The same for the texts of a value kept as JSONB.
fn storable_json(value: &Value) -> Value {
    match value {
        Value::String(text) => storable(text).into(),
        Value::Array(items) => items.iter().map(storable_json).collect(),
        Value::Object(members) => {
            let members = members.iter().map(|(k, v)| (storable(k), storable_json(v)));
            Value::Object(members.collect())
        }
        other => other.clone(),
    }
}

/// Stores a reading of the catalog, an `McpReadOutcome` of the distribution contract. A
/// failed one leaves the elements as they were. `true` when the protocol of the server
/// changed, which the nodes have to know: the caller then makes a configuration version.
pub async fn record_reading(
    conn: &mut PgConnection,
    server_id: &str,
    outcome: &Value,
    tested_from: &str,
    now: OffsetDateTime,
) -> ApiResult<bool> {
    let row = sqlx::query("SELECT last_read, protocol FROM mcp_servers WHERE id = $1 FOR UPDATE")
        .bind(server_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let ok = outcome["ok"] == true;
    let mut read = json!({"ok": ok, "read_at": ts(now), "tested_from": tested_from});
    let members: &[&str] = if ok {
        read["succeeded_at"] = json!(ts(now));
        &[
            "latency_ms",
            "protocol",
            "session",
            "truncated",
            "server_info",
        ]
    } else {
        let previous: Option<Value> = row.try_get("last_read")?;
        if let Some(at) = previous.and_then(|p| p.get("succeeded_at").cloned()) {
            read["succeeded_at"] = at;
        }
        &["latency_ms", "error"]
    };
    for name in members {
        if let Some(value) = outcome.get(*name) {
            read[*name] = storable_json(value);
        }
    }
    if !ok {
        sqlx::query("UPDATE mcp_servers SET last_read = $2 WHERE id = $1")
            .bind(server_id)
            .bind(read)
            .execute(&mut *conn)
            .await?;
        return Ok(false);
    }
    let protocol = outcome["protocol"].as_str();
    let before: Option<String> = row.try_get("protocol")?;
    sqlx::query(
        "UPDATE mcp_servers SET last_read = $2, protocol = $3, instructions_declared = $4
         WHERE id = $1",
    )
    .bind(server_id)
    .bind(read)
    .bind(protocol)
    .bind(outcome["instructions"].as_str().map(storable))
    .execute(&mut *conn)
    .await?;

    sqlx::query("DELETE FROM mcp_elements WHERE server_id = $1 AND approved IS NULL")
        .bind(server_id)
        .execute(&mut *conn)
        .await?;
    // A reading that stopped at its limits does not say what the server no longer declares.
    if outcome["truncated"] != true {
        sqlx::query(
            "UPDATE mcp_elements SET declared = NULL, declared_digest = NULL, duplicate = false
             WHERE server_id = $1",
        )
        .bind(server_id)
        .execute(&mut *conn)
        .await?;
    }
    for (list, kind, key_member) in [
        ("tools", Kind::Tool, "name"),
        ("resources", Kind::Resource, "uri"),
        ("resource_templates", Kind::ResourceTemplate, "uriTemplate"),
        ("prompts", Kind::Prompt, "name"),
    ] {
        let mut seen: HashMap<String, (Value, bool)> = HashMap::new();
        for declared in outcome[list].as_array().into_iter().flatten() {
            let Some(declared) = declared.as_object() else {
                continue;
            };
            let kept = keep(kind, declared);
            let key = kept.get(key_member).and_then(Value::as_str);
            let key = storable(key.unwrap_or_default());
            seen.entry(key)
                .and_modify(|(_, duplicate)| *duplicate = true)
                .or_insert((Value::Object(kept), false));
        }
        for (key, (definition, duplicate)) in seen {
            sqlx::query(
                "INSERT INTO mcp_elements (server_id, kind, key, key_digest, declared,
                    declared_digest, duplicate)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (server_id, kind, key_digest) DO UPDATE SET
                    declared = EXCLUDED.declared, declared_digest = EXCLUDED.declared_digest,
                    duplicate = EXCLUDED.duplicate",
            )
            .bind(server_id)
            .bind(kind_name(kind))
            .bind(&key)
            .bind(sha256(&key))
            .bind(definition.to_string())
            .bind(definition_digest(&definition))
            .bind(duplicate)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(before.as_deref() != protocol)
}

/// The enabled servers of the active organizations as the snapshot carries them, each with
/// its sealed credential. An approved element that breaks a rule of this release (an older
/// one approved it) stays out, with a warning, rather than block the snapshot.
pub(crate) async fn for_snapshot(
    conn: &mut PgConnection,
) -> anyhow::Result<Vec<(lgw_mcp::Server, Option<Vec<u8>>)>> {
    let servers = sqlx::query(
        "SELECT s.* FROM mcp_servers s JOIN organizations o ON o.id = s.organization_id
         WHERE s.enabled AND o.status = 'active' ORDER BY s.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(servers.len());
    for r in servers {
        let id: String = r.try_get("id")?;
        let sealed: Option<Vec<u8>> = r.try_get("credential_enc")?;
        let protocol: Option<String> = r.try_get("protocol")?;
        let mut server = lgw_mcp::Server {
            organization_id: r.try_get("organization_id")?,
            name: r.try_get("name")?,
            url: r.try_get("url")?,
            on_premises: r.try_get("on_premises")?,
            credential_header: r.try_get("credential_header")?,
            has_credential: sealed.is_some(),
            timeout_ms: u64::try_from(r.try_get::<i64, _>("timeout_ms")?)?,
            all_projects: r.try_get("all_projects")?,
            project_ids: r.try_get("project_ids")?,
            elicitation: r.try_get("elicitation")?,
            protocol: protocol.as_deref().and_then(lgw_mcp::Protocol::parse),
            instructions: r.try_get("instructions_approved")?,
            tools: Vec::new(),
            resources: Vec::new(),
            resource_templates: Vec::new(),
            prompts: Vec::new(),
            id,
        };
        let approved: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT kind, key, approved FROM mcp_elements
             WHERE server_id = $1 AND approved IS NOT NULL ORDER BY key COLLATE \"C\"",
        )
        .bind(&server.id)
        .fetch_all(&mut *conn)
        .await?;
        for (kind, key, definition) in approved {
            if let Err(why) = add(&mut server, &kind, &definition) {
                tracing::warn!(server = %server.id, kind, key, why, "approved MCP element left out of the snapshot");
            }
        }
        out.push((server, sealed));
    }
    Ok(out)
}

/// Adds an approved definition to the server, or says why it cannot go to the nodes.
fn add(server: &mut lgw_mcp::Server, kind: &str, definition: &str) -> Result<(), String> {
    fn parse<T: serde::de::DeserializeOwned>(definition: Value) -> Result<T, String> {
        serde_json::from_value(definition).map_err(|e| e.to_string())
    }
    let kind: Kind = parse(json!(kind))?;
    let definition: Value = serde_json::from_str(definition).map_err(|e| e.to_string())?;
    if let Some(problem) = problem(kind, &definition) {
        return Err(json!(problem).to_string());
    }
    match kind {
        Kind::Tool => server.tools.push(parse(definition)?),
        Kind::Resource => server.resources.push(parse(definition)?),
        Kind::ResourceTemplate => server.resource_templates.push(parse(definition)?),
        Kind::Prompt => server.prompts.push(parse(definition)?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_digest_ignores_the_order_of_the_members_and_nothing_else() {
        let digest = |text: &str| definition_digest(&serde_json::from_str(text).unwrap());
        let one = digest(r#"{"name": "a", "inputSchema": {"type": "object", "x": [1, 2]}}"#);
        let two = digest(r#"{"inputSchema": {"x": [1, 2], "type": "object"}, "name": "a"}"#);
        assert_eq!(one, two);
        let other = digest(r#"{"name": "a", "inputSchema": {"type": "object", "x": [2, 1]}}"#);
        assert_ne!(one, other);
    }

    #[test]
    fn states_follow_the_two_digests() {
        assert_eq!(state_of(None, Some("a")), "new");
        assert_eq!(state_of(Some("a"), Some("a")), "approved");
        assert_eq!(state_of(Some("a"), Some("b")), "changed");
        assert_eq!(state_of(Some("a"), None), "missing");
    }
}
