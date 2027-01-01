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
use time::OffsetDateTime;

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::egress;
use crate::error::{ApiError, ApiResult};
use crate::health;
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, no_content, page, parse_body,
    plain_name, resource, ts, ts_opt,
};
use crate::idempotency;
use crate::state::AppState;
use lgw_config::secrets::MAX_CREDENTIAL_CHARS;
use lgw_provider_probe::ProviderTestRequest;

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
pub(super) struct ProviderInput {
    pub(super) name: String,
    pub(super) family: String,
    #[serde(default)]
    pub(super) base_url: Option<String>,
    #[serde(default)]
    on_premises: Option<bool>,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    pub(super) extra_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) default_context_window: Option<u32>,
    #[serde(default)]
    pub(super) timeouts: Timeouts,
    #[serde(default = "yes")]
    pub(super) enabled: bool,
}

impl ProviderInput {
    pub(super) fn validate(&self, family: &str) -> ApiResult<()> {
        validate_name(&self.name)?;
        self.timeouts.validate()?;
        match self.default_context_window {
            Some(0) => Err(ApiError::validation(
                "/default_context_window",
                "token counts start at 1",
            )),
            // Bifrost lists the context of every vendor model: there is no server default.
            Some(_) if !self_hosted(family) => Err(ApiError::validation(
                "/default_context_window",
                "only for self-hosted families",
            )),
            _ => Ok(()),
        }
    }

    /// `on_premises` to store (ADR-0039): never for the vendor families, a choice the
    /// admin must make for `openai_compatible`, true by default for the other
    /// self-hosted families.
    pub(super) fn on_premises(&self, family: &str) -> ApiResult<bool> {
        match (self_hosted(family), self.on_premises) {
            (false, Some(true)) => Err(ApiError::unprocessable(
                "on_premises_not_allowed",
                "The vendor families are never hosted in house.",
            )),
            (false, _) => Ok(false),
            (true, None) if family == "openai_compatible" => Err(ApiError::unprocessable(
                "on_premises_required",
                "Say whether the openai_compatible server is hosted in house (on_premises).",
            )),
            (true, v) => Ok(v.unwrap_or(true)),
        }
    }
}

pub(crate) fn yes() -> bool {
    true
}

pub(crate) fn credential_context(provider_id: &str) -> String {
    format!("provider-credential:{provider_id}")
}

pub(crate) fn last_four(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

/// How nodes reach a provider: self-hosted families directly, the others through the
/// Bifrost sidecar, which holds the vendor endpoint and key (ADR-0018).
fn traffic(family: &str, base_url: &str, bifrost_url: &str) -> Value {
    if self_hosted(family) {
        json!({"via": "direct", "address": base_url})
    } else {
        json!({"via": "bifrost", "address": bifrost_url})
    }
}

/// The provider as the Admin API returns it, with its `health` ([`crate::health`]).
fn provider_json(r: &PgRow, bifrost_url: &str, health: Value) -> ApiResult<Value> {
    let family: String = r.try_get("family")?;
    let base_url: String = r
        .try_get::<Option<String>, _>("base_url")?
        .unwrap_or_else(|| vendor_url(&family).to_string());
    let configured = r.try_get::<Option<Vec<u8>>, _>("credential_enc")?.is_some();
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "name": r.try_get::<String, _>("name")?,
        "traffic": traffic(&family, &base_url, bifrost_url),
        "capability_defaults": family_defaults(&family),
        "base_url": base_url,
        "family": family,
        "on_premises": r.try_get::<bool, _>("on_premises")?,
        "credential": {
            "configured": configured,
            "last_four": r.try_get::<Option<String>, _>("credential_last_four")?,
            "updated_at": ts_opt(r.try_get("credential_updated_at")?),
        },
        "extra_headers": r.try_get::<Value, _>("extra_headers")?,
        "default_context_window": r.try_get::<Option<i64>, _>("default_context_window")?,
        "timeouts": r.try_get::<Value, _>("timeouts")?,
        "enabled": r.try_get::<bool, _>("enabled")?,
        "health": health,
    }))
}

fn validate_name(name: &str) -> ApiResult<()> {
    if name.trim().is_empty() || name.len() > 200 {
        return Err(ApiError::validation("/name", "1 to 200 characters"));
    }
    plain_name("/name", name)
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
pub(super) async fn destination(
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
    let healths = health::for_org(&state.pool, &org_id, None, OffsetDateTime::now_utc()).await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows
        .iter()
        .map(|r| {
            let id: String = r.try_get("id")?;
            provider_json(r, &state.bifrost_url, healths.json(&id))
        })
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
    let fingerprint = format!("POST /organizations/{org_id}/providers {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: ProviderInput = parse_body(body)?;
        input.validate(&input.family)?;
        let base_url = destination(&state, &org_id, &input.family, input.base_url.as_deref()).await?;
        let on_premises = input.on_premises(&input.family)?;
        let id = new_id("prv");
        let sealed = input
            .credential
            .as_deref()
            .filter(|c| !c.is_empty())
            .map(|c| state.vault.seal(&credential_context(&id), c.as_bytes()));
        let mut tx = state.pool.begin().await?;
        let row = sqlx::query(
            "INSERT INTO providers (id, organization_id, name, family, base_url, credential_enc,
                credential_last_four, credential_updated_at, extra_headers, timeouts, enabled,
                default_context_window, on_premises)
             VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $6 IS NULL THEN NULL ELSE now() END, $8, $9, $10, $11, $12)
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
        .bind(input.default_context_window.map(i64::from))
        .bind(on_premises)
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
            provider_json(
                &row,
                &state.bifrost_url,
                health::report(&[], OffsetDateTime::now_utc()).to_json(),
            )?,
        ))
    })
    .await
}

/// `ProviderHealth` of one provider now.
async fn provider_health(state: &AppState, org_id: &str, provider_id: &str) -> ApiResult<Value> {
    let now = OffsetDateTime::now_utc();
    let reports = health::for_org(&state.pool, org_id, Some(provider_id), now).await?;
    Ok(reports.json(provider_id))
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
    let health = provider_health(&state, &org_id, &provider_id).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        provider_json(&row, &state.bifrost_url, health)?,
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
            "name"
                | "base_url"
                | "on_premises"
                | "credential"
                | "extra_headers"
                | "default_context_window"
                | "timeouts"
                | "enabled"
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
        "on_premises": row.try_get::<bool, _>("on_premises")?,
    });
    if let Some(u) = &stored_url {
        target["base_url"] = json!(u);
    }
    if let Some(n) = row.try_get::<Option<i64>, _>("default_context_window")? {
        target["default_context_window"] = json!(n);
    }
    let credential_patch = obj.get("credential").cloned();
    let mut rest = patch.clone();
    rest.as_object_mut()
        .expect("checked above")
        .remove("credential");
    merge_patch(&mut target, &rest);
    target["family"] = json!(family);
    let input: ProviderInput = parse_body(target)?;
    input.validate(&family)?;
    let on_premises = input.on_premises(&family)?;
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
            extra_headers = $7, timeouts = $8, enabled = $9, default_context_window = $10,
            on_premises = $11, revision = revision + 1, updated_at = now()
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
    .bind(input.default_context_window.map(i64::from))
    .bind(on_premises)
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
    let health = provider_health(&state, &org_id, &provider_id).await?;
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        provider_json(&updated, &state.bifrost_url, health)?,
    ))
}

#[derive(Deserialize)]
pub struct TestQuery {
    pub(crate) node_id: Option<String>,
}

/// What a connection test needs about a provider, saved or not.
struct TestTarget {
    provider_id: Option<String>,
    family: String,
    base_url: Option<String>,
    credential: Option<String>,
    extra_headers: BTreeMap<String, String>,
    connect_ms: u64,
}

/// Runs a connection test of `org_id` where ADR-0035 says ([`crate::provider_tests`]).
async fn run_test(
    state: &AppState,
    who: &Principal,
    org_id: String,
    t: TestTarget,
    node_id: Option<&str>,
) -> ApiResult<Json<Value>> {
    let direct = self_hosted(&t.family);
    if direct && t.base_url.is_none() {
        return Err(ApiError::internal());
    }
    let settings = load_settings(state).await?;
    let request = ProviderTestRequest {
        egress_allowlist: settings.rules_for(&org_id),
        organization_id: org_id,
        provider_id: t.provider_id,
        family: t.family,
        // Vendor families go through Bifrost: their address and headers are not sent.
        base_url: t.base_url.filter(|_| direct),
        credential: t.credential,
        extra_headers: if direct {
            t.extra_headers
        } else {
            BTreeMap::new()
        },
        connect_ms: t.connect_ms,
    };
    Ok(Json(
        crate::provider_tests::run(state, who, request, node_id).await?,
    ))
}

/// `POST .../providers/{id}/test`: lists the models a provider offers with what the
/// server declares about them (`lgw-provider-probe`): a self-hosted server directly, a
/// vendor family through Bifrost, with the saved credential, as the nodes send it. A
/// connected node runs it when there is one, the control plane otherwise (ADR-0035).
/// Always 200, failures included.
pub async fn test(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, provider_id)): Path<(String, String)>,
    Query(q): Query<TestQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if q.node_id.is_some() {
        who.require_installation_admin()?;
    }
    // The row is read on a pooled connection that goes back before the outbound calls.
    let row = {
        let mut conn = state.pool.acquire().await?;
        fetch_provider(&mut conn, &org_id, &provider_id, false).await?
    };
    let timeouts: Timeouts =
        serde_json::from_value(row.try_get("timeouts")?).map_err(|_| ApiError::internal())?;
    let credential = match row.try_get::<Option<Vec<u8>>, _>("credential_enc")? {
        Some(sealed) => Some(
            String::from_utf8(
                state
                    .vault
                    .open(&credential_context(&provider_id), &sealed)
                    .map_err(|_| ApiError::internal())?,
            )
            .map_err(|_| ApiError::internal())?,
        ),
        None => None,
    };
    let target = TestTarget {
        family: row.try_get("family")?,
        base_url: row.try_get("base_url")?,
        credential,
        extra_headers: serde_json::from_value(row.try_get("extra_headers")?)
            .map_err(|_| ApiError::internal())?,
        connect_ms: timeouts.connect_ms,
        provider_id: Some(provider_id),
    };
    run_test(&state, &who, org_id, target, q.node_id.as_deref()).await
}

/// `POST .../provider-tests`: the test of a configuration before saving it, with the
/// checks of a save (family, address, egress rules). Nothing is stored: the credential
/// serves this call only, and reaches the node that runs the test encrypted for that node.
pub async fn test_draft(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(q): Query<TestQuery>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if q.node_id.is_some() {
        who.require_installation_admin()?;
    }
    let input: ProviderInput = parse_body(body)?;
    input.validate(&input.family)?;
    let base_url = destination(&state, &org_id, &input.family, input.base_url.as_deref()).await?;
    let credential = input.credential.filter(|c| !c.is_empty());
    // The longest credential a node accepts, as for a saved one.
    if credential
        .as_ref()
        .is_some_and(|c| c.chars().count() > MAX_CREDENTIAL_CHARS)
    {
        return Err(ApiError::validation(
            "/credential",
            format!("at most {MAX_CREDENTIAL_CHARS} characters"),
        ));
    }
    let target = TestTarget {
        provider_id: None,
        family: input.family,
        base_url,
        credential,
        extra_headers: input.extra_headers,
        connect_ms: input.timeouts.connect_ms,
    };
    run_test(&state, &who, org_id, target, q.node_id.as_deref()).await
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
    /// Tools in streaming requests (ADR-0056). Not set, it follows `tools`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streaming_tools: Option<bool>,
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
    /// The model's own maximum: it only bounds the provider's default context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
}

/// Values a deployment of `family` takes for the capabilities it does not set
/// (docs/spec/inference-api.md#valori-di-partenza-delle-capacità). Self-hosted families
/// only get what the server does whatever the model; the rest comes from the provider test.
pub fn family_defaults(family: &str) -> Capabilities {
    let vendor = matches!(family, "anthropic" | "openai" | "xai" | "google");
    let on = |yes: bool| Some(yes);
    Capabilities {
        chat: on(true),
        embeddings: on(false),
        tools: on(vendor),
        // No value of its own: it follows `tools` (docs/spec/inference-api.md).
        streaming_tools: None,
        parallel_tool_calls: on(vendor),
        vision: on(vendor),
        documents: on(matches!(family, "anthropic" | "openai" | "google")),
        reasoning: on(vendor),
        // xAI's encrypted reasoning exists only on Responses, which Bifrost does not
        // forward faithfully: on the unified Chat route there is none (bifrost.md).
        opaque_reasoning: on(matches!(family, "anthropic" | "openai" | "google")),
        prompt_caching: on(family == "anthropic"),
        structured_output: on(vendor || matches!(family, "ollama" | "vllm" | "lmstudio")),
        logprobs: on(matches!(family, "openai" | "vllm")),
        supports_n: on(matches!(family, "openai" | "vllm")),
        supports_freeform_tools: on(family == "openai"),
        hosted_tools: None,
        context_window: None,
        max_context_window: None,
        max_output_tokens: None,
    }
}

/// The context window of a deployment that does not set its own, from the provider's
/// `default_context_window` and the deployment's `max_context_window`
/// (docs/spec/inference-api.md#finestra-di-contesto). `None` means unknown: nodes then do
/// no check.
pub fn inherited_context_window(
    server_default: Option<u32>,
    model_max: Option<u32>,
) -> Option<u32> {
    // Michele's rule (2026-12-15): the server default, never above what the model handles;
    // without a server default nothing says what the server serves, the model's maximum
    // included (Ollama serves less and truncates in silence).
    server_default.map(|d| model_max.map_or(d, |m| d.min(m)))
}

impl Capabilities {
    /// Effective capabilities: the overrides, the family defaults where none is set, and
    /// for the context window the provider's server default.
    pub fn effective(&self, family: &str, default_context_window: Option<u32>) -> Capabilities {
        let d = family_defaults(family);
        Capabilities {
            chat: self.chat.or(d.chat),
            embeddings: self.embeddings.or(d.embeddings),
            tools: self.tools.or(d.tools),
            streaming_tools: self.streaming_tools.or(self.tools).or(d.tools),
            parallel_tool_calls: self.parallel_tool_calls.or(d.parallel_tool_calls),
            vision: self.vision.or(d.vision),
            documents: self.documents.or(d.documents),
            reasoning: self.reasoning.or(d.reasoning),
            opaque_reasoning: self.opaque_reasoning.or(d.opaque_reasoning),
            prompt_caching: self.prompt_caching.or(d.prompt_caching),
            structured_output: self.structured_output.or(d.structured_output),
            logprobs: self.logprobs.or(d.logprobs),
            supports_n: self.supports_n.or(d.supports_n),
            supports_freeform_tools: self.supports_freeform_tools.or(d.supports_freeform_tools),
            hosted_tools: self.hosted_tools.clone().or(d.hosted_tools),
            context_window: self.context_window.or_else(|| {
                inherited_context_window(default_context_window, self.max_context_window)
            }),
            max_context_window: self.max_context_window,
            max_output_tokens: self.max_output_tokens.or(d.max_output_tokens),
        }
    }

    fn validate(&self) -> ApiResult<()> {
        if [
            self.context_window,
            self.max_context_window,
            self.max_output_tokens,
        ]
        .contains(&Some(0))
        {
            return Err(ApiError::validation(
                "/capabilities",
                "token counts start at 1",
            ));
        }
        if let (Some(own), Some(max)) = (self.context_window, self.max_context_window)
            && own > max
        {
            return Err(ApiError::validation(
                "/capabilities/context_window",
                "at most max_context_window",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeploymentInput {
    pub(super) name: String,
    pub(super) upstream_model: String,
    #[serde(default)]
    pub(super) capabilities: Capabilities,
    #[serde(default)]
    pub(super) remote_execution: bool,
    #[serde(default = "yes")]
    pub(super) enabled: bool,
}

impl DeploymentInput {
    pub(super) fn validate(&self) -> ApiResult<()> {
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

/// Every query feeding [`deployment_json`] also selects what the deployment takes from its
/// provider, and its observed capabilities (a macro, so that the SQL stays a static
/// string). An observed capability is stale when the deployment no longer has the model
/// tested, or its provider changed family or address since (docs/spec/capability-tests.md).
macro_rules! provider_of_row {
    () => {
        "(SELECT family FROM providers WHERE providers.id = deployments.provider_id) AS family,
         (SELECT default_context_window FROM providers WHERE providers.id = deployments.provider_id)
            AS default_context_window,
         (SELECT jsonb_agg(jsonb_build_object(
              'capability', o.capability, 'outcome', o.outcome, 'code', o.code,
              'test_id', o.test_id, 'tested_at', o.tested_at, 'suite_version', o.suite_version,
              'upstream_model', o.upstream_model,
              'stale', o.upstream_model <> deployments.upstream_model
                  OR o.provider_id <> deployments.provider_id OR o.provider_family <> pr.family
                  OR o.provider_address IS DISTINCT FROM pr.base_url))
          FROM observed_capabilities o JOIN providers pr ON pr.id = deployments.provider_id
          WHERE o.deployment_id = deployments.id) AS observed"
    };
}

/// `ObservedCapabilities` from the `observed` column of [`provider_of_row`].
fn observed_json(observed: Option<Value>) -> ApiResult<Value> {
    let mut out = serde_json::Map::new();
    for mut o in observed
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
    {
        let name = o["capability"].as_str().unwrap_or_default().to_string();
        let tested_at = o["tested_at"]
            .as_str()
            .and_then(|t| {
                OffsetDateTime::parse(t, &time::format_description::well_known::Rfc3339).ok()
            })
            .ok_or_else(ApiError::internal)?;
        o["tested_at"] = json!(ts(tested_at.to_offset(time::UtcOffset::UTC)));
        if let Some(fields) = o.as_object_mut() {
            fields.remove("capability");
        }
        out.insert(name, o);
    }
    Ok(Value::Object(out))
}

fn deployment_json(r: &PgRow) -> ApiResult<Value> {
    let overrides: Capabilities = serde_json::from_value(r.try_get("capability_overrides")?)
        .map_err(|_| ApiError::internal())?;
    let family: String = r.try_get("family")?;
    let server_default = r
        .try_get::<Option<i64>, _>("default_context_window")?
        .and_then(|n| u32::try_from(n).ok());
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "provider_id": r.try_get::<String, _>("provider_id")?,
        "name": r.try_get::<String, _>("name")?,
        "upstream_model": r.try_get::<String, _>("upstream_model")?,
        "capabilities": overrides.effective(&family, server_default),
        "capability_overrides": overrides,
        "observed_capabilities": observed_json(r.try_get("observed")?)?,
        "remote_execution": r.try_get::<bool, _>("remote_execution")?,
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
    let rows = sqlx::query(concat!(
        "SELECT *, ",
        provider_of_row!(),
        " FROM deployments WHERE organization_id = $1 AND provider_id = $2
               AND ($3::text IS NULL OR id > $3) ORDER BY id LIMIT $4"
    ))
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
        let row = sqlx::query(concat!(
            "INSERT INTO deployments (id, organization_id, provider_id, name, upstream_model, capability_overrides, enabled,
                remote_execution)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *, ",
            provider_of_row!()
        ))
        .bind(&id)
        .bind(&org_id)
        .bind(&provider_id)
        .bind(input.name.trim())
        .bind(input.upstream_model.trim())
        .bind(json!(input.capabilities))
        .bind(input.enabled)
        .bind(input.remote_execution)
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
        concat!(
            "SELECT *, ",
            provider_of_row!(),
            " FROM deployments WHERE id = $1 AND organization_id = $2 AND provider_id = $3 FOR UPDATE"
        )
    } else {
        concat!(
            "SELECT *, ",
            provider_of_row!(),
            " FROM deployments WHERE id = $1 AND organization_id = $2 AND provider_id = $3"
        )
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
        "remote_execution": current["remote_execution"],
        "enabled": current["enabled"],
    });
    merge_patch(&mut target, &patch);
    let input: DeploymentInput = parse_body(target)?;
    input.validate()?;
    let updated = sqlx::query(concat!(
        "UPDATE deployments SET name = $2, upstream_model = $3, capability_overrides = $4, enabled = $5,
            remote_execution = $6, revision = revision + 1, updated_at = now() WHERE id = $1 RETURNING *, ",
        provider_of_row!()
    ))
    .bind(&deployment_id)
    .bind(input.name.trim())
    .bind(input.upstream_model.trim())
    .bind(json!(input.capabilities))
    .bind(input.enabled)
    .bind(input.remote_execution)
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

/// `ObservedCapabilitiesApply`.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ApplyInput {
    #[serde(default)]
    capabilities: Option<Vec<lgw_capability_tests::ProbeName>>,
}

/// `POST .../deployments/{id}/observed-capabilities/apply`: the observed outcomes become
/// values set by the administrator, `passed` true and `failed` false. Only outcomes that
/// are `passed` or `failed` and not stale apply. A normal write of the deployment.
pub async fn apply_observed(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, provider_id, deployment_id)): Path<(String, String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: ApplyInput = if body.iter().all(u8::is_ascii_whitespace) {
        ApplyInput::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| ApiError::validation("", e.to_string()))?
    };
    if let Some(list) = &input.capabilities {
        if list.is_empty() || list.len() > 5 {
            return Err(ApiError::validation(
                "/capabilities",
                "from 1 to 5 capabilities",
            ));
        }
        for (i, c) in list.iter().enumerate() {
            if list[..i].contains(c) {
                return Err(ApiError::validation(
                    &format!("/capabilities/{i}"),
                    "repeated capability",
                ));
            }
        }
    }
    let mut tx = state.pool.begin().await?;
    let row = fetch_deployment(&mut tx, &org_id, &provider_id, &deployment_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let current = deployment_json(&row)?;
    let observed = current["observed_capabilities"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let applicable = |name: &str| {
        observed.get(name).and_then(|o| {
            let value = match o["outcome"].as_str() {
                Some("passed") => true,
                Some("failed") => false,
                _ => return None,
            };
            (o["stale"] != true).then_some(value)
        })
    };
    let chosen: Vec<(String, bool)> = match &input.capabilities {
        Some(list) => {
            let mut chosen = Vec::new();
            for (i, c) in list.iter().enumerate() {
                let Some(value) = applicable(c.as_str()) else {
                    return Err(ApiError::unprocessable(
                        "observed_capability_not_applicable",
                        "Only an observed outcome that is passed or failed, and not stale, applies.",
                    )
                    .field(format!("/capabilities/{i}"), "no applicable outcome"));
                };
                chosen.push((c.as_str().to_string(), value));
            }
            chosen
        }
        None => observed
            .keys()
            .filter_map(|name| applicable(name).map(|v| (name.clone(), v)))
            .collect(),
    };
    if chosen.is_empty() {
        return Err(ApiError::conflict(
            "nothing_to_apply",
            "The deployment has no observed outcome that is passed or failed and not stale.",
        ));
    }
    let mut overrides = current["capability_overrides"].clone();
    for (name, value) in &chosen {
        overrides[name] = json!(value);
    }
    let overrides: Capabilities =
        serde_json::from_value(overrides).map_err(|_| ApiError::internal())?;
    let updated = sqlx::query(concat!(
        "UPDATE deployments SET capability_overrides = $2, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *, ",
        provider_of_row!()
    ))
    .bind(&deployment_id)
    .bind(json!(overrides))
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("deployment.capabilities_applied", "deployment")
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of docs/spec/inference-api.md#valori-di-partenza-delle-capacità and
    /// [`family_defaults`] say the same thing.
    #[test]
    fn family_defaults_follow_the_specification() {
        let spec = include_str!("../../../../docs/spec/inference-api.md");
        let section = spec
            .split("### Valori di partenza delle capacità")
            .nth(1)
            .expect("section in the specification");
        let mut rows = section
            .lines()
            .skip_while(|l| !l.starts_with("| Capacità"))
            .take_while(|l| l.starts_with('|'));
        let header: Vec<&str> = rows.next().unwrap().split('|').map(str::trim).collect();
        let column = |name: &str| header.iter().position(|h| *h == name).unwrap();
        let families = [
            ("Anthropic", "anthropic"),
            ("OpenAI", "openai"),
            ("xAI", "xai"),
            ("Google", "google"),
            ("OpenAI-compatibile", "openai_compatible"),
            ("Ollama", "ollama"),
            ("vLLM", "vllm"),
            ("LM Studio", "lmstudio"),
        ];
        let mut checked = 0;
        for row in rows.skip(1) {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            // `tools`, `parallel_tool_calls` -> both fields; the note in brackets is dropped.
            let fields: Vec<&str> = cells[1]
                .split(',')
                .map(|f| f.split('(').next().unwrap().trim().trim_matches('`'))
                .collect();
            for (title, family) in families {
                let want = match cells[column(title)] {
                    "sì" => true,
                    "no" => false,
                    other => panic!("unexpected cell {other:?}"),
                };
                let got = serde_json::to_value(family_defaults(family)).unwrap();
                for f in &fields {
                    assert_eq!(got[f], json!(want), "{f} for {family}");
                    checked += 1;
                }
            }
        }
        // Every boolean capability of the contract, for every family.
        assert_eq!(checked, 13 * families.len());
    }

    #[test]
    fn overrides_win_over_family_defaults() {
        let overrides = Capabilities {
            tools: Some(false),
            context_window: Some(65_536),
            ..Default::default()
        };
        let openai = overrides.effective("openai", None);
        assert_eq!(openai.tools, Some(false));
        assert_eq!(openai.supports_n, Some(true));
        assert_eq!(openai.context_window, Some(65_536));
        let ollama = Capabilities::default().effective("ollama", None);
        assert_eq!(ollama.chat, Some(true));
        assert_eq!(ollama.tools, Some(false));
        assert_eq!(ollama.structured_output, Some(true));
    }

    #[test]
    fn streaming_tools_follow_tools_unless_set() {
        let effective =
            |caps: Capabilities, family: &str| caps.effective(family, None).streaming_tools;
        assert_eq!(effective(Capabilities::default(), "anthropic"), Some(true));
        assert_eq!(effective(Capabilities::default(), "ollama"), Some(false));
        let tools = Capabilities {
            tools: Some(true),
            ..Default::default()
        };
        assert_eq!(effective(tools.clone(), "ollama"), Some(true));
        let lost = Capabilities {
            streaming_tools: Some(false),
            ..tools
        };
        assert_eq!(effective(lost, "ollama"), Some(false));
    }

    #[test]
    fn the_server_default_fills_the_context_window_up_to_the_model_maximum() {
        let with = |own: Option<u32>, max: Option<u32>, server: Option<u32>| {
            let caps = Capabilities {
                context_window: own,
                max_context_window: max,
                ..Default::default()
            };
            caps.effective("ollama", server).context_window
        };
        // gemma4-coding:12b on Michele's PC: the default is all the model handles.
        assert_eq!(with(None, Some(262_144), Some(262_144)), Some(262_144));
        // qwen4:35b: the default is below the model maximum of 1M.
        assert_eq!(with(None, Some(1_048_576), Some(262_144)), Some(262_144));
        // nomic-embed-text: the model maximum caps the default.
        assert_eq!(with(None, Some(2_048), Some(262_144)), Some(2_048));
        // The deployment's own value (num_ctx of the model file) wins.
        assert_eq!(
            with(Some(65_536), Some(1_048_576), Some(262_144)),
            Some(65_536)
        );
        // Without a server default: unknown, the model maximum is not what is served.
        assert_eq!(with(None, Some(262_144), None), None);
        assert_eq!(with(None, None, Some(32_768)), Some(32_768));
    }

    #[test]
    fn the_server_default_belongs_to_self_hosted_families() {
        let input = |family: &str, n: u32| ProviderInput {
            name: "p".into(),
            family: family.into(),
            base_url: None,
            on_premises: None,
            credential: None,
            extra_headers: BTreeMap::new(),
            default_context_window: Some(n),
            timeouts: Timeouts::default(),
            enabled: true,
        };
        assert!(input("ollama", 262_144).validate("ollama").is_ok());
        assert!(input("anthropic", 200_000).validate("anthropic").is_err());
        assert!(input("ollama", 0).validate("ollama").is_err());
        let over = Capabilities {
            context_window: Some(4_096),
            max_context_window: Some(2_048),
            ..Default::default()
        };
        assert!(over.validate().is_err());
    }

    #[test]
    fn on_premises_follows_the_family() {
        let code = |family: &str, on_premises: Option<bool>| {
            let input = ProviderInput {
                name: "p".into(),
                family: family.into(),
                base_url: None,
                on_premises,
                credential: None,
                extra_headers: BTreeMap::new(),
                default_context_window: None,
                timeouts: Timeouts::default(),
                enabled: true,
            };
            input.on_premises(family).map_err(|e| e.code.to_string())
        };
        for vendor in ["anthropic", "openai", "xai", "google"] {
            assert_eq!(code(vendor, None), Ok(false));
            assert_eq!(code(vendor, Some(false)), Ok(false));
            assert_eq!(
                code(vendor, Some(true)),
                Err("on_premises_not_allowed".into())
            );
        }
        for in_house in ["ollama", "vllm", "lmstudio"] {
            assert_eq!(code(in_house, None), Ok(true));
            assert_eq!(code(in_house, Some(false)), Ok(false));
        }
        assert_eq!(
            code("openai_compatible", None),
            Err("on_premises_required".into())
        );
        assert_eq!(code("openai_compatible", Some(false)), Ok(false));
        assert_eq!(code("openai_compatible", Some(true)), Ok(true));
    }

    #[test]
    fn traffic_says_where_requests_go() {
        assert_eq!(
            traffic(
                "anthropic",
                "https://api.anthropic.com",
                "http://127.0.0.1:9090"
            ),
            json!({"via": "bifrost", "address": "http://127.0.0.1:9090"})
        );
        assert_eq!(
            traffic("ollama", "http://127.0.0.1:11434", "http://127.0.0.1:9090"),
            json!({"via": "direct", "address": "http://127.0.0.1:11434"})
        );
    }
}
