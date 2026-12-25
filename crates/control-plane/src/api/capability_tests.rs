//! Capability tests in the Admin API (ADR-0056, docs/spec/capability-tests.md): the
//! estimate of their cost, the launch, which stores one `queued` test per deployment for
//! the dispatcher ([`crate::capability_tests`]), and the runs with their results.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use lgw_capability_tests::{Color, Confirmation, ProbeName, Suite, UnitPrice};
use lgw_config::money::{self, Amount};
use rand::RngExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::api::limits::Money;
use crate::api::pricing::PriceEntry;
use crate::audit::{self, Event};
use crate::auth::{OrgRole, Principal};
use crate::capability_tests::{suite_version, test_json};
use crate::crypto::new_id;
use crate::error::{ApiError, ApiResult};
use crate::http::{PageParams, page, parse_body};
use crate::idempotency;
use crate::state::AppState;

/// `CapabilityTestSelection`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    deployment_ids: Vec<String>,
    #[serde(default)]
    probes: Option<Vec<ProbeName>>,
}

/// `CapabilityTestLaunch`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    deployment_ids: Vec<String>,
    #[serde(default)]
    probes: Option<Vec<ProbeName>>,
    #[serde(default)]
    max_cost_per_deployment: Option<Money>,
    #[serde(default)]
    accept_unknown_cost: bool,
}

/// The probes asked for, in their order; every probe of the suite, in its order, when none.
fn probes(asked: Option<Vec<ProbeName>>) -> ApiResult<Vec<ProbeName>> {
    let Some(asked) = asked else {
        return Ok(Suite::get().probes.iter().map(|p| p.name).collect());
    };
    if asked.is_empty() || asked.len() > 5 {
        return Err(ApiError::validation("/probes", "from 1 to 5 probes"));
    }
    for (i, p) in asked.iter().enumerate() {
        if asked[..i].contains(p) {
            return Err(ApiError::validation(
                &format!("/probes/{i}"),
                "repeated probe",
            ));
        }
    }
    Ok(asked)
}

fn check_ids(ids: &[String]) -> ApiResult<()> {
    if ids.is_empty() || ids.len() > 50 {
        return Err(ApiError::validation(
            "/deployment_ids",
            "from 1 to 50 deployments",
        ));
    }
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            return Err(ApiError::validation(
                &format!("/deployment_ids/{i}"),
                "repeated deployment",
            ));
        }
    }
    Ok(())
}

/// What a test needs to know of a deployment, from the database.
struct Target {
    id: String,
    provider_id: String,
    family: String,
    address: Option<String>,
    upstream_model: String,
    /// The `resource.local` rule (ADR-0039).
    local: bool,
    /// The price in force, with its currency; `None` without a price.
    price: Option<(UnitPrice, String)>,
}

impl Target {
    fn estimate(&self, probes: &[ProbeName]) -> Option<(Amount, &str)> {
        let (price, currency) = self.price.as_ref()?;
        lgw_capability_tests::estimate(probes, Some(price)).map(|a| (a, currency.as_str()))
    }
}

fn money_json((amount, currency): (Amount, &str)) -> Value {
    json!({"amount": money::format(amount), "currency": currency})
}

/// The deployments of `ids` in the organization, in that order; `422 unknown_deployment`
/// for one that is not.
async fn targets(conn: &mut PgConnection, org_id: &str, ids: &[String]) -> ApiResult<Vec<Target>> {
    let rows = sqlx::query(
        "SELECT d.id, d.provider_id, d.upstream_model, d.remote_execution, p.family, p.base_url,
                p.on_premises
         FROM deployments d JOIN providers p ON p.id = d.provider_id
         WHERE d.organization_id = $1 AND d.id = ANY($2)",
    )
    .bind(org_id)
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let prices = prices_in_force(conn, org_id).await?;
    let mut out = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let Some(r) = rows.iter().find(|r| r.get::<String, _>("id") == *id) else {
            return Err(ApiError::unprocessable(
                "unknown_deployment",
                format!("{id} is not a deployment of this organization"),
            )
            .field(format!("/deployment_ids/{i}"), "unknown deployment"));
        };
        let price = prices
            .iter()
            .find(|e| e.deployment_id == *id)
            .and_then(|e| {
                let unit = UnitPrice::parse(
                    e.input_per_mtok.as_deref(),
                    e.output_per_mtok.as_deref(),
                    e.per_request.as_deref(),
                )?;
                Some((unit, e.currency.clone()))
            });
        out.push(Target {
            id: id.clone(),
            provider_id: r.try_get("provider_id")?,
            family: r.try_get("family")?,
            address: r.try_get("base_url")?,
            upstream_model: r.try_get("upstream_model")?,
            local: r.try_get::<bool, _>("on_premises")?
                && !r.try_get::<bool, _>("remote_execution")?,
            price,
        });
    }
    Ok(out)
}

/// The price entry in force now for each deployment of the organization, as the compiler
/// puts it in the snapshot: the newest list already in force that names it.
async fn prices_in_force(conn: &mut PgConnection, org_id: &str) -> ApiResult<Vec<PriceEntry>> {
    let mut out: Vec<PriceEntry> = Vec::new();
    for r in sqlx::query(
        "SELECT entries FROM price_lists WHERE organization_id = $1 AND effective_from <= now()
         ORDER BY effective_from DESC, id DESC",
    )
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?
    {
        let entries: Vec<PriceEntry> =
            serde_json::from_value(r.try_get("entries")?).map_err(|_| ApiError::internal())?;
        for e in entries {
            if !out.iter().any(|o| o.deployment_id == e.deployment_id) {
                out.push(e);
            }
        }
    }
    Ok(out)
}

/// `POST /organizations/{org}/capability-tests/estimate`: the cost ceiling of each
/// deployment and the confirmation its launch needs. Stores and sends nothing.
pub async fn estimate(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let input: Selection = parse_body(body)?;
    check_ids(&input.deployment_ids)?;
    let probes = probes(input.probes)?;
    let mut conn = state.pool.acquire().await?;
    let targets = targets(&mut conn, &org_id, &input.deployment_ids).await?;
    let deployments: Vec<Value> = targets
        .iter()
        .map(|t| {
            let estimate = t.estimate(&probes);
            let confirmation =
                match lgw_capability_tests::confirmation(t.local, estimate.map(|e| e.0)) {
                    Confirmation::None => "none",
                    Confirmation::MaxCost => "max_cost",
                    Confirmation::AcceptUnknownCost => "accept_unknown_cost",
                };
            json!({
                "deployment_id": t.id,
                "local": t.local,
                "estimate": estimate.map_or(Value::Null, money_json),
                "confirmation": confirmation,
            })
        })
        .collect();
    Ok(Json(json!({
        "suite_version": suite_version(),
        "probes": probes,
        "deployments": deployments,
    })))
}

#[derive(Deserialize)]
pub struct LaunchQuery {
    node_id: Option<String>,
}

/// The confirmation of a launch, checked for each deployment; the amount a test may spend
/// (`max_cost` of the job), absent with no cap.
fn confirm(
    targets: &[Target],
    probes: &[ProbeName],
    input: &Launch,
) -> ApiResult<Vec<Option<Value>>> {
    let max = match &input.max_cost_per_deployment {
        None => None,
        Some(m) => {
            let currency_ok =
                m.currency.len() == 3 && m.currency.bytes().all(|b| b.is_ascii_uppercase());
            match money::parse(&m.amount) {
                Some(amount) if currency_ok => Some((amount, m.currency.as_str())),
                _ => {
                    return Err(ApiError::validation(
                        "/max_cost_per_deployment",
                        "an amount such as 0.25, at most 10 decimals, and a currency such as USD",
                    ));
                }
            }
        }
    };
    let mut caps = Vec::new();
    let mut err = ApiError::unprocessable(
        "cost_confirmation_required",
        "A deployment that is not local needs max_cost_per_deployment, in the currency of its price and not below its estimate, or accept_unknown_cost without a price.",
    );
    for (i, t) in targets.iter().enumerate() {
        let estimate = t.estimate(probes);
        match lgw_capability_tests::confirmation(t.local, estimate.map(|e| e.0)) {
            Confirmation::None => caps.push(None),
            Confirmation::AcceptUnknownCost if input.accept_unknown_cost => caps.push(None),
            Confirmation::AcceptUnknownCost => {
                err = err.field(
                    format!("/deployment_ids/{i}"),
                    "no price: accept_unknown_cost is needed",
                );
            }
            Confirmation::MaxCost => {
                let (estimate, currency) = estimate.expect("a known estimate asks for max_cost");
                match max {
                    Some((amount, c)) if c == currency && amount >= estimate => {
                        caps.push(Some(money_json((amount, c))));
                    }
                    _ => {
                        err = err.field(
                            format!("/deployment_ids/{i}"),
                            format!(
                                "max_cost_per_deployment of at least {} {currency} is needed",
                                money::format(estimate)
                            ),
                        );
                    }
                }
            }
        }
    }
    if err.errors.is_empty() {
        Ok(caps)
    } else {
        Err(err)
    }
}

/// The snapshot a test carries: the first that publishes the deployments as the launch
/// sees them, once the organization has no change waiting for the compiler; and the
/// deployments of the latest snapshot. A change committed a moment ago waits for its
/// snapshot a few seconds.
async fn published(state: &AppState, org_id: &str) -> ApiResult<(i64, Vec<String>)> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let first = loop {
        let row = sqlx::query(
            "SELECT bool_or(snapshot_version IS NULL) AS pending, max(snapshot_version) AS first
             FROM config_versions WHERE organization_id = $1",
        )
        .bind(org_id)
        .fetch_one(&state.pool)
        .await?;
        let pending: Option<bool> = row.try_get("pending")?;
        let first: Option<i64> = row.try_get("first")?;
        let latest = state.published.borrow().as_ref().map(|p| p.version);
        let ready =
            !pending.unwrap_or(false) && latest.is_some_and(|l| first.is_none_or(|f| l >= f));
        if ready {
            break first;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ApiError::conflict(
                "deployment_not_published",
                "The latest configuration change is not in a snapshot yet: try again shortly.",
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let latest = state
        .published
        .borrow()
        .clone()
        .expect("checked above: a snapshot is published");
    let snapshot: Value = serde_json::from_slice(&latest.body).map_err(|_| ApiError::internal())?;
    let ids = snapshot["deployments"]
        .as_array()
        .map(|d| {
            d.iter()
                .filter_map(|d| d["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok((first.unwrap_or(latest.version), ids))
}

/// Two colors drawn at random among those of the suite, repeats allowed.
fn colors() -> Vec<Color> {
    let all: Vec<Color> = Suite::get().colors.keys().copied().collect();
    let mut rng = rand::rng();
    (0..2)
        .map(|_| all[rng.random_range(0..all.len())])
        .collect()
}

/// `POST /organizations/{org}/capability-tests`: one `queued` test per deployment, `202`.
pub async fn launch(
    State(state): State<Arc<AppState>>,
    who: Principal,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Query(q): Query<LaunchQuery>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if q.node_id.is_some() {
        who.require_installation_admin()?;
    }
    let fingerprint = format!(
        "POST /organizations/{org_id}/capability-tests?node_id={} {body}",
        q.node_id.as_deref().unwrap_or_default()
    );
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: Launch = parse_body(body)?;
        check_ids(&input.deployment_ids)?;
        let probes = probes(input.probes.clone())?;
        let mut conn = state.pool.acquire().await?;
        let targets = targets(&mut conn, &org_id, &input.deployment_ids).await?;
        drop(conn);

        let (snapshot_version, published) = published(&state, &org_id).await?;
        let mut unpublished = ApiError::conflict(
            "deployment_not_published",
            "A deployment must be in a published snapshot: enabled, with its provider enabled.",
        );
        for (i, t) in targets.iter().enumerate() {
            if !published.contains(&t.id) {
                unpublished = unpublished.field(format!("/deployment_ids/{i}"), "not published");
            }
        }
        if !unpublished.errors.is_empty() {
            return Err(unpublished);
        }
        let in_progress: Vec<String> = sqlx::query_scalar(
            "SELECT deployment_id FROM capability_tests
             WHERE deployment_id = ANY($1) AND state IN ('queued', 'running')",
        )
        .bind(&input.deployment_ids)
        .fetch_all(&state.pool)
        .await?;
        if !in_progress.is_empty() {
            return Err(in_progress_error(&input.deployment_ids, &in_progress));
        }
        let caps = confirm(&targets, &probes, &input)?;

        let nodes = crate::capability_tests::nodes(&state).await?;
        let connected = match q.node_id.as_deref() {
            Some(id) => nodes.iter().any(|n| n.id == id),
            None => !nodes.is_empty(),
        };
        if !connected {
            // The same answer for an id that is not a node: the parameter does not tell
            // which ids exist.
            return Err(ApiError::conflict(
                "node_not_connected",
                "No node that reads credentials has asked for capability tests with the suite of this control plane in the last 35 seconds.",
            ));
        }

        let mut tx = state.pool.begin().await?;
        let project_id: String = sqlx::query_scalar(
            "SELECT id FROM projects WHERE organization_id = $1 AND is_default",
        )
        .bind(&org_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            ApiError::conflict("no_default_project", "The organization has no default project.")
        })?;
        let mut data = Vec::new();
        for (t, cap) in targets.iter().zip(caps) {
            let id = new_id("ctest");
            let colors = probes.contains(&ProbeName::Vision).then(colors);
            let inserted = sqlx::query(
                "INSERT INTO capability_tests
                    (id, organization_id, provider_id, deployment_id, provider_family,
                     provider_address, upstream_model, suite_version, probes, colors, project_id,
                     snapshot_version, estimate, max_cost, node_id, pinned, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
                 RETURNING *, NULL::text AS node_name",
            )
            .bind(&id)
            .bind(&org_id)
            .bind(&t.provider_id)
            .bind(&t.id)
            .bind(&t.family)
            .bind(&t.address)
            .bind(&t.upstream_model)
            .bind(suite_version())
            .bind(json!(probes))
            .bind(colors.map(|c| json!(c)))
            .bind(&project_id)
            .bind(snapshot_version)
            .bind(t.estimate(&probes).map(money_json))
            .bind(cap)
            .bind(&q.node_id)
            .bind(q.node_id.is_some())
            .bind(&who.user_id)
            .fetch_one(&mut *tx)
            .await;
            let row = match inserted {
                Ok(row) => row,
                // A launch that raced this one.
                Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {
                    return Err(in_progress_error(
                        &input.deployment_ids,
                        std::slice::from_ref(&t.id),
                    ));
                }
                Err(e) => return Err(e.into()),
            };
            audit::write(
                &mut tx,
                &who,
                Event::new("capability_test.launched", "capability_test")
                    .resource(&id)
                    .org(&org_id),
            )
            .await?;
            data.push(test_json(&row, &who)?);
        }
        tx.commit().await?;
        state.tests.work.notify_one();
        Ok((StatusCode::ACCEPTED, Json(json!({"data": data}))).into_response())
    })
    .await
}

fn in_progress_error(ids: &[String], busy: &[String]) -> ApiError {
    let mut err = ApiError::conflict(
        "capability_test_in_progress",
        "A deployment already has a capability test queued or running.",
    );
    for (i, id) in ids.iter().enumerate() {
        if busy.contains(id) {
            err = err.field(format!("/deployment_ids/{i}"), "a test is in progress");
        }
    }
    err
}

#[derive(Deserialize)]
pub struct ListQuery {
    deployment_id: Option<String>,
    provider_id: Option<String>,
    state: Option<String>,
    #[serde(flatten)]
    page: PageParams,
}

/// Every query feeding [`test_json`] also selects the name of the node (a macro, so that
/// the SQL stays a static string).
macro_rules! select_test {
    () => {
        "SELECT t.*, n.name AS node_name FROM capability_tests t
         LEFT JOIN nodes n ON n.id = t.node_id"
    };
}

/// `GET /organizations/{org}/capability-tests`: the most recent first.
pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    if q.state
        .as_deref()
        .is_some_and(|s| !matches!(s, "queued" | "running" | "completed" | "expired"))
    {
        return Err(ApiError::validation(
            "/state",
            "queued, running, completed or expired",
        ));
    }
    let limit = q.page.limit()?;
    let rows = sqlx::query(concat!(
        select_test!(),
        " WHERE t.organization_id = $1
           AND ($2::text IS NULL OR t.deployment_id = $2)
           AND ($3::text IS NULL OR t.provider_id = $3)
           AND ($4::text IS NULL OR t.state = $4)
           AND ($5::text IS NULL OR t.id < $5)
         ORDER BY t.id DESC LIMIT $6"
    ))
    .bind(&org_id)
    .bind(&q.deployment_id)
    .bind(&q.provider_id)
    .bind(&q.state)
    .bind(q.page.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows
        .iter()
        .map(|r| test_json(r, &who))
        .collect::<ApiResult<_>>()?;
    Ok(Json(page(items, ids, limit)))
}

/// `GET /organizations/{org}/capability-tests/{test_id}`.
pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, test_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let row: PgRow = sqlx::query(concat!(
        select_test!(),
        " WHERE t.id = $1 AND t.organization_id = $2"
    ))
    .bind(&test_id)
    .bind(&org_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(ApiError::not_found)?;
    Ok(Json(test_json(&row, &who)?))
}
