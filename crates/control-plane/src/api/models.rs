//! Logical models and their routes.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::api::providers::Capabilities;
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

/// Strategies the data plane implements today (crates/gateway/src/runtime.rs).
const STRATEGIES: [&str; 1] = ["priority"];
const FALLBACK_ON: [&str; 5] = [
    "connect_error",
    "timeout",
    "rate_limited",
    "overloaded",
    "server_error",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub deployment_id: String,
    #[serde(default)]
    pub priority: u32,
    #[serde(default = "one")]
    pub weight: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub strategy: String,
    pub targets: Vec<Target>,
    #[serde(default = "all_failures")]
    pub fallback_on: Vec<String>,
    #[serde(default = "three")]
    pub max_attempts: u32,
}

/// The stored body of a logical model: `LogicalModelInput` without the name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelInput {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub route: Route,
    #[serde(default)]
    pub allow_multiple_choices: bool,
    #[serde(default = "four")]
    pub max_n: u32,
    #[serde(default = "translate")]
    pub freeform_fallback: String,
    #[serde(default)]
    pub project_ids: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn one() -> u32 {
    1
}
fn three() -> u32 {
    3
}
fn four() -> u32 {
    4
}
fn yes() -> bool {
    true
}
fn translate() -> String {
    "translate".into()
}
fn all_failures() -> Vec<String> {
    FALLBACK_ON.iter().map(|s| (*s).to_string()).collect()
}

fn valid_name(n: &str) -> bool {
    let mut c = n.chars();
    n.len() <= 128
        && c.next().is_some_and(|f| f.is_ascii_alphanumeric())
        && c.all(|ch| ch.is_ascii_alphanumeric() || "._:/-".contains(ch))
}

/// Refuses `project_ids` with a project that is not of the organization.
pub(crate) async fn known_projects(
    conn: &mut PgConnection,
    org_id: &str,
    project_ids: &[String],
) -> ApiResult<()> {
    for (i, p) in project_ids.iter().enumerate() {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND organization_id = $2)",
        )
        .bind(p)
        .bind(org_id)
        .fetch_one(&mut *conn)
        .await?;
        if !ok {
            return Err(ApiError::unprocessable(
                "unknown_project",
                format!("{p} is not a project of this organization"),
            )
            .field(format!("/project_ids/{i}"), "unknown project"));
        }
    }
    Ok(())
}

impl ModelInput {
    /// Checks the input against the organization's deployments and projects.
    pub(super) async fn validate(&self, conn: &mut PgConnection, org_id: &str) -> ApiResult<()> {
        if !valid_name(&self.name) {
            return Err(ApiError::validation(
                "/name",
                "letters, digits and ._:/- up to 128, starting with a letter or digit",
            ));
        }
        if let Some(display_name) = &self.display_name {
            plain_name("/display_name", display_name)?;
        }
        if !STRATEGIES.contains(&self.route.strategy.as_str()) {
            return Err(ApiError::unprocessable(
                "unknown_strategy",
                format!("Supported strategies: {}", STRATEGIES.join(", ")),
            )
            .field("/route/strategy", "unknown strategy"));
        }
        if self.route.targets.is_empty() {
            return Err(ApiError::validation(
                "/route/targets",
                "at least one target",
            ));
        }
        if self.route.max_attempts == 0 {
            return Err(ApiError::validation("/route/max_attempts", "at least 1"));
        }
        let mut seen = HashSet::new();
        for (i, f) in self.route.fallback_on.iter().enumerate() {
            if !FALLBACK_ON.contains(&f.as_str()) || !seen.insert(f) {
                return Err(ApiError::validation(
                    &format!("/route/fallback_on/{i}"),
                    "unknown or repeated failure",
                ));
            }
        }
        if !(2..=128).contains(&self.max_n) {
            return Err(ApiError::validation("/max_n", "between 2 and 128"));
        }
        if !matches!(self.freeform_fallback.as_str(), "translate" | "reject") {
            return Err(ApiError::validation(
                "/freeform_fallback",
                "translate or reject",
            ));
        }
        let mut seen = HashSet::new();
        for (i, t) in self.route.targets.iter().enumerate() {
            let ok: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM deployments WHERE id = $1 AND organization_id = $2)",
            )
            .bind(&t.deployment_id)
            .bind(org_id)
            .fetch_one(&mut *conn)
            .await?;
            if !ok || !seen.insert(&t.deployment_id) {
                return Err(ApiError::unprocessable(
                    "unknown_deployment",
                    format!(
                        "{} is not a deployment of this organization, or is repeated",
                        t.deployment_id
                    ),
                )
                .field(
                    format!("/route/targets/{i}/deployment_id"),
                    "unknown or repeated deployment",
                ));
            }
        }
        known_projects(&mut *conn, org_id, &self.project_ids).await
    }

    pub(super) fn body(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("serializable");
        v.as_object_mut().expect("object").remove("name");
        v
    }
}

/// Configuration warnings shown with the model (not errors: the model still saves).
/// Capabilities are the effective ones (family defaults merged with overrides).
async fn warnings(conn: &mut PgConnection, m: &ModelInput) -> ApiResult<Vec<String>> {
    let mut out = Vec::new();
    let mut any_n = false;
    // Usable embedding targets and their upstream model, as the snapshot will have them.
    let mut embedding: Vec<(&Target, String)> = Vec::new();
    for t in &m.route.targets {
        let row = sqlx::query(
            "SELECT d.enabled AND p.enabled AS usable, d.capability_overrides, p.family, d.upstream_model
             FROM deployments d JOIN providers p ON p.id = d.provider_id WHERE d.id = $1",
        )
        .bind(&t.deployment_id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(r) = row else {
            out.push(format!("target {} no longer exists", t.deployment_id));
            continue;
        };
        let usable: bool = r.try_get("usable")?;
        if !usable {
            out.push(format!("target {} is disabled", t.deployment_id));
        }
        let overrides: Capabilities = serde_json::from_value(r.try_get("capability_overrides")?)
            .map_err(|_| ApiError::internal())?;
        let caps = overrides.effective(&r.try_get::<String, _>("family")?, None);
        any_n |= caps.supports_n == Some(true);
        if usable && caps.embeddings == Some(true) {
            embedding.push((t, r.try_get("upstream_model")?));
        }
    }
    if m.allow_multiple_choices && !any_n {
        out.push("allow_multiple_choices is set but no target has supports_n".into());
    }
    if let Some(w) = mixed_embedding_models(embedding) {
        out.push(w);
    }
    Ok(out)
}

/// Rule 2 of the embeddings (docs/spec/canonical-model.md#embedding): the node serves them
/// only from the targets with the upstream model of the first one in route order (lowest
/// priority, then highest weight, then list order). The others never serve one.
fn mixed_embedding_models(mut embedding: Vec<(&Target, String)>) -> Option<String> {
    // A stable sort: equal keys keep the route order, as on the node.
    embedding.sort_by_key(|(t, _)| (t.priority, std::cmp::Reverse(t.weight)));
    let (_, reference) = embedding.first()?;
    let others: Vec<&str> = embedding
        .iter()
        .filter(|(_, model)| model != reference)
        .map(|(t, _)| t.deployment_id.as_str())
        .collect();
    (!others.is_empty()).then(|| {
        format!(
            "embeddings use only the targets with {reference}, the upstream model of the first embedding target: {} never serve embeddings",
            others.join(", ")
        )
    })
}

fn input_of(r: &PgRow) -> ApiResult<ModelInput> {
    let mut body: Value = r.try_get("body")?;
    body["name"] = Value::String(r.try_get("name")?);
    serde_json::from_value(body).map_err(|_| ApiError::internal())
}

async fn model_json(conn: &mut PgConnection, r: &PgRow) -> ApiResult<Value> {
    let input = input_of(r)?;
    let mut v = serde_json::to_value(&input).map_err(|_| ApiError::internal())?;
    let o = v.as_object_mut().expect("object");
    o.insert("id".into(), json!(r.try_get::<String, _>("id")?));
    o.insert("created_at".into(), json!(ts(r.try_get("created_at")?)));
    o.insert("updated_at".into(), json!(ts(r.try_get("updated_at")?)));
    o.insert(
        "organization_id".into(),
        json!(r.try_get::<String, _>("organization_id")?),
    );
    o.insert("warnings".into(), json!(warnings(conn, &input).await?));
    Ok(v)
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let limit = p.limit()?;
    let mut conn = state.pool.acquire().await?;
    let rows = sqlx::query(
        "SELECT * FROM logical_models WHERE organization_id = $1 AND ($2::text IS NULL OR id > $2) ORDER BY id LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&mut *conn)
    .await?;
    let mut items = Vec::new();
    for r in &rows {
        items.push(model_json(&mut conn, r).await?);
    }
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
    let fingerprint = format!("POST /organizations/{org_id}/models {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: ModelInput = parse_body(body)?;
        let mut tx = state.pool.begin().await?;
        input.validate(&mut tx, &org_id).await?;
        let id = new_id("mdl");
        let row = sqlx::query(
            "INSERT INTO logical_models (id, organization_id, name, body) VALUES ($1, $2, $3, $4)
             ON CONFLICT (organization_id, name) DO NOTHING RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(&input.name)
        .bind(input.body())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ApiError::conflict(
                "model_name_taken",
                "This organization already has a model with this name.",
            )
        })?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("model.created", "logical_model")
                .resource(&id)
                .org(&org_id),
        )
        .await?;
        let body = model_json(&mut tx, &row).await?;
        tx.commit().await?;
        state.config_changed();
        Ok(resource(
            StatusCode::CREATED,
            1,
            Some(v),
            Some(format!("/admin/v1/organizations/{org_id}/models/{id}")),
            body,
        ))
    })
    .await
}

async fn fetch(conn: &mut PgConnection, org_id: &str, id: &str, lock: bool) -> ApiResult<PgRow> {
    let sql = if lock {
        "SELECT * FROM logical_models WHERE id = $1 AND organization_id = $2 FOR UPDATE"
    } else {
        "SELECT * FROM logical_models WHERE id = $1 AND organization_id = $2"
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
    Path((org_id, model_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Reader).await?;
    let mut conn = state.pool.acquire().await?;
    let row = fetch(&mut conn, &org_id, &model_id, false).await?;
    let body = model_json(&mut conn, &row).await?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        body,
    ))
}

pub async fn patch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, model_id)): Path<(String, String)>,
    Json(patch): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &model_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    let mut target = serde_json::to_value(input_of(&row)?).map_err(|_| ApiError::internal())?;
    merge_patch(&mut target, &patch);
    let input: ModelInput = parse_body(target)?;
    input.validate(&mut tx, &org_id).await?;
    let updated = sqlx::query(
        "UPDATE logical_models SET name = $2, body = $3, revision = revision + 1, updated_at = now()
         WHERE id = $1 RETURNING *",
    )
    .bind(&model_id)
    .bind(&input.name)
    .bind(input.body())
    .fetch_one(&mut *tx)
    .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Updated,
        Event::new("model.updated", "logical_model")
            .resource(&model_id)
            .org(&org_id),
    )
    .await?;
    let body = model_json(&mut tx, &updated).await?;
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
    Path((org_id, model_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let mut tx = state.pool.begin().await?;
    let row = fetch(&mut tx, &org_id, &model_id, true).await?;
    check_if_match(&headers, row.try_get("revision")?)?;
    sqlx::query("DELETE FROM logical_models WHERE id = $1")
        .bind(&model_id)
        .execute(&mut *tx)
        .await?;
    let reason = change_reason(&headers);
    let v = audit::config_change(
        &mut tx,
        &who,
        reason.as_deref(),
        Change::Deleted,
        Event::new("model.deleted", "logical_model")
            .resource(&model_id)
            .org(&org_id),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    Ok(no_content(Some(v)))
}
