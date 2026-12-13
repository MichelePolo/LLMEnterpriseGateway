//! Providers and their deployments. Credentials are sealed with the master key and never
//! returned; a destination change needs a new credential in the same request.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::egress;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, no_content, page, parse_body, resource,
    ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;

use super::installation::load_settings;

pub const FAMILIES: [&str; 8] = [
    "anthropic",
    "openai",
    "xai",
    "google",
    "openai_compatible",
    "ollama",
    "vllm",
    "lmstudio",
];

/// Self-hosted families are served by the `openai-compatible` adapter and need a URL;
/// vendor families go through Bifrost (ADR-0018).
pub fn self_hosted(family: &str) -> bool {
    matches!(family, "openai_compatible" | "ollama" | "vllm" | "lmstudio")
}

fn vendor_url(family: &str) -> &'static str {
    match family {
        "anthropic" => "https://api.anthropic.com",
        "openai" => "https://api.openai.com/v1",
        "xai" => "https://api.x.ai/v1",
        _ => "https://generativelanguage.googleapis.com",
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Timeouts {
    #[serde(default = "d_connect")]
    pub connect_ms: u64,
    #[serde(default = "d_first_byte")]
    pub first_byte_ms: u64,
    #[serde(default = "d_stream_idle")]
    pub stream_idle_ms: u64,
    #[serde(default = "d_total")]
    pub total_ms: u64,
}

fn d_connect() -> u64 {
    5_000
}
fn d_first_byte() -> u64 {
    60_000
}
fn d_stream_idle() -> u64 {
    300_000
}
fn d_total() -> u64 {
    900_000
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect_ms: d_connect(),
            first_byte_ms: d_first_byte(),
            stream_idle_ms: d_stream_idle(),
            total_ms: d_total(),
        }
    }
}

impl Timeouts {
    fn validate(&self) -> ApiResult<()> {
        let rules = [
            ("connect_ms", self.connect_ms, 100),
            ("first_byte_ms", self.first_byte_ms, 100),
            ("stream_idle_ms", self.stream_idle_ms, 1_000),
            ("total_ms", self.total_ms, 1_000),
        ];
        for (name, value, min) in rules {
            if value < min {
                return Err(ApiError::validation(
                    &format!("/timeouts/{name}"),
                    format!("at least {min}"),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderInput {
    name: String,
    family: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    extra_headers: BTreeMap<String, String>,
    #[serde(default)]
    timeouts: Timeouts,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

fn credential_context(provider_id: &str) -> String {
    format!("provider-credential:{provider_id}")
}

fn last_four(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

fn provider_json(r: &PgRow) -> ApiResult<Value> {
    let family: String = r.try_get("family")?;
    let base_url: Option<String> = r.try_get("base_url")?;
    let configured = r.try_get::<Option<Vec<u8>>, _>("credential_enc")?.is_some();
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "name": r.try_get::<String, _>("name")?,
        "base_url": base_url.unwrap_or_else(|| vendor_url(&family).to_string()),
        "family": family,
        "credential": {
            "configured": configured,
            "last_four": r.try_get::<Option<String>, _>("credential_last_four")?,
            "updated_at": ts_opt(r.try_get("credential_updated_at")?),
        },
        "extra_headers": r.try_get::<Value, _>("extra_headers")?,
        "timeouts": r.try_get::<Value, _>("timeouts")?,
        "enabled": r.try_get::<bool, _>("enabled")?,
        "health": {"status": "unknown", "checked_at": null},
    }))
}

fn validate_name(name: &str) -> ApiResult<()> {
    if name.trim().is_empty() || name.len() > 200 {
        return Err(ApiError::validation("/name", "1 to 200 characters"));
    }
    Ok(())
}

/// The parsed, normalized form of a provider URL: what is checked is what is served.
fn normalize_url(raw: &str) -> ApiResult<String> {
    let parsed =
        url::Url::parse(raw).map_err(|_| ApiError::validation("/base_url", "not a valid URL"))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ApiError::validation("/base_url", "no query or fragment"));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

/// Checks family, URL and egress; returns the URL to store (`None` = vendor default).
async fn destination(
    state: &AppState,
    org_id: &str,
    family: &str,
    base_url: Option<&str>,
) -> ApiResult<Option<String>> {
    if !FAMILIES.contains(&family) {
        return Err(ApiError::validation("/family", "unknown provider family"));
    }
    match base_url {
        None if self_hosted(family) => Err(ApiError::unprocessable(
            "base_url_required",
            "Self-hosted providers need base_url.",
        )),
        None => Ok(None),
        Some(raw) => {
            let url = normalize_url(raw)?;
            egress::check(&load_settings(state).await?, org_id, &url).await?;
            Ok(Some(url))
        }
    }
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let rows = sqlx::query(
        "SELECT * FROM providers WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2) ORDER BY id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(provider_json).collect::<ApiResult<_>>()?;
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
    let fingerprint = format!("POST /organizations/{org_id}/providers {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: ProviderInput = parse_body(body)?;
        validate_name(&input.name)?;
        input.timeouts.validate()?;
        let base_url = destination(&state, &org_id, &input.family, input.base_url.as_deref()).await?;
        let id = new_id("prv");
        let sealed = input
            .credential
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| state.vault.seal(&credential_context(&id), c.as_bytes()));
        let mut tx = state.pool.begin().await?;
        let row = sqlx::query(
            "INSERT INTO providers (id, organization_id, name, family, base_url, credential_enc,
                credential_last_four, credential_updated_at, extra_headers, timeouts, enabled)
             VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $6 IS NULL THEN NULL ELSE now() END, $8, $9, $10)
             RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(input.name.trim())
        .bind(&input.family)
        .bind(&base_url)
        .bind(&sealed)
        .bind(input.credential.as_deref().map(last_four))
        .bind(json!(input.extra_headers))
        .bind(json!(input.timeouts))
        .bind(input.enabled)
        .fetch_one(&mut *tx)
        .await?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("provider.created", "provider").resource(&id).org(&org_id),
        )
        .await?;
        tx.commit().await?;
        state.config_changed();
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!("/admin/v1/organizations/{org_id}/providers/{id}")),
            provider_json(&row)?,
        ))
    })
    .await
}

async fn fetch_provider(
    conn: &mut PgConnection,
    org_id: &str,
    provider_id: &str,
    lock: bool,
) -> ApiResult<PgRow> {
    let sql = if lock {
        "SELECT * FROM providers WHERE id = $1 AND organization_id = $2 FOR UPDATE"
    } else {
        "SELECT * FROM providers WHERE id = $1 AND organization_id = $2"
    };
    sqlx::query(sql)
        .bind(provider_id)
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, provider_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let row = fetch_provider(&mut conn, &org_id, &provider_id, false).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        provider_json(&row)?,
    ))
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id)): Path<(String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let obj = patch
        .as_object()
        .ok_or_else(|| ApiError::validation("", "expected a JSON object"))?;
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "name" | "base_url" | "credential" | "extra_headers" | "timeouts" | "enabled"
        ) {
            return Err(ApiError::validation(
                &format!("/{k}"),
                "unknown or read-only field",
            ));
        }
    }
    let mut tx = state.pool.begin().await?;
    let row = fetch_provider(&mut tx, &org_id, &provider_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let family: String = row.try_get("family")?;
    let stored_url: Option<String> = row.try_get("base_url")?;
    let mut target = json!({
        "name": row.try_get::<String, _>("name")?,
        "extra_headers": row.try_get::<Value, _>("extra_headers")?,
        "timeouts": row.try_get::<Value, _>("timeouts")?,
        "enabled": row.try_get::<bool, _>("enabled")?,
    });
    if let Some(u) = &stored_url {
        target["base_url"] = json!(u);
    }
    let credential_patch = obj.get("credential").cloned();
    let mut rest = patch.clone();
    rest.as_object_mut()
        .expect("checked above")
        .remove("credential");
    merge_patch(&mut target, &rest);
    target["family"] = json!(family);
    let input: ProviderInput = parse_body(target)?;
    validate_name(&input.name)?;
    input.timeouts.validate()?;
    let new_url = input.base_url.as_deref().map(normalize_url).transpose()?;
    let url_changed = new_url != stored_url;
    if url_changed && credential_patch.is_none() {
        return Err(ApiError::unprocessable(
            "credential_destination_changed",
            "Changing base_url needs the credential in the same request (null to remove it).",
        ));
    }
    let base_url = if url_changed {
        destination(&state, &org_id, &family, new_url.as_deref()).await?
    } else {
        stored_url
    };
    let (sealed, four, cred_changed) = match credential_patch {
        None => (
            row.try_get::<Option<Vec<u8>>, _>("credential_enc")?,
            row.try_get::<Option<String>, _>("credential_last_four")?,
            false,
        ),
        Some(Value::Null) => (None, None, true),
        Some(Value::String(c)) if !c.is_empty() => (
            Some(
                state
                    .vault
                    .seal(&credential_context(&provider_id), c.as_bytes()),
            ),
            Some(last_four(&c)),
            true,
        ),
        Some(_) => {
            return Err(ApiError::validation(
                "/credential",
                "a non-empty string or null",
            ));
        }
    };
    let updated = sqlx::query(
        "UPDATE providers SET name = $2, base_url = $3, credential_enc = $4, credential_last_four = $5,
            credential_updated_at = CASE WHEN $6 THEN now() ELSE credential_updated_at END,
            extra_headers = $7, timeouts = $8, enabled = $9, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&provider_id)
    .bind(input.name.trim())
    .bind(&base_url)
    .bind(&sealed)
    .bind(&four)
    .bind(cred_changed)
    .bind(json!(input.extra_headers))
    .bind(json!(input.timeouts))
    .bind(input.enabled)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("provider.updated", "provider")
            .resource(&provider_id)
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
        provider_json(&updated)?,
    ))
}

/// Names of the models whose route targets any of `deployment_ids`.
async fn models_using(
    conn: &mut PgConnection,
    org_id: &str,
    deployment_ids: &[String],
) -> ApiResult<Vec<String>> {
    let mut names = Vec::new();
    for d in deployment_ids {
        let found: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM logical_models WHERE organization_id = $1
             AND body->'route'->'targets' @> jsonb_build_array(jsonb_build_object('deployment_id', $2::text))",
        )
        .bind(org_id)
        .bind(d)
        .fetch_all(&mut *conn)
        .await?;
        names.extend(found);
    }
    names.sort();
    names.dedup();
    Ok(names)
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch_provider(&mut tx, &org_id, &provider_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let deployments: Vec<String> =
        sqlx::query_scalar("SELECT id FROM deployments WHERE provider_id = $1")
            .bind(&provider_id)
            .fetch_all(&mut *tx)
            .await?;
    let users = models_using(&mut tx, &org_id, &deployments).await?;
    if !users.is_empty() {
        return Err(ApiError::conflict(
            "provider_in_use",
            format!("Used by the routes of: {}", users.join(", ")),
        ));
    }
    sqlx::query("DELETE FROM deployments WHERE provider_id = $1")
        .bind(&provider_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM providers WHERE id = $1")
        .bind(&provider_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("provider.deleted", "provider")
            .resource(&provider_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}

// ------------------------------------------------------------- deployments

/// Capability overrides as the Admin API names them; absent means "family default".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embeddings: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opaque_reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_caching: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logprobs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_n: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_freeform_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
}

impl Capabilities {
    /// Effective capabilities: family defaults (in 6.1 only `chat`) merged with overrides.
    pub fn effective(&self) -> Capabilities {
        Capabilities {
            chat: Some(self.chat.unwrap_or(true)),
            ..self.clone()
        }
    }

    fn validate(&self) -> ApiResult<()> {
        if self.context_window == Some(0) || self.max_output_tokens == Some(0) {
            return Err(ApiError::validation(
                "/capabilities",
                "token counts start at 1",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeploymentInput {
    name: String,
    upstream_model: String,
    #[serde(default)]
    capabilities: Capabilities,
    #[serde(default = "yes")]
    enabled: bool,
}

impl DeploymentInput {
    fn validate(&self) -> ApiResult<()> {
        validate_name(&self.name)?;
        if self.upstream_model.trim().is_empty() || self.upstream_model.len() > 200 {
            return Err(ApiError::validation(
                "/upstream_model",
                "1 to 200 characters",
            ));
        }
        self.capabilities.validate()
    }
}

fn deployment_json(r: &PgRow) -> ApiResult<Value> {
    let overrides: Capabilities = serde_json::from_value(r.try_get("capability_overrides")?)
        .map_err(|_| ApiError::internal())?;
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "provider_id": r.try_get::<String, _>("provider_id")?,
        "name": r.try_get::<String, _>("name")?,
        "upstream_model": r.try_get::<String, _>("upstream_model")?,
        "capabilities": overrides.effective(),
        "capability_overrides": overrides,
        "enabled": r.try_get::<bool, _>("enabled")?,
    }))
}

pub async fn list_deployments(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, provider_id)): Path<(String, String)>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    let rows = sqlx::query(
        "SELECT * FROM deployments WHERE organization_id = $1 AND provider_id = $2
           AND ($3::text IS NULL OR id > $3) ORDER BY id LIMIT $4",
    )
    .bind(&org_id)
    .bind(&provider_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(deployment_json).collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

pub async fn create_deployment(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let fingerprint =
        format!("POST /organizations/{org_id}/providers/{provider_id}/deployments {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: DeploymentInput = parse_body(body)?;
        input.validate()?;
        let mut tx = state.pool.begin().await?;
        fetch_provider(&mut tx, &org_id, &provider_id, true).await?;
        let id = new_id("dep");
        let row = sqlx::query(
            "INSERT INTO deployments (id, organization_id, provider_id, name, upstream_model, capability_overrides, enabled)
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(&provider_id)
        .bind(input.name.trim())
        .bind(input.upstream_model.trim())
        .bind(json!(input.capabilities))
        .bind(input.enabled)
        .fetch_one(&mut *tx)
        .await?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("deployment.created", "deployment").resource(&id).org(&org_id),
        )
        .await?;
        tx.commit().await?;
        state.config_changed();
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!("/admin/v1/organizations/{org_id}/providers/{provider_id}/deployments/{id}")),
            deployment_json(&row)?,
        ))
    })
    .await
}

async fn fetch_deployment(
    conn: &mut PgConnection,
    org_id: &str,
    provider_id: &str,
    id: &str,
    lock: bool,
) -> ApiResult<PgRow> {
    let sql = if lock {
        "SELECT * FROM deployments WHERE id = $1 AND organization_id = $2 AND provider_id = $3 FOR UPDATE"
    } else {
        "SELECT * FROM deployments WHERE id = $1 AND organization_id = $2 AND provider_id = $3"
    };
    sqlx::query(sql)
        .bind(id)
        .bind(org_id)
        .bind(provider_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get_deployment(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, provider_id, deployment_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let row = fetch_deployment(&mut conn, &org_id, &provider_id, &deployment_id, false).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        deployment_json(&row)?,
    ))
}

pub async fn patch_deployment(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id, deployment_id)): Path<(String, String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch_deployment(&mut tx, &org_id, &provider_id, &deployment_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let current = deployment_json(&row)?;
    let mut target = json!({
        "name": current["name"],
        "upstream_model": current["upstream_model"],
        "capabilities": current["capability_overrides"],
        "enabled": current["enabled"],
    });
    merge_patch(&mut target, &patch);
    let input: DeploymentInput = parse_body(target)?;
    input.validate()?;
    let updated = sqlx::query(
        "UPDATE deployments SET name = $2, upstream_model = $3, capability_overrides = $4, enabled = $5,
            revision = revision + 1, updated_at = now() WHERE id = $1 RETURNING *",
    )
    .bind(&deployment_id)
    .bind(input.name.trim())
    .bind(input.upstream_model.trim())
    .bind(json!(input.capabilities))
    .bind(input.enabled)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("deployment.updated", "deployment")
            .resource(&deployment_id)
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
        deployment_json(&updated)?,
    ))
}

pub async fn delete_deployment(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id, deployment_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch_deployment(&mut tx, &org_id, &provider_id, &deployment_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let users = models_using(&mut tx, &org_id, std::slice::from_ref(&deployment_id)).await?;
    if !users.is_empty() {
        return Err(ApiError::conflict(
            "deployment_in_use",
            format!("Used by the routes of: {}", users.join(", ")),
        ));
    }
    sqlx::query("DELETE FROM deployments WHERE id = $1")
        .bind(&deployment_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("deployment.deleted", "deployment")
            .resource(&deployment_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}
