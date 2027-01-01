//! Rollback of the configuration (ADR-0066): what an earlier version says about the traffic
//! becomes a new version. It opens no access again: keys, members, identity providers and the
//! approvals of MCP servers stay as they are, and no credential goes to a destination it was
//! not written for.
//!
//! The plan (`dry_run`, the default) is the rollback itself, undone at the end of the
//! transaction: there is no second implementation that could say something else.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use lgw_config::LimitLevel;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;

use crate::audit::{self, Event};
use crate::auth::{OrgRole, Principal};
use crate::config_document::{self, FieldChange, ResourceChange, diff, name_of, section};
use crate::egress;
use crate::error::{ApiError, ApiResult};
use crate::http::{CONFIG_VERSION_HEADER, change_reason, check_if_match, parse_body};
use crate::state::AppState;

use super::access_policies::PolicyInput;
use super::installation::load_settings;
use super::limits::{self, LimitsInput, Scope};
use super::mcp_servers::{MAX_SERVERS, ServerInput};
use super::models::ModelInput;
use super::providers::{DeploymentInput, ProviderInput, destination};
use super::{guardrails, keys, logging};

/// Most changed keys a plan lists.
const MAX_KEYS: i64 = 100;

#[derive(Deserialize)]
pub struct RollbackQuery {
    dry_run: Option<bool>,
}

pub async fn rollback(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path((org_id, version)): Path<(String, i64)>,
    Query(q): Query<RollbackQuery>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let dry_run = q.dry_run.unwrap_or(true);
    let mut tx = state.pool.begin().await?;
    let current = lock(&mut tx, &org_id).await?;
    check_if_match(&headers, current)?;
    let target = config_document::load(&mut tx, &org_id, version).await?;
    let before = config_document::build(&mut tx, &org_id).await?;

    let mut run = Rollback {
        state: &state,
        org_id: &org_id,
        before: &before,
        target: &target,
        problems: Vec::new(),
        disabled: Vec::new(),
        detached: Vec::new(),
    };
    run.apply(&mut tx).await?;
    let Rollback {
        problems,
        disabled,
        detached,
        ..
    } = run;
    let after = config_document::build(&mut tx, &org_id).await?;

    let changed = diff(&before, &after);
    let summary: Vec<Value> = changed.iter().map(ResourceChange::summary).collect();
    let (protections, changes) = split_protections(changed);
    let (changed_keys, changed_keys_total) = changed_keys(&mut tx, &org_id, version).await?;
    let told = |list: &[ResourceChange]| -> Vec<Value> {
        list.iter().map(ResourceChange::to_json).collect()
    };
    let valid = problems.is_empty();
    let mut plan = json!({
        "dry_run": dry_run,
        "valid": valid,
        "from_version": version,
        "current_version": current,
        "new_version": null,
        "problems": problems,
        "changes": told(&changes),
        "protections": told(&protections),
        "disabled": disabled,
        "detached_credentials": detached,
        "unroutable_models": unroutable_models(&after),
        "not_restored": told(&diff(&after, &target)),
        "changed_keys": changed_keys,
        "changed_keys_total": changed_keys_total,
    });
    if dry_run {
        tx.rollback().await?;
        return Ok(Json(plan).into_response());
    }
    if !valid {
        return Err(ApiError::unprocessable(
            "rollback_refused",
            "Nothing changed: some resources of that version do not pass the checks of today.",
        )
        .extension("plan", plan));
    }
    if summary.is_empty() {
        return Err(ApiError::conflict(
            "nothing_to_roll_back",
            format!("The configuration is already as version {version} would leave it."),
        ));
    }
    let details = json!({
        "from_version": version,
        "resources": summary,
        "detached_credentials": plan["detached_credentials"],
    });
    let reason = change_reason(&headers);
    let new_version = audit::config_version(
        &mut tx,
        &who.actor(),
        Some(&who),
        reason.as_deref(),
        &details["resources"],
        Some(version),
        Event::new("config.rolled_back", "config_version")
            .resource(&version.to_string())
            .org(&org_id)
            .details(&details),
    )
    .await?;
    tx.commit().await?;
    state.config_changed();
    plan["new_version"] = json!(new_version);
    let mut res = (StatusCode::CREATED, Json(plan)).into_response();
    res.headers_mut()
        .insert(CONFIG_VERSION_HEADER, HeaderValue::from(new_version));
    Ok(res)
}

/// Holds everything a rollback may write and returns the current version. A normal write
/// holds its resource first and the organization last: the same order here, or two writes
/// could wait for each other.
async fn lock(conn: &mut PgConnection, org_id: &str) -> ApiResult<i64> {
    for sql in [
        "SELECT 1 FROM providers WHERE organization_id = $1 ORDER BY id FOR UPDATE",
        "SELECT 1 FROM deployments WHERE organization_id = $1 ORDER BY id FOR UPDATE",
        "SELECT 1 FROM logical_models WHERE organization_id = $1 ORDER BY id FOR UPDATE",
        "SELECT 1 FROM access_policies WHERE organization_id = $1 ORDER BY id FOR UPDATE",
        "SELECT 1 FROM mcp_servers WHERE organization_id = $1 ORDER BY id FOR UPDATE",
    ] {
        sqlx::query(sql).bind(org_id).execute(&mut *conn).await?;
    }
    sqlx::query_scalar("SELECT config_version FROM organizations WHERE id = $1 FOR UPDATE")
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(ApiError::not_found)
}

struct Rollback<'a> {
    state: &'a AppState,
    org_id: &'a str,
    before: &'a Value,
    target: &'a Value,
    problems: Vec<Value>,
    disabled: Vec<Value>,
    detached: Vec<Value>,
}

/// A resource of a document without the fields a rollback does not restore.
fn without(v: &Value, left_out: &[&str]) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.retain(|k, _| !left_out.contains(&k.as_str()));
    }
    v
}

fn on(v: &Value, field: &str) -> bool {
    v[field] == true
}

fn named(resource_type: &str, id: &str, v: &Value) -> Value {
    json!({"resource_type": resource_type, "resource_id": id, "name": v["name"]})
}

impl<'a> Rollback<'a> {
    /// Later models go first: they may hold the name of one that comes back, and nothing
    /// depends on them. Then what routes point to, then the routes.
    async fn apply(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        self.delete_later(conn, "models", "DELETE FROM logical_models WHERE id = $1")
            .await?;
        self.delete_later(
            conn,
            "policies",
            "DELETE FROM access_policies WHERE id = $1",
        )
        .await?;
        self.providers(conn).await?;
        self.deployments(conn).await?;
        self.models(conn).await?;
        self.policies(conn).await?;
        self.limits(conn).await?;
        self.logging(conn).await?;
        self.guardrails(conn).await?;
        self.mcp_servers(conn).await
    }

    /// The value, or `None` and a problem of the plan when a check refuses the resource. Any
    /// other error ends the rollback.
    fn checked<T>(
        &mut self,
        resource_type: &str,
        id: &str,
        name: Option<&str>,
        result: ApiResult<T>,
    ) -> ApiResult<Option<T>> {
        match result {
            Ok(v) => Ok(Some(v)),
            Err(e)
                if matches!(
                    e.status,
                    StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
                ) =>
            {
                self.problems.push(json!({
                    "resource_type": resource_type,
                    "resource_id": id,
                    "name": name,
                    "code": e.code,
                    "detail": e.detail,
                }));
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn turned_off(&mut self, resource_type: &str, id: &str, v: &Value, reason: &str) {
        let mut entry = named(resource_type, id, v);
        entry["reason"] = json!(reason);
        self.disabled.push(entry);
    }

    /// The resources of a section that the version has and that are not like that now, each
    /// with what it is now.
    fn differing(
        &self,
        name: &str,
        left_out: &[&str],
    ) -> Vec<(String, &'a Value, Option<&'a Value>)> {
        let (before, target) = (self.before, self.target);
        let now = &before["resources"][name];
        section(target, name)
            .filter_map(|(id, want)| {
                let have = now.get(id);
                let same = have.is_some_and(|h| without(h, left_out) == without(want, left_out));
                (!same).then(|| (id.clone(), want, have))
            })
            .collect()
    }

    /// The resources of a section created after the version.
    fn later(&self, name: &str) -> Vec<(String, &'a Value)> {
        let (before, target) = (self.before, self.target);
        let then = &target["resources"][name];
        section(before, name)
            .filter(|(id, _)| then.get(id.as_str()).is_none())
            .map(|(id, v)| (id.clone(), v))
            .collect()
    }

    async fn delete_later(
        &self,
        conn: &mut PgConnection,
        name: &str,
        sql: &'static str,
    ) -> ApiResult<()> {
        for (id, _) in self.later(name) {
            sqlx::query(sql).bind(id).execute(&mut *conn).await?;
        }
        Ok(())
    }

    async fn turn_off_later(
        &mut self,
        conn: &mut PgConnection,
        name: &str,
        resource_type: &str,
        sql: &'static str,
    ) -> ApiResult<()> {
        for (id, v) in self.later(name) {
            if on(v, "enabled") {
                sqlx::query(sql).bind(&id).execute(&mut *conn).await?;
                self.turned_off(resource_type, &id, v, "created_later");
            }
        }
        Ok(())
    }

    /// Whether a resource with a credential loses it, and so comes back turned off: one that
    /// was deleted, or one whose destination changes (`moved`) with a credential now or then.
    fn without_credential(
        &mut self,
        resource_type: &str,
        id: &str,
        want: &Value,
        have: Option<&Value>,
        moved: bool,
    ) -> bool {
        let has = have.is_some_and(|h| on(h, "has_credential"));
        if moved && has {
            self.detached.push(named(resource_type, id, want));
        }
        moved && (has || on(want, "has_credential"))
    }

    async fn providers(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "provider";
        for (id, want, have) in self.differing("providers", &["has_credential"]) {
            let moved = have
                .as_ref()
                .is_none_or(|h| h["family"] != want["family"] || h["base_url"] != want["base_url"]);
            let result = self.provider_input(want, moved).await;
            let Some((input, on_premises)) =
                self.checked(KIND, &id, want["name"].as_str(), result)?
            else {
                continue;
            };
            let lost = self.without_credential(KIND, &id, want, have, moved);
            if lost && input.enabled {
                let reason = if have.is_some() {
                    "destination_changed"
                } else {
                    "recreated"
                };
                self.turned_off(KIND, &id, want, reason);
            }
            sqlx::query(
                "INSERT INTO providers (id, organization_id, name, family, base_url, extra_headers,
                    timeouts, enabled, default_context_window, on_premises)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, family = EXCLUDED.family,
                    base_url = EXCLUDED.base_url, extra_headers = EXCLUDED.extra_headers,
                    timeouts = EXCLUDED.timeouts, enabled = EXCLUDED.enabled,
                    default_context_window = EXCLUDED.default_context_window,
                    on_premises = EXCLUDED.on_premises,
                    credential_enc = CASE WHEN $11 THEN NULL ELSE providers.credential_enc END,
                    credential_last_four =
                        CASE WHEN $11 THEN NULL ELSE providers.credential_last_four END,
                    credential_updated_at =
                        CASE WHEN $11 THEN NULL ELSE providers.credential_updated_at END,
                    revision = providers.revision + 1, updated_at = now()",
            )
            .bind(&id)
            .bind(self.org_id)
            .bind(input.name.trim())
            .bind(&input.family)
            .bind(&input.base_url)
            .bind(json!(input.extra_headers))
            .bind(json!(input.timeouts))
            .bind(input.enabled && !lost)
            .bind(input.default_context_window.map(i64::from))
            .bind(on_premises)
            .bind(moved)
            .execute(&mut *conn)
            .await?;
        }
        self.turn_off_later(
            conn,
            "providers",
            KIND,
            "UPDATE providers SET enabled = false, revision = revision + 1, updated_at = now()
             WHERE id = $1",
        )
        .await
    }

    /// A provider of the version with the checks of a save; the address only when it changes,
    /// as a save does.
    async fn provider_input(&self, want: &Value, moved: bool) -> ApiResult<(ProviderInput, bool)> {
        let mut input: ProviderInput = parse_body(without(want, &["has_credential"]))?;
        input.validate(&input.family)?;
        let on_premises = input.on_premises(&input.family)?;
        if moved {
            input.base_url = destination(
                self.state,
                self.org_id,
                &input.family,
                input.base_url.as_deref(),
            )
            .await?;
        }
        Ok((input, on_premises))
    }

    async fn deployments(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "deployment";
        for (id, want, _) in self.differing("deployments", &[]) {
            let provider_id = want["provider_id"].as_str().unwrap_or_default();
            let result = deployment_input(&mut *conn, self.org_id, provider_id, want).await;
            let Some(input) = self.checked(KIND, &id, want["name"].as_str(), result)? else {
                continue;
            };
            sqlx::query(
                "INSERT INTO deployments (id, organization_id, provider_id, name, upstream_model,
                    capability_overrides, enabled, remote_execution)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name,
                    upstream_model = EXCLUDED.upstream_model,
                    capability_overrides = EXCLUDED.capability_overrides,
                    enabled = EXCLUDED.enabled, remote_execution = EXCLUDED.remote_execution,
                    revision = deployments.revision + 1, updated_at = now()",
            )
            .bind(&id)
            .bind(self.org_id)
            .bind(provider_id)
            .bind(input.name.trim())
            .bind(input.upstream_model.trim())
            .bind(json!(input.capabilities))
            .bind(input.enabled)
            .bind(input.remote_execution)
            .execute(&mut *conn)
            .await?;
        }
        self.turn_off_later(
            conn,
            "deployments",
            KIND,
            "UPDATE deployments SET enabled = false, revision = revision + 1, updated_at = now()
             WHERE id = $1",
        )
        .await
    }

    async fn models(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "logical_model";
        let mut accepted = Vec::new();
        for (id, want, _) in self.differing("models", &[]) {
            let result = async {
                let input: ModelInput = parse_body(want.clone())?;
                input.validate(&mut *conn, self.org_id).await?;
                Ok(input)
            }
            .await;
            if let Some(input) = self.checked(KIND, &id, want["name"].as_str(), result)? {
                accepted.push((id, input));
            }
        }
        // Two models may have exchanged their names: each leaves its own before any takes the
        // one it had. `~` is in no model name.
        for (id, _) in &accepted {
            sqlx::query("UPDATE logical_models SET name = '~' || id WHERE id = $1")
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
        for (id, input) in accepted {
            let taken = self.taken(
                &mut *conn,
                "SELECT EXISTS (SELECT 1 FROM logical_models WHERE organization_id = $1 AND name = $2)",
                "model_name_taken",
                &input.name,
            );
            let result = taken.await;
            if self
                .checked(KIND, &id, Some(&input.name), result)?
                .is_none()
            {
                continue;
            }
            sqlx::query(
                "INSERT INTO logical_models (id, organization_id, name, body) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, body = EXCLUDED.body,
                    revision = logical_models.revision + 1, updated_at = now()",
            )
            .bind(&id)
            .bind(self.org_id)
            .bind(&input.name)
            .bind(input.body())
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }

    /// Refuses a name that another resource of the organization has.
    async fn taken(
        &self,
        conn: &mut PgConnection,
        sql: &'static str,
        code: &'static str,
        name: &str,
    ) -> ApiResult<()> {
        let taken: bool = sqlx::query_scalar(sql)
            .bind(self.org_id)
            .bind(name)
            .fetch_one(conn)
            .await?;
        if taken {
            return Err(ApiError::unprocessable(
                code,
                format!("Another resource of this organization is now named {name}."),
            ));
        }
        Ok(())
    }

    async fn policies(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "access_policy";
        let mut accepted = Vec::new();
        for (id, want, _) in self.differing("policies", &[]) {
            let result = parse_body(want.clone())
                .and_then(|input: PolicyInput| input.validate().map(|()| input));
            if let Some(input) = self.checked(KIND, &id, want["name"].as_str(), result)? {
                accepted.push((id, input));
            }
        }
        for (id, _) in &accepted {
            sqlx::query("UPDATE access_policies SET name = '~' || id WHERE id = $1")
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
        for (id, input) in accepted {
            let result = self
                .taken(
                    &mut *conn,
                    "SELECT EXISTS (SELECT 1 FROM access_policies WHERE organization_id = $1 AND name = $2)",
                    "policy_name_taken",
                    input.name.trim(),
                )
                .await;
            if self
                .checked(KIND, &id, Some(&input.name), result)?
                .is_none()
            {
                continue;
            }
            sqlx::query(
                "INSERT INTO access_policies (id, organization_id, name, description, language, source,
                    enabled)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name,
                    description = EXCLUDED.description, source = EXCLUDED.source,
                    enabled = EXCLUDED.enabled, revision = access_policies.revision + 1,
                    updated_at = now()",
            )
            .bind(&id)
            .bind(self.org_id)
            .bind(input.name.trim())
            .bind(&input.description)
            .bind(&input.language)
            .bind(&input.source)
            .bind(input.enabled)
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }

    /// The levels (organization, then projects) whose setting differs, with the setting of the
    /// version as a request writes it: `{}` where there was none.
    fn levels(&self, name: &str) -> Vec<(Scope, Value)> {
        let now = &self.before["resources"][name];
        let then = &self.target["resources"][name];
        let projects = section(self.before, "projects").map(|(id, _)| id.as_str());
        std::iter::once(self.org_id)
            .chain(projects)
            .filter(|id| now.get(id) != then.get(id))
            .map(|id| {
                let organization = id == self.org_id;
                let scope = Scope {
                    level: if organization {
                        LimitLevel::Organization
                    } else {
                        LimitLevel::Project
                    },
                    id: id.into(),
                    org: self.org_id.into(),
                    project: (!organization).then(|| id.into()),
                };
                let body = then
                    .get(id)
                    .map_or_else(|| json!({}), |v| without(v, &["level"]));
                (scope, body)
            })
            .collect()
    }

    /// The values of a level are checked on their own, not against the level above: a level
    /// above may be tightened under its children, so a state that existed may not pass the
    /// check that a single save does. Every level counts anyway (ADR-0024).
    async fn limits(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "limits";
        let currency = self.before["organization"]["settings"]["currency"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let then = &self.target["organization"]["settings"]["currency"];
        let same_currency = *then == currency;
        for (scope, mut body) in self.levels(KIND) {
            let result = if body.get("budget").is_some() && !same_currency {
                Err(ApiError::unprocessable(
                    "currency_changed",
                    format!(
                        "That budget is in another currency; the organization now uses {currency}."
                    ),
                ))
            } else {
                if let Some(budget) = body.get_mut("budget") {
                    budget["amount"] = json!({"amount": budget["amount"], "currency": currency});
                }
                parse_body(body).and_then(|input: LimitsInput| input.validate(&currency, &[]))
            };
            let name = name_of(self.before, KIND, &scope.id);
            if let Some(stored) = self.checked(KIND, &scope.id, name.as_deref(), result)? {
                limits::store(&mut *conn, &scope, &stored).await?;
            }
        }
        Ok(())
    }

    /// As [`Self::limits`]: a value that would widen the level above is ignored when the policy
    /// is resolved.
    async fn logging(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "logging_policy";
        for (scope, body) in self.levels("logging_policies") {
            let result =
                parse_body(body).and_then(|p: logging::Policy| p.validate(scope.level, None));
            let name = name_of(self.before, "logging_policies", &scope.id);
            if let Some(policy) = self.checked(KIND, &scope.id, name.as_deref(), result)? {
                logging::store(&mut *conn, &scope, &policy).await?;
            }
        }
        Ok(())
    }

    async fn guardrails(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "guardrails";
        let levels = self.levels(KIND);
        if levels.is_empty() {
            return Ok(());
        }
        let before = guardrails::patterns(&mut *conn, self.org_id, None)
            .await?
            .len();
        for (scope, body) in levels {
            let rules = body.get("rules").cloned().unwrap_or_else(|| json!([]));
            let result = guardrails::check(scope.level, json!({"rules": rules}));
            let name = name_of(self.before, KIND, &scope.id);
            if let Some(rules) = self.checked(KIND, &scope.id, name.as_deref(), result)? {
                guardrails::store(&mut *conn, &scope, &rules).await?;
            }
        }
        // Counted once every level has its rules: a pattern may have moved from one to another.
        let after = guardrails::patterns(&mut *conn, self.org_id, None)
            .await?
            .len();
        let name = name_of(self.before, KIND, self.org_id);
        let org_id = self.org_id;
        self.checked(
            KIND,
            org_id,
            name.as_deref(),
            guardrails::check_total(after, before),
        )?;
        Ok(())
    }

    async fn mcp_servers(&mut self, conn: &mut PgConnection) -> ApiResult<()> {
        const KIND: &str = "mcp_server";
        // Accesses, left as they are now.
        const LEFT: [&str; 5] = [
            "has_credential",
            "approved",
            "all_projects",
            "project_ids",
            "elicitation",
        ];
        for (id, want, have) in self.differing("mcp_servers", &LEFT) {
            let moved = have.is_none_or(|h| {
                h["url"] != want["url"] || h["credential_header"] != want["credential_header"]
            });
            let result = self
                .mcp_server_input(&mut *conn, &without(want, &LEFT), have)
                .await;
            let Some(input) = self.checked(KIND, &id, want["name"].as_str(), result)? else {
                continue;
            };
            // A server that comes back has no approval and no project: it starts turned off.
            let lost = self.without_credential(KIND, &id, want, have, moved) || have.is_none();
            if lost && input.enabled {
                let reason = if have.is_some() {
                    "destination_changed"
                } else {
                    "recreated"
                };
                self.turned_off(KIND, &id, want, reason);
            }
            sqlx::query(
                "INSERT INTO mcp_servers (id, organization_id, name, url, credential_header,
                    on_premises, timeout_ms, enabled)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO UPDATE SET url = EXCLUDED.url,
                    credential_header = EXCLUDED.credential_header,
                    on_premises = EXCLUDED.on_premises, timeout_ms = EXCLUDED.timeout_ms,
                    enabled = EXCLUDED.enabled,
                    credential_enc = CASE WHEN $9 THEN NULL ELSE mcp_servers.credential_enc END,
                    credential_last_four =
                        CASE WHEN $9 THEN NULL ELSE mcp_servers.credential_last_four END,
                    credential_updated_at =
                        CASE WHEN $9 THEN NULL ELSE mcp_servers.credential_updated_at END,
                    revision = mcp_servers.revision + 1, updated_at = now()",
            )
            .bind(&id)
            .bind(self.org_id)
            .bind(&input.name)
            .bind(&input.url)
            .bind(&input.credential_header)
            .bind(input.on_premises)
            .bind(input.timeout_ms)
            .bind(input.enabled && !lost)
            .bind(moved)
            .execute(&mut *conn)
            .await?;
        }
        self.turn_off_later(
            conn,
            "mcp_servers",
            KIND,
            "UPDATE mcp_servers SET enabled = false, revision = revision + 1, updated_at = now()
             WHERE id = $1",
        )
        .await
    }

    async fn mcp_server_input(
        &self,
        conn: &mut PgConnection,
        want: &Value,
        have: Option<&Value>,
    ) -> ApiResult<ServerInput> {
        let mut input: ServerInput = parse_body(want.clone())?;
        input.validate()?;
        if have.is_none_or(|h| h["url"] != want["url"]) {
            let settings = load_settings(self.state).await?;
            egress::check_field(&settings, self.org_id, &input.url, "/url").await?;
        }
        if have.is_none() {
            // A server created later keeps its name, which never changes.
            self.taken(
                &mut *conn,
                "SELECT EXISTS (SELECT 1 FROM mcp_servers WHERE organization_id = $1 AND name = $2)",
                "mcp_server_name_taken",
                &input.name,
            )
            .await?;
            let servers: i64 =
                sqlx::query_scalar("SELECT count(*) FROM mcp_servers WHERE organization_id = $1")
                    .bind(self.org_id)
                    .fetch_one(conn)
                    .await?;
            if servers >= MAX_SERVERS {
                return Err(ApiError::unprocessable(
                    "mcp_server_limit",
                    format!("An organization has at most {MAX_SERVERS} MCP servers."),
                ));
            }
        }
        Ok(input)
    }
}

async fn deployment_input(
    conn: &mut PgConnection,
    org_id: &str,
    provider_id: &str,
    want: &Value,
) -> ApiResult<DeploymentInput> {
    let input: DeploymentInput = parse_body(without(want, &["provider_id"]))?;
    input.validate()?;
    // Missing only if the provider has a problem of its own.
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM providers WHERE id = $1 AND organization_id = $2)",
    )
    .bind(provider_id)
    .bind(org_id)
    .fetch_one(conn)
    .await?;
    if !known {
        return Err(ApiError::unprocessable(
            "unknown_provider",
            format!("Its provider {provider_id} cannot come back."),
        ));
    }
    Ok(input)
}

/// What restricts the traffic, apart from the rest: policies, guardrails, limits, logging and
/// the projects of a model. Who confirms must see that one of them goes away.
fn split_protections(all: Vec<ResourceChange>) -> (Vec<ResourceChange>, Vec<ResourceChange>) {
    let projects = |f: &FieldChange| f.field == "/project_ids";
    let (mut protections, mut others) = (Vec::new(), Vec::new());
    for mut c in all {
        match c.resource_type {
            "access_policy" | "limits" | "logging_policy" | "guardrails" => protections.push(c),
            "logical_model" if c.action == "updated" && c.fields.iter().any(projects) => {
                let (access, rest) = c.fields.into_iter().partition(projects);
                c.fields = rest;
                if !c.fields.is_empty() {
                    others.push(c.clone());
                }
                c.fields = access;
                protections.push(c);
            }
            _ => others.push(c),
        }
    }
    (protections, others)
}

/// Models that are on without a target that is on.
fn unroutable_models(doc: &Value) -> Vec<Value> {
    let resources = &doc["resources"];
    let usable = |target: &Value| {
        let deployment = target["deployment_id"]
            .as_str()
            .and_then(|id| resources["deployments"].get(id));
        let provider = deployment
            .and_then(|d| d["provider_id"].as_str())
            .and_then(|id| resources["providers"].get(id));
        deployment.is_some_and(|d| on(d, "enabled")) && provider.is_some_and(|p| on(p, "enabled"))
    };
    section(doc, "models")
        .filter(|(_, m)| on(m, "enabled"))
        .filter(|(_, m)| {
            let targets = m["route"]["targets"].as_array();
            !targets.is_some_and(|t| t.iter().any(usable))
        })
        .map(|(id, m)| named("logical_model", id, m))
        .collect()
}

/// The keys that the versions after `version` changed, the latest first, and how many they
/// are. A setting of a key has the id of the key; a rotation names the new key only, so the
/// one it replaces is added.
async fn changed_keys(
    conn: &mut PgConnection,
    org_id: &str,
    version: i64,
) -> ApiResult<(Vec<Value>, i64)> {
    let rows = sqlx::query(
        "WITH touched AS (
             SELECT c->>'resource_id' AS id, c->>'action' AS action, c->>'resource_type' AS kind,
                    v.version
             FROM config_versions v CROSS JOIN LATERAL jsonb_array_elements(v.changes) c
             WHERE v.organization_id = $1 AND v.version > $2),
         ids AS (
             SELECT id, version FROM touched
             UNION ALL
             SELECT k.rotated_from, t.version FROM touched t JOIN api_keys k ON k.id = t.id
             WHERE t.kind = 'api_key' AND t.action = 'created' AND k.rotated_from IS NOT NULL)
         SELECT k.id, k.name, k.project_id, k.status, k.expires_at, max(i.version) AS version,
                count(*) OVER () AS total
         FROM ids i JOIN api_keys k ON k.id = i.id AND k.organization_id = $1
         GROUP BY k.id ORDER BY max(i.version) DESC, k.id LIMIT $3",
    )
    .bind(org_id)
    .bind(version)
    .bind(MAX_KEYS)
    .fetch_all(conn)
    .await?;
    let total = rows.first().map_or(Ok(0), |r| r.try_get("total"))?;
    let listed = rows
        .iter()
        .map(|r| {
            let status: String = r.try_get("status")?;
            let expires_at: Option<OffsetDateTime> = r.try_get("expires_at")?;
            Ok(json!({
                "id": r.try_get::<String, _>("id")?,
                "name": r.try_get::<String, _>("name")?,
                "project_id": r.try_get::<String, _>("project_id")?,
                "status": keys::status(&status, expires_at),
                "last_version": r.try_get::<i64, _>("version")?,
            }))
        })
        .collect::<ApiResult<_>>()?;
    Ok((listed, total))
}
