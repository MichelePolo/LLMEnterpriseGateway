//! Access policies in Cedar (ADR-0015, ADR-0026): only `forbid` rules, validated against
//! the gateway schema before every write, plus a validation and a test endpoint for the
//! console editor.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lgw_config::ProviderFamily;
use lgw_policy::{Diagnostic, Engine, Principal as Who, RequestContext, Target};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, check_if_match, merge_patch, no_content, page, parse_body,
    plain_name, resource, ts,
};
use crate::idempotency;
use crate::state::AppState;

/// Most policies an organization may keep.
const MAX_POLICIES: i64 = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PolicyInput {
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) description: Option<String>,
    pub(super) language: String,
    pub(super) source: String,
    #[serde(default = "yes")]
    pub(super) enabled: bool,
}

fn yes() -> bool {
    true
}

fn invalid(diagnostics: Vec<Diagnostic>) -> ApiError {
    let first = diagnostics
        .first()
        .map(|d| d.message.clone())
        .unwrap_or_default();
    ApiError::unprocessable(
        "policy_invalid",
        format!("The policy does not compile against the gateway Cedar schema: {first}"),
    )
    .field("/source", first)
    .extension("diagnostics", json!(diagnostics))
}

impl PolicyInput {
    pub(super) fn validate(&self) -> ApiResult<()> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > 128 {
            return Err(ApiError::validation("/name", "1 to 128 characters"));
        }
        plain_name("/name", &self.name)?;
        if self
            .description
            .as_ref()
            .is_some_and(|d| d.chars().count() > 1000)
        {
            return Err(ApiError::validation(
                "/description",
                "at most 1000 characters",
            ));
        }
        if self.language != "cedar" {
            return Err(ApiError::validation("/language", "only cedar"));
        }
        lgw_policy::validate(&self.source).map_err(invalid)?;
        Ok(())
    }
}

fn input_of(r: &PgRow) -> ApiResult<PolicyInput> {
    Ok(PolicyInput {
        name: r.try_get("name")?,
        description: r.try_get("description")?,
        language: r.try_get("language")?,
        source: r.try_get("source")?,
        enabled: r.try_get("enabled")?,
    })
}

fn policy_json(r: &PgRow) -> ApiResult<Value> {
    let input = input_of(r)?;
    let rules = lgw_policy::validate(&input.source).ok().map(|r| r.len());
    let mut v = serde_json::to_value(&input).map_err(|_| ApiError::internal())?;
    let o = v.as_object_mut().expect("object");
    o.insert("id".into(), json!(r.try_get::<String, _>("id")?));
    o.insert(
        "organization_id".into(),
        json!(r.try_get::<String, _>("organization_id")?),
    );
    o.insert("created_at".into(), json!(ts(r.try_get("created_at")?)));
    o.insert("updated_at".into(), json!(ts(r.try_get("updated_at")?)));
    // A policy saved under an older schema may no longer compile: the snapshot leaves it
    // out, the console shows it.
    o.insert("rules".into(), json!(rules));
    o.insert("valid".into(), json!(rules.is_some()));
    Ok(v)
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
        "SELECT * FROM access_policies WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2) ORDER BY id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let items = rows
        .iter()
        .map(policy_json)
        .collect::<ApiResult<Vec<_>>>()?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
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
    let fingerprint = format!("POST /organizations/{org_id}/policies {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: PolicyInput = parse_body(body)?;
        input.validate()?;
        let mut tx = state.pool.begin().await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM access_policies WHERE organization_id = $1")
                .bind(&org_id)
                .fetch_one(&mut *tx)
                .await?;
        if count >= MAX_POLICIES {
            return Err(ApiError::unprocessable(
                "too_many_policies",
                format!("An organization keeps at most {MAX_POLICIES} access policies."),
            ));
        }
        let id = new_id("pol");
        let row = sqlx::query(
            "INSERT INTO access_policies (id, organization_id, name, description, language, source, enabled)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (organization_id, name) DO NOTHING RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(input.name.trim())
        .bind(&input.description)
        .bind(&input.language)
        .bind(&input.source)
        .bind(input.enabled)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ApiError::conflict(
                "policy_name_taken",
                "This organization already has a policy with this name.",
            )
        })?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("access_policy.created", "access_policy")
                .resource(&id)
                .org(&org_id),
        )
        .await?;
        let body = policy_json(&row)?;
        tx.commit().await?;
        state.config_changed();
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!("/admin/v1/organizations/{org_id}/policies/{id}")),
            body,
        ))
    })
    .await
}

async fn fetch(conn: &mut PgConnection, org_id: &str, id: &str, lock: bool) -> ApiResult<PgRow> {
    let sql = if lock {
        "SELECT * FROM access_policies WHERE id = $1 AND organization_id = $2 FOR UPDATE"
    } else {
        "SELECT * FROM access_policies WHERE id = $1 AND organization_id = $2"
    };
    sqlx::query(sql)
        .bind(id)
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, policy_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut conn = state.pool.acquire().await?;
    let row = fetch(&mut conn, &org_id, &policy_id, false).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        policy_json(&row)?,
    ))
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, policy_id)): Path<(String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if patch.get("language").is_some() {
        return Err(ApiError::validation("/language", "cannot change"));
    }
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &policy_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let mut target = serde_json::to_value(input_of(&row)?).map_err(|_| ApiError::internal())?;
    merge_patch(&mut target, &patch);
    let input: PolicyInput = parse_body(target)?;
    input.validate()?;
    let updated = sqlx::query(
        "UPDATE access_policies SET name = $2, description = $3, source = $4, enabled = $5,
             revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&policy_id)
    .bind(input.name.trim())
    .bind(&input.description)
    .bind(&input.source)
    .bind(input.enabled)
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("access_policy.updated", "access_policy")
            .resource(&policy_id)
            .org(&org_id),
    )
    .await?;
    let body = policy_json(&updated)?;
    tx.commit().await?;
    state.config_changed();
    Ok(resource(
        StatusCode::OK,
        updated.try_get("revision")?,
        Some(v),
        None,
        body,
    ))
}

pub async fn delete(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, policy_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &policy_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    sqlx::query("DELETE FROM access_policies WHERE id = $1")
        .bind(&policy_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("access_policy.deleted", "access_policy")
            .resource(&policy_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidateInput {
    source: String,
}

/// `POST /organizations/{org}/policies/validate`: diagnostics of a draft, never an error
/// for an invalid source (the editor calls it while the user types).
pub async fn validate(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: ValidateInput = parse_body(body)?;
    Ok(Json(match lgw_policy::validate(&input.source) {
        Ok(rules) => json!({
            "valid": true,
            "rules": rules.len(),
            "diagnostics": [],
            "applies_to": rules.applies_to(),
        }),
        Err(d) => json!({"valid": false, "rules": 0, "diagnostics": d, "applies_to": []}),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    /// The saved policy the draft replaces; absent for a new one.
    #[serde(default)]
    policy_id: Option<String>,
    source: String,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluateInput {
    api_key_id: String,
    model: String,
    #[serde(default = "chat_completions")]
    dialect: String,
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    tools: bool,
    #[serde(default)]
    images: bool,
    #[serde(default)]
    max_output_tokens: Option<u32>,
    /// The forwarded fields of the simulated request (ADR-0058).
    #[serde(default)]
    extra_fields: Vec<String>,
    /// Time of the simulated request; now when absent.
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    draft: Option<Draft>,
}

fn chat_completions() -> String {
    "chat_completions".into()
}

/// `POST /organizations/{org}/policies/evaluate`: what the saved policies (and an optional
/// draft in place of one of them) decide for a request, target by target. It reads the
/// configuration in the database, which the nodes get with the next snapshot.
pub async fn evaluate(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: EvaluateInput = parse_body(body)?;
    if !matches!(
        input.dialect.as_str(),
        "chat_completions" | "messages" | "responses" | "embeddings"
    ) {
        return Err(ApiError::validation(
            "/dialect",
            "chat_completions, messages, responses or embeddings",
        ));
    }
    let mut extra_fields = input.extra_fields.clone();
    if extra_fields
        .iter()
        .any(|f| !lgw_dialect_chat::forwarded::is_listed(f))
    {
        return Err(ApiError::validation(
            "/extra_fields",
            "forwarded fields of Chat Completions: logprobs, top_logprobs",
        ));
    }
    if !extra_fields.is_empty() && input.dialect != "chat_completions" {
        return Err(ApiError::validation(
            "/extra_fields",
            "forwarded fields exist only on chat_completions",
        ));
    }
    extra_fields.sort();
    extra_fields.dedup();
    let at = match &input.at {
        Some(s) => OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
            .map_err(|_| ApiError::validation("/at", "RFC 3339 timestamp"))?,
        None => OffsetDateTime::now_utc(),
    };
    let mut conn = state.pool.acquire().await?;
    let project_id: String = sqlx::query_scalar(
        "SELECT project_id FROM api_keys WHERE id = $1 AND organization_id = $2",
    )
    .bind(&input.api_key_id)
    .bind(&org_id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| {
        ApiError::unprocessable("unknown_key", "The key is not in this organization.")
            .field("/api_key_id", "unknown key")
    })?;
    let route: Value = sqlx::query_scalar(
        "SELECT body->'route' FROM logical_models WHERE organization_id = $1 AND name = $2",
    )
    .bind(&org_id)
    .bind(&input.model)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| {
        ApiError::unprocessable("unknown_model", "The model is not in this organization.")
            .field("/model", "unknown model")
    })?;

    let saved = sqlx::query(
        "SELECT id, source FROM access_policies WHERE organization_id = $1 AND enabled ORDER BY id",
    )
    .bind(&org_id)
    .fetch_all(&mut *conn)
    .await?;
    let policies: Vec<lgw_config::Policy> = saved
        .iter()
        .map(|r| lgw_config::Policy {
            id: r.get("id"),
            organization_id: org_id.clone(),
            name: None,
            source: r.get("source"),
        })
        // A saved policy that no longer compiles is not in the snapshot either.
        .filter(|p| lgw_policy::compile(&p.id, &p.source).is_ok())
        .collect();
    let mut engine = Engine::build(&policies).map_err(|_| ApiError::internal())?;
    if let Some(d) = &input.draft {
        let id = d.policy_id.clone().unwrap_or_else(|| "draft".into());
        engine = if d.enabled {
            engine
                .with_draft(&org_id, &id, &d.source)
                .map_err(invalid)?
        } else {
            engine.without(&org_id, &id)
        };
    }

    let ctx = RequestContext {
        dialect: input.dialect.clone(),
        stream: input.stream,
        tools: input.tools,
        images: input.images,
        max_output_tokens: input.max_output_tokens,
        extra_fields,
        ..Default::default()
    }
    .at_unix(at.unix_timestamp());
    let principal = Who {
        organization_id: &org_id,
        project_id: &project_id,
        api_key_id: &input.api_key_id,
    };
    let mut targets = Vec::new();
    let mut denied_by = Vec::new();
    let mut allowed_any = false;
    for t in route["targets"].as_array().into_iter().flatten() {
        let Some(dep_id) = t["deployment_id"].as_str() else {
            continue;
        };
        let Some(r) = sqlx::query(
            "SELECT d.upstream_model, d.remote_execution, p.family, p.on_premises
             FROM deployments d JOIN providers p ON p.id = d.provider_id
             WHERE d.id = $1 AND d.organization_id = $2",
        )
        .bind(dep_id)
        .bind(&org_id)
        .fetch_optional(&mut *conn)
        .await?
        else {
            continue;
        };
        let family: String = r.try_get("family")?;
        let Ok(family) = serde_json::from_value::<ProviderFamily>(json!(family)) else {
            continue;
        };
        let upstream: String = r.try_get("upstream_model")?;
        // The same rule as the node (ADR-0039, `lgw_config::is_local`).
        let local =
            r.try_get::<bool, _>("on_premises")? && !r.try_get::<bool, _>("remote_execution")?;
        let v = engine.check(
            principal,
            Target {
                deployment_id: dep_id,
                model: &input.model,
                family,
                upstream_model: &upstream,
                local,
            },
            &ctx,
        );
        allowed_any |= v.allowed;
        denied_by.extend(v.policy_ids.iter().cloned());
        targets.push(json!({
            "deployment_id": dep_id,
            "provider": family.as_str(),
            "local": local,
            "upstream_model": upstream,
            "allowed": v.allowed,
            "policy_ids": v.policy_ids,
            "errors": v.errors,
        }));
    }
    denied_by.sort();
    denied_by.dedup();
    Ok(Json(json!({
        "decision": if allowed_any { "allow" } else { "deny" },
        "policy_ids": if allowed_any { Vec::new() } else { denied_by },
        "context": {
            "dialect": ctx.dialect,
            "stream": ctx.stream,
            "tools": ctx.tools,
            "images": ctx.images,
            "hour": ctx.hour,
            "weekday": ctx.weekday,
            "max_output_tokens": ctx.max_output_tokens,
            "extra_fields": ctx.extra_fields,
        },
        "targets": targets,
    })))
}
