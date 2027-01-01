//! MCP servers of an organization (ADR-0064, docs/spec/mcp.md). As for a provider, the
//! credential is sealed with the master key, never returned, and written again when the
//! place it goes to changes. What a server offers is in [`super::mcp_catalog`].

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use lgw_config::secrets::MAX_CREDENTIAL_CHARS;

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::egress::{self, InstallationSettings};
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, no_content, page, parse_body, resource,
    ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;

use super::installation::load_settings;
use super::models::known_projects;
use super::providers::{last_four, yes};

pub(super) const MAX_SERVERS: i64 = 50;
const MAX_PROJECTS: usize = 1000;
const MAX_URL: usize = 2048;
const TIMEOUT_MS: std::ops::RangeInclusive<i64> = 1_000..=600_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServerInput {
    pub(super) name: String,
    pub(super) url: String,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    pub(super) credential_header: Option<String>,
    pub(super) on_premises: bool,
    #[serde(default)]
    all_projects: bool,
    #[serde(default)]
    project_ids: Vec<String>,
    #[serde(default)]
    elicitation: bool,
    #[serde(default = "default_timeout")]
    pub(super) timeout_ms: i64,
    #[serde(default = "yes")]
    pub(super) enabled: bool,
}

fn default_timeout() -> i64 {
    60_000
}

impl ServerInput {
    /// Checks everything that needs no database, and gives `url` its normal form: what is
    /// checked is what the nodes call.
    pub(super) fn validate(&mut self) -> ApiResult<()> {
        if !lgw_mcp::valid_server_name(&self.name) {
            return Err(ApiError::validation(
                "/name",
                "1 to 63 lowercase letters, digits, `-` and `_`, without `__`, starting and ending with a letter or digit",
            ));
        }
        let parsed = url::Url::parse(&self.url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .ok_or_else(|| ApiError::validation("/url", "not a valid http or https URL"))?;
        if parsed.fragment().is_some() || parsed.as_str().len() > MAX_URL {
            return Err(ApiError::validation(
                "/url",
                format!("no fragment, at most {MAX_URL} characters"),
            ));
        }
        self.url = parsed.into();
        if let Some(header) = &self.credential_header {
            let plain = header
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if !plain || !(1..=100).contains(&header.len()) {
                return Err(ApiError::validation(
                    "/credential_header",
                    "1 to 100 letters, digits and `-`",
                ));
            }
            if !lgw_mcp::may_carry_credential(header) {
                return Err(ApiError::unprocessable(
                    "credential_header_not_allowed",
                    format!("{header} belongs to the transport or to the protocol."),
                )
                .field("/credential_header", "reserved header"));
            }
        }
        if !TIMEOUT_MS.contains(&self.timeout_ms) {
            return Err(ApiError::validation(
                "/timeout_ms",
                format!("from {} to {}", TIMEOUT_MS.start(), TIMEOUT_MS.end()),
            ));
        }
        let mut seen = HashSet::new();
        if self.project_ids.len() > MAX_PROJECTS || !self.project_ids.iter().all(|p| seen.insert(p))
        {
            return Err(ApiError::validation(
                "/project_ids",
                format!("at most {MAX_PROJECTS}, without repetitions"),
            ));
        }
        Ok(())
    }
}

/// A credential travels in a header: what a header cannot carry would fail at every call.
fn check_credential(credential: &str) -> ApiResult<()> {
    let printable = credential.bytes().all(|b| matches!(b, 0x20..=0x7e));
    let edges = credential.starts_with(' ') || credential.ends_with(' ');
    if credential.is_empty() || credential.len() > MAX_CREDENTIAL_CHARS || !printable || edges {
        return Err(ApiError::validation(
            "/credential",
            format!("1 to {MAX_CREDENTIAL_CHARS} printable ASCII characters, no space at the ends"),
        ));
    }
    Ok(())
}

pub(crate) fn credential_context(server_id: &str) -> String {
    format!("mcp-server-credential:{server_id}")
}

/// The columns of [`server_json`]: the server and how many elements are in each state (a
/// macro, so that the SQL stays a static string).
macro_rules! server_columns {
    () => {
        "mcp_servers.*, (SELECT jsonb_build_object(
            'new', count(*) FILTER (WHERE approved IS NULL),
            'approved', count(*) FILTER (WHERE approved_digest = declared_digest),
            'changed', count(*) FILTER (WHERE approved_digest <> declared_digest),
            'missing', count(*) FILTER (WHERE declared IS NULL))
          FROM mcp_elements WHERE server_id = mcp_servers.id) AS elements"
    };
}

fn server_json(r: &PgRow, settings: &InstallationSettings) -> ApiResult<Value> {
    let name: String = r.try_get("name")?;
    let configured = r.try_get::<Option<Vec<u8>>, _>("credential_enc")?.is_some();
    let client_url = settings
        .gateway_url
        .as_ref()
        .map(|base| format!("{base}/mcp/{name}"));
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "name": name,
        "url": r.try_get::<String, _>("url")?,
        "credential": {
            "configured": configured,
            "last_four": r.try_get::<Option<String>, _>("credential_last_four")?,
            "updated_at": ts_opt(r.try_get("credential_updated_at")?),
        },
        "credential_header": r.try_get::<Option<String>, _>("credential_header")?,
        "on_premises": r.try_get::<bool, _>("on_premises")?,
        "all_projects": r.try_get::<bool, _>("all_projects")?,
        "project_ids": r.try_get::<Vec<String>, _>("project_ids")?,
        "elicitation": r.try_get::<bool, _>("elicitation")?,
        "timeout_ms": r.try_get::<i64, _>("timeout_ms")?,
        "enabled": r.try_get::<bool, _>("enabled")?,
        "client_url": client_url,
        "last_read": r.try_get::<Option<Value>, _>("last_read")?,
        "elements": r.try_get::<Value, _>("elements")?,
    }))
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let rows = sqlx::query(concat!(
        "SELECT ",
        server_columns!(),
        " FROM mcp_servers WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2)
          ORDER BY id LIMIT $3"
    ))
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let settings = load_settings(&state).await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows
        .iter()
        .map(|r| server_json(r, &settings))
        .collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let fingerprint = format!("POST /organizations/{org_id}/mcp-servers {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let mut input: ServerInput = parse_body(body)?;
        input.validate()?;
        if let Some(c) = &input.credential {
            check_credential(c)?;
        }
        let settings = load_settings(&state).await?;
        egress::check_field(&settings, &org_id, &input.url, "/url").await?;
        let id = new_id("mcp");
        let sealed = input
            .credential
            .as_deref()
            .map(|c| state.vault.seal(&credential_context(&id), c.as_bytes()));
        let mut tx = state.pool.begin().await?;
        // The lock makes the count and the insert one step for this organization.
        sqlx::query("SELECT 1 FROM organizations WHERE id = $1 FOR UPDATE")
            .bind(&org_id)
            .execute(&mut *tx)
            .await?;
        let (servers, taken): (i64, bool) = sqlx::query_as(
            "SELECT count(*), coalesce(bool_or(name = $2), false) FROM mcp_servers
             WHERE organization_id = $1",
        )
        .bind(&org_id)
        .bind(&input.name)
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            return Err(ApiError::conflict(
                "mcp_server_name_taken",
                format!(
                    "The organization already has an MCP server named {}.",
                    input.name
                ),
            )
            .field("/name", "already used"));
        }
        if servers >= MAX_SERVERS {
            return Err(ApiError::unprocessable(
                "mcp_server_limit",
                format!("An organization has at most {MAX_SERVERS} MCP servers."),
            ));
        }
        known_projects(&mut tx, &org_id, &input.project_ids).await?;
        let row = sqlx::query(concat!(
            "INSERT INTO mcp_servers (id, organization_id, name, url, credential_header,
                credential_enc, credential_last_four, credential_updated_at, on_premises,
                all_projects, project_ids, elicitation, timeout_ms, enabled)
             VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $6 IS NULL THEN NULL ELSE now() END,
                $8, $9, $10, $11, $12, $13)
             RETURNING ",
            server_columns!()
        ))
        .bind(&id)
        .bind(&org_id)
        .bind(&input.name)
        .bind(&input.url)
        .bind(&input.credential_header)
        .bind(&sealed)
        .bind(input.credential.as_deref().map(last_four))
        .bind(input.on_premises)
        .bind(input.all_projects)
        .bind(&input.project_ids)
        .bind(input.elicitation)
        .bind(input.timeout_ms)
        .bind(input.enabled)
        .fetch_one(&mut *tx)
        .await?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("mcp_server.created", "mcp_server")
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
            Some(format!("/admin/v1/organizations/{org_id}/mcp-servers/{id}")),
            server_json(&row, &settings)?,
        ))
    })
    .await
}

/// The row of a server, locked when `lock`: who changes a server or its catalog holds it.
pub(crate) async fn fetch(
    conn: &mut PgConnection,
    org_id: &str,
    server_id: &str,
    lock: bool,
) -> ApiResult<PgRow> {
    let sql = if lock {
        concat!(
            "SELECT ",
            server_columns!(),
            " FROM mcp_servers WHERE id = $1 AND organization_id = $2 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT ",
            server_columns!(),
            " FROM mcp_servers WHERE id = $1 AND organization_id = $2"
        )
    };
    sqlx::query(sql)
        .bind(server_id)
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, server_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let settings = load_settings(&state).await?;
    let mut conn = state.pool.acquire().await?;
    let row = fetch(&mut conn, &org_id, &server_id, false).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        server_json(&row, &settings)?,
    ))
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, server_id)): Path<(String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let Value::Object(mut fields) = patch else {
        return Err(ApiError::validation("", "expected a JSON object"));
    };
    if fields.contains_key("name") {
        return Err(ApiError::validation(
            "/name",
            "the name of an MCP server cannot change",
        ));
    }
    let credential = fields.remove("credential");
    let settings = load_settings(&state).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &server_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let stored_url: String = row.try_get("url")?;
    let stored_header: Option<String> = row.try_get("credential_header")?;
    let sealed: Option<Vec<u8>> = row.try_get("credential_enc")?;
    let mut target = json!({
        "name": row.try_get::<String, _>("name")?,
        "url": stored_url,
        "on_premises": row.try_get::<bool, _>("on_premises")?,
        "all_projects": row.try_get::<bool, _>("all_projects")?,
        "project_ids": row.try_get::<Vec<String>, _>("project_ids")?,
        "elicitation": row.try_get::<bool, _>("elicitation")?,
        "timeout_ms": row.try_get::<i64, _>("timeout_ms")?,
        "enabled": row.try_get::<bool, _>("enabled")?,
    });
    if let Some(header) = &stored_header {
        target["credential_header"] = json!(header);
    }
    let projects_changed = fields.contains_key("project_ids");
    merge_patch(&mut target, &Value::Object(fields));
    let mut input: ServerInput = parse_body(target)?;
    input.validate()?;
    let moved = input.url != stored_url || input.credential_header != stored_header;
    if moved && sealed.is_some() && credential.is_none() {
        return Err(ApiError::unprocessable(
            "credential_destination_changed",
            "Changing url or credential_header needs the credential in the same request (null to remove it).",
        ));
    }
    if input.url != stored_url {
        egress::check_field(&settings, &org_id, &input.url, "/url").await?;
    }
    if projects_changed {
        known_projects(&mut tx, &org_id, &input.project_ids).await?;
    }
    let rewritten = credential.is_some();
    let (sealed, four) = match credential {
        None => (sealed, row.try_get("credential_last_four")?),
        Some(Value::Null) => (None, None),
        Some(Value::String(c)) => {
            check_credential(&c)?;
            let context = credential_context(&server_id);
            (
                Some(state.vault.seal(&context, c.as_bytes())),
                Some(last_four(&c)),
            )
        }
        Some(_) => return Err(ApiError::validation("/credential", "a string or null")),
    };
    let updated = sqlx::query(concat!(
        "UPDATE mcp_servers SET url = $2, credential_header = $3, credential_enc = $4,
            credential_last_four = $5,
            credential_updated_at = CASE WHEN NOT $6 THEN credential_updated_at
                WHEN $4 IS NULL THEN NULL ELSE now() END,
            on_premises = $7, all_projects = $8, project_ids = $9, elicitation = $10,
            timeout_ms = $11, enabled = $12, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING ",
        server_columns!()
    ))
    .bind(&server_id)
    .bind(&input.url)
    .bind(&input.credential_header)
    .bind(&sealed)
    .bind(&four as &Option<String>)
    .bind(rewritten)
    .bind(input.on_premises)
    .bind(input.all_projects)
    .bind(&input.project_ids)
    .bind(input.elicitation)
    .bind(input.timeout_ms)
    .bind(input.enabled)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("mcp_server.updated", "mcp_server")
            .resource(&server_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        server_json(&updated, &settings)?,
    ))
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, server_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &server_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    sqlx::query("DELETE FROM mcp_servers WHERE id = $1")
        .bind(&server_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("mcp_server.deleted", "mcp_server")
            .resource(&server_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}
