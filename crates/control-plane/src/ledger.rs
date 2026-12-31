//! Usage ledger (ADR-0012) and its intake from the nodes (ADR-0013).
//!
//! Nodes send their usage events in batches; one transaction stores the new ones, skips
//! those already stored (at-least-once delivery), and updates the hourly and daily
//! aggregates that `GET /usage` reads. Events are partitioned by month; a background
//! task drops the partitions past the retention, which the installation chooses
//! (`ledger_retention_months`).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use time::{Date, Month, OffsetDateTime, Time};

use crate::distribution::authenticate_node;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// Whole months of usage events and hourly aggregates kept, from the installation
/// settings: the drops of the retention and the intake use it. Daily aggregates never
/// expire.
#[derive(Debug)]
pub struct Retention(AtomicU16);

impl Default for Retention {
    fn default() -> Self {
        Self(AtomicU16::new(crate::egress::DEFAULT_RETENTION_MONTHS))
    }
}

impl Retention {
    pub fn months(&self) -> u16 {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set(&self, months: u16) {
        self.0.store(months, Ordering::Relaxed);
    }
}
/// Ids of stored events, for duplicate detection, are kept this long.
const DEDUP_DAYS: i64 = 35;
pub const MAX_BATCH: usize = 1000;
pub const MAX_BODY: usize = 8 * 1024 * 1024;
const USAGE_TYPE: &str = "lgw.usage.recorded";
const USAGE_SCHEMA: &str = include_str!("../../../spec/schemas/events/0.1/usage.schema.json");

fn usage_validator() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| {
        let schema: Value = serde_json::from_str(USAGE_SCHEMA).expect("embedded schema is JSON");
        jsonschema::validator_for(&schema).expect("embedded schema compiles")
    })
}

/// One usage event, flattened for the ledger.
#[derive(Debug, Clone)]
struct Row {
    event_id: String,
    occurred_at: OffsetDateTime,
    source: String,
    request_id: String,
    config_version: i64,
    organization_id: String,
    project_id: String,
    api_key_id: String,
    user_id: Option<String>,
    model: String,
    deployment_id: Option<String>,
    provider_family: Option<String>,
    upstream_model: Option<String>,
    dialect: String,
    stream: bool,
    translated: bool,
    status: String,
    stop_reason: Option<String>,
    error_category: Option<String>,
    http_status: Option<i32>,
    attempts: i32,
    /// The attempts as they arrived, for provider health (ADR-0028).
    attempt_details: Option<Value>,
    /// Receipt (ADR-0054): every attempt went to a destination hosted on premises.
    local: Option<bool>,
    constraints: Option<Value>,
    warnings: Option<Value>,
    /// The signed receipt as the client got it (ADR-0061).
    signed_receipt: Option<String>,
    /// What the content rules found (ADR-0063).
    guardrails: Option<Value>,
    input_tokens: i64,
    cached_input_tokens: i64,
    cache_write_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    usage_source: Option<String>,
    cost: String,
    currency: Option<String>,
    price_list_id: Option<String>,
    duration_ms: i64,
    time_to_first_token_ms: Option<i64>,
    /// Access policies that refused the request: one audit event each.
    policy_ids: Vec<String>,
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn n(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}

/// Checks one event and flattens it. `Err` names the problem for the 422. An event older
/// than the retention (`months`) is kept at the time it reached us.
fn parse_event(e: &Value, now: OffsetDateTime, months: u16) -> Result<Row, String> {
    if e["type"] != USAGE_TYPE {
        return Err(format!("type must be {USAGE_TYPE}"));
    }
    let errors: Vec<String> = usage_validator()
        .iter_errors(e)
        .take(3)
        .map(|err| format!("{err} at {}", err.instance_path()))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    let d = &e["data"];
    let time = e["time"].as_str().unwrap_or_default();
    let mut occurred_at =
        OffsetDateTime::parse(time, &time::format_description::well_known::Rfc3339)
            .map_err(|_| "time is not RFC 3339".to_string())?;
    // A node clock far off would create partitions years away: keep the event, at the
    // time it reached us.
    if occurred_at > now + time::Duration::days(1)
        || occurred_at < now - time::Duration::days(i64::from(months) * 31)
    {
        tracing::warn!(event = %e["id"], time, "usage event time out of range: stored at the receive time");
        occurred_at = now;
    }
    let u = &d["usage"];
    Ok(Row {
        event_id: s(&e["id"]).unwrap_or_default(),
        occurred_at,
        source: s(&e["source"]).unwrap_or_default(),
        request_id: s(&d["request_id"]).unwrap_or_default(),
        config_version: n(&d["config_version"]),
        organization_id: s(&d["tenant"]["organization_id"]).unwrap_or_default(),
        project_id: s(&d["tenant"]["project_id"]).unwrap_or_default(),
        api_key_id: s(&d["tenant"]["api_key_id"]).unwrap_or_default(),
        user_id: s(&d["tenant"]["user_id"]),
        model: s(&d["model"]).unwrap_or_default(),
        deployment_id: s(&d["deployment"]["id"]),
        provider_family: s(&d["deployment"]["provider_family"]),
        upstream_model: s(&d["deployment"]["upstream_model"]),
        dialect: s(&d["dialect"]).unwrap_or_default(),
        stream: d["stream"].as_bool().unwrap_or(false),
        translated: d["translated"].as_bool().unwrap_or(false),
        status: s(&d["outcome"]["status"]).unwrap_or_default(),
        stop_reason: s(&d["outcome"]["stop_reason"]),
        error_category: s(&d["outcome"]["error_category"]),
        http_status: d["outcome"]["http_status"]
            .as_i64()
            .and_then(|h| i32::try_from(h).ok()),
        attempts: d["attempts"]
            .as_array()
            .map_or(0, |a| i32::try_from(a.len()).unwrap_or(i32::MAX)),
        attempt_details: d["attempts"].is_array().then(|| d["attempts"].clone()),
        local: all_local(&d["attempts"]),
        constraints: d["constraints"]
            .is_object()
            .then(|| d["constraints"].clone()),
        warnings: d["warnings"].is_array().then(|| d["warnings"].clone()),
        signed_receipt: s(&d["signed_receipt"]),
        guardrails: d["guardrails"].is_object().then(|| d["guardrails"].clone()),
        input_tokens: n(&u["input_tokens"]),
        cached_input_tokens: n(&u["cache_read_tokens"]),
        cache_write_tokens: n(&u["cache_write_tokens"]),
        output_tokens: n(&u["output_tokens"]),
        reasoning_tokens: n(&u["reasoning_tokens"]),
        usage_source: s(&u["source"]),
        cost: s(&d["cost"]["amount"]).unwrap_or_else(|| "0".into()),
        currency: s(&d["cost"]["currency"]),
        price_list_id: s(&d["cost"]["price_list_id"]),
        duration_ms: n(&d["timing"]["duration_ms"]),
        time_to_first_token_ms: d["timing"]["time_to_first_token_ms"].as_i64(),
        policy_ids: d["outcome"]["policy_ids"]
            .as_array()
            .map(|a| a.iter().filter_map(s).take(20).collect())
            .unwrap_or_default(),
    })
}

/// The receipt's `local`: every attempt went to a destination hosted on premises, true
/// with none, since then no destination received the prompt. `None` when an attempt does
/// not say it: an event before schema 0.1.4.
fn all_local(attempts: &Value) -> Option<bool> {
    let mut all = true;
    for a in attempts.as_array().into_iter().flatten() {
        all &= a["local"].as_bool()?;
    }
    Some(all)
}

/// First instant of the month of `t`, UTC.
fn month_start(t: OffsetDateTime) -> OffsetDateTime {
    let t = t.to_offset(time::UtcOffset::UTC);
    Date::from_calendar_date(t.year(), t.month(), 1)
        .expect("day 1 exists")
        .with_time(Time::MIDNIGHT)
        .assume_utc()
}

fn add_months(t: OffsetDateTime, months: i32) -> OffsetDateTime {
    let idx = t.year() * 12 + i32::from(u8::from(t.month())) - 1 + months;
    let month = Month::try_from(u8::try_from(idx.rem_euclid(12) + 1).expect("1..=12"))
        .expect("valid month");
    Date::from_calendar_date(idx.div_euclid(12), month, 1)
        .expect("day 1 exists")
        .with_time(Time::MIDNIGHT)
        .assume_utc()
}

fn partition_name(start: OffsetDateTime) -> String {
    format!(
        "usage_events_{:04}{:02}",
        start.year(),
        u8::from(start.month())
    )
}

/// Creates the partition of the month that starts at `start` if it does not exist.
async fn ensure_partition(conn: &mut PgConnection, start: OffsetDateTime) -> ApiResult<()> {
    let name = partition_name(start);
    let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(&name)
        .fetch_one(&mut *conn)
        .await?;
    if exists {
        return Ok(());
    }
    // Two batches of a new month may race: serialize the creation only.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('usage_events_partitions'))")
        .execute(&mut *conn)
        .await?;
    let ts = |t: OffsetDateTime| crate::http::ts(t);
    // The name and bounds come from a date, never from input text.
    let sql = format!(
        "CREATE TABLE IF NOT EXISTS {name} PARTITION OF usage_events FOR VALUES FROM ('{}') TO ('{}')",
        ts(start),
        ts(add_months(start, 1))
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn upsert_aggregate(
    conn: &mut PgConnection,
    table: &str,
    unit: &str,
    r: &Row,
    currency: &str,
) -> ApiResult<()> {
    let sql = format!(
        "INSERT INTO {table} (bucket, organization_id, project_id, api_key_id, model, deployment_id,
            provider_family, user_id, currency, requests, errors, estimated, input_tokens,
            cached_input_tokens, cache_write_tokens, output_tokens, reasoning_tokens, cost,
            translated)
         VALUES (date_trunc('{unit}', $1, 'UTC'), $2, $3, $4, $5, $6, $7, $8, $9, 1, $10, $11,
            $12, $13, $14, $15, $16, $17::numeric, $18)
         ON CONFLICT (bucket, organization_id, project_id, api_key_id, model, deployment_id,
            provider_family, user_id, currency) DO UPDATE SET
            requests = {table}.requests + 1,
            errors = {table}.errors + EXCLUDED.errors,
            estimated = {table}.estimated + EXCLUDED.estimated,
            input_tokens = {table}.input_tokens + EXCLUDED.input_tokens,
            cached_input_tokens = {table}.cached_input_tokens + EXCLUDED.cached_input_tokens,
            cache_write_tokens = {table}.cache_write_tokens + EXCLUDED.cache_write_tokens,
            output_tokens = {table}.output_tokens + EXCLUDED.output_tokens,
            reasoning_tokens = {table}.reasoning_tokens + EXCLUDED.reasoning_tokens,
            cost = {table}.cost + EXCLUDED.cost,
            translated = {table}.translated + EXCLUDED.translated"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(r.occurred_at)
        .bind(&r.organization_id)
        .bind(&r.project_id)
        .bind(&r.api_key_id)
        .bind(&r.model)
        .bind(r.deployment_id.as_deref().unwrap_or(""))
        .bind(r.provider_family.as_deref().unwrap_or(""))
        .bind(r.user_id.as_deref().unwrap_or(""))
        .bind(currency)
        .bind(i64::from(r.status == "error"))
        .bind(i64::from(r.usage_source.as_deref() == Some("estimated")))
        .bind(r.input_tokens)
        .bind(r.cached_input_tokens)
        .bind(r.cache_write_tokens)
        .bind(r.output_tokens)
        .bind(r.reasoning_tokens)
        .bind(&r.cost)
        .bind(i64::from(r.translated))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Stores the new events of a batch; returns (accepted, duplicates).
async fn store(pool: &PgPool, rows: &[Row]) -> ApiResult<(usize, usize)> {
    let mut tx = pool.begin().await?;
    let months: BTreeSet<OffsetDateTime> =
        rows.iter().map(|r| month_start(r.occurred_at)).collect();
    for m in months {
        ensure_partition(&mut tx, m).await?;
    }
    let mut currencies: HashMap<String, String> = HashMap::new();
    let mut last_used: HashMap<&str, OffsetDateTime> = HashMap::new();
    let (mut accepted, mut duplicates) = (0, 0);
    for r in rows {
        let new: Option<String> = sqlx::query_scalar(
            "INSERT INTO usage_event_ids (event_id) VALUES ($1) ON CONFLICT DO NOTHING RETURNING event_id",
        )
        .bind(&r.event_id)
        .fetch_optional(&mut *tx)
        .await?;
        if new.is_none() {
            duplicates += 1;
            continue;
        }
        accepted += 1;
        let currency = match &r.currency {
            Some(c) => c.clone(),
            None => match currencies.get(&r.organization_id) {
                Some(c) => c.clone(),
                None => {
                    let c: Option<String> = sqlx::query_scalar(
                        "SELECT coalesce(settings->>'currency', 'USD') FROM organizations WHERE id = $1",
                    )
                    .bind(&r.organization_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                    let c = c.unwrap_or_else(|| "USD".into());
                    currencies.insert(r.organization_id.clone(), c.clone());
                    c
                }
            },
        };
        sqlx::query(
            "INSERT INTO usage_events (event_id, request_id, occurred_at, source, config_version,
                organization_id, project_id, api_key_id, user_id, model, deployment_id,
                provider_family, upstream_model, dialect, stream, status, stop_reason,
                error_category, http_status, attempts, input_tokens, cached_input_tokens,
                cache_write_tokens, output_tokens, reasoning_tokens, usage_source, cost, currency,
                price_list_id, duration_ms, time_to_first_token_ms, translated, attempt_details,
                local, constraints, warnings, signed_receipt, guardrails)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                $18, $19, $20, $21, $22, $23, $24, $25, $26, $27::numeric, $28, $29, $30, $31,
                $32, $33, $34, $35, $36, $37, $38)",
        )
        .bind(&r.event_id)
        .bind(&r.request_id)
        .bind(r.occurred_at)
        .bind(&r.source)
        .bind(r.config_version)
        .bind(&r.organization_id)
        .bind(&r.project_id)
        .bind(&r.api_key_id)
        .bind(&r.user_id)
        .bind(&r.model)
        .bind(&r.deployment_id)
        .bind(&r.provider_family)
        .bind(&r.upstream_model)
        .bind(&r.dialect)
        .bind(r.stream)
        .bind(&r.status)
        .bind(&r.stop_reason)
        .bind(&r.error_category)
        .bind(r.http_status)
        .bind(r.attempts)
        .bind(r.input_tokens)
        .bind(r.cached_input_tokens)
        .bind(r.cache_write_tokens)
        .bind(r.output_tokens)
        .bind(r.reasoning_tokens)
        .bind(&r.usage_source)
        .bind(&r.cost)
        .bind(&currency)
        .bind(&r.price_list_id)
        .bind(r.duration_ms)
        .bind(r.time_to_first_token_ms)
        .bind(r.translated)
        .bind(&r.attempt_details)
        .bind(r.local)
        .bind(&r.constraints)
        .bind(&r.warnings)
        .bind(&r.signed_receipt)
        .bind(&r.guardrails)
        .execute(&mut *tx)
        .await?;
        // A refusal by an access policy is an audit fact (ADR-0026), written once: only
        // for events seen for the first time.
        for policy in &r.policy_ids {
            let meta = crate::auth::RequestMeta {
                ip: None,
                client: None,
                user_agent: None,
                request_id: r.request_id.clone(),
            };
            let reason = format!("{} ({}, {})", r.model, r.dialect, r.source);
            crate::audit::write_with_meta(
                &mut tx,
                &json!({"type": "api_key", "id": r.api_key_id, "email": null}),
                Some(&meta),
                crate::audit::Event::new("inference.denied", "access_policy")
                    .resource(policy)
                    .org(&r.organization_id)
                    .project(&r.project_id)
                    .outcome("denied")
                    .reason(Some(&reason)),
            )
            .await?;
        }
        upsert_aggregate(&mut tx, "usage_hourly", "hour", r, &currency).await?;
        upsert_aggregate(&mut tx, "usage_daily", "day", r, &currency).await?;
        let e = last_used.entry(&r.api_key_id).or_insert(r.occurred_at);
        *e = (*e).max(r.occurred_at);
    }
    // «Last used» of the keys, shown by the console.
    for (key, at) in last_used {
        sqlx::query(
            "UPDATE api_keys SET last_used_at = GREATEST(coalesce(last_used_at, $2), $2) WHERE id = $1",
        )
        .bind(key)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok((accepted, duplicates))
}

/// `POST /distribution/v1/events`.
pub async fn ingest(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let node = authenticate_node(&state, &headers).await?;
    let batch: Vec<Value> = serde_json::from_slice(&body).map_err(|e| {
        ApiError::validation("", format!("expected a JSON array of CloudEvents: {e}"))
    })?;
    if batch.is_empty() {
        return Err(ApiError::validation("", "at least one event"));
    }
    if batch.len() > MAX_BATCH {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "batch_too_large",
            format!("At most {MAX_BATCH} events per batch."),
        ));
    }
    let now = OffsetDateTime::now_utc();
    let months = state.retention.months();
    let mut rows = Vec::with_capacity(batch.len());
    for (i, e) in batch.iter().enumerate() {
        let row = parse_event(e, now, months).map_err(|why| {
            ApiError::unprocessable("event_invalid", format!("Event {i} is not valid: {why}"))
                .field(format!("/{i}"), why)
        })?;
        rows.push(row);
    }
    let (accepted, duplicates) = store(&state.pool, &rows).await?;
    tracing::debug!(node, accepted, duplicates, "usage events stored");
    Ok(Json(
        json!({"accepted": accepted, "duplicates": duplicates}),
    ))
}

/// Drops what is past the retention, once at start and then every hour.
pub async fn run_retention(state: Arc<AppState>) {
    loop {
        if let Err(e) = retention(&state, OffsetDateTime::now_utc()).await {
            tracing::error!(error = %e, "usage ledger retention failed");
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// One run of the retention at `now`: with 13 months, on any day of December 2026 the
/// ledger keeps November 2025 to December 2026. The months come from the database, so a
/// change made through another control plane counts too.
pub async fn retention(state: &AppState, now: OffsetDateTime) -> anyhow::Result<()> {
    let settings = crate::api::installation::load_settings(state)
        .await
        .map_err(|e| anyhow::anyhow!("cannot read the installation settings: {}", e.detail))?;
    let months = settings.retention_months();
    state.retention.set(months);
    let pool = &state.pool;
    let cutoff = add_months(month_start(now), -i32::from(months));
    let parts: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_inherits i
         JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_class p ON p.oid = i.inhparent
         WHERE p.relname = 'usage_events'",
    )
    .fetch_all(pool)
    .await?;
    let keep_from = partition_name(cutoff);
    for p in parts {
        // Names are usage_events_YYYYMM: text order is time order.
        if p.len() == keep_from.len() && p < keep_from {
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE IF EXISTS {p}")))
                .execute(pool)
                .await?;
            tracing::info!(partition = %p, "usage partition past retention dropped");
        }
    }
    sqlx::query("DELETE FROM usage_hourly WHERE bucket < $1")
        .bind(cutoff)
        .execute(pool)
        .await?;
    sqlx::query(
        "DELETE FROM usage_event_ids WHERE received_at < now() - make_interval(days => $1)",
    )
    .bind(i32::try_from(DEDUP_DAYS)?)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
    }

    #[test]
    fn months() {
        let t = at("2026-12-13T15:00:00+01:00");
        assert_eq!(month_start(t), at("2026-12-01T00:00:00Z"));
        assert_eq!(add_months(month_start(t), 1), at("2027-01-01T00:00:00Z"));
        assert_eq!(add_months(month_start(t), -13), at("2025-11-01T00:00:00Z"));
        assert_eq!(partition_name(month_start(t)), "usage_events_202612");
    }

    #[test]
    fn fixture_event_parses() {
        let e: Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/events/0.1/usage-stream-success.json"
        ))
        .unwrap();
        let now = at(e["time"].as_str().unwrap());
        let r = parse_event(&e, now, 13).unwrap();
        assert_eq!(r.cached_input_tokens, 86);
        assert_eq!(r.cost, "0");
        let mut bad = e.clone();
        bad["data"]["usage"]["input_tokens"] = json!(-1);
        assert!(parse_event(&bad, now, 13).is_err());
        let mut wrong = e;
        wrong["type"] = json!("other");
        assert!(parse_event(&wrong, now, 13).is_err());
    }

    #[test]
    fn local_needs_every_attempt_in_house() {
        let local = |v: Value| all_local(&v);
        assert_eq!(local(json!([])), Some(true));
        assert_eq!(local(json!([{"local": true}, {"local": true}])), Some(true));
        // A failed attempt received the prompt too.
        assert_eq!(
            local(json!([{"local": true}, {"local": false}])),
            Some(false)
        );
        assert_eq!(local(json!([{"local": false}, {}])), None);
        assert_eq!(local(json!([{"deployment_id": "dep_x"}])), None);
    }
}
