//! Payload store (ADR-0005, ADR-0025): recorded requests and responses from the nodes,
//! encrypted with one data key per organization.
//!
//! Nodes have already sampled and redacted what they send. Here each payload is sealed
//! with the data key of its organization (created on first use, kept sealed with the
//! master key) and stored until its retention ends; a background task deletes what has
//! expired. Metadata stays in clear for listing; the content is only decrypted to answer a
//! payload reader.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

use crate::crypto::{DataKey, Vault};
use crate::distribution::authenticate_node;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const MAX_BATCH: usize = 50;
pub const MAX_BODY: usize = 128 * 1024 * 1024;
const PAYLOAD_TYPE: &str = "lgw.payload.captured";
const PAYLOAD_SCHEMA: &str = include_str!("../../../spec/schemas/events/0.1/payload.schema.json");
/// Rows deleted per statement by the expiry task.
const PURGE_BATCH: i64 = 5000;

fn validator() -> &'static jsonschema::Validator {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    V.get_or_init(|| {
        let schema: Value = serde_json::from_str(PAYLOAD_SCHEMA).expect("embedded schema is JSON");
        jsonschema::validator_for(&schema).expect("embedded schema compiles")
    })
}

/// Associated data of a data key sealed with the master key.
fn key_context(org: &str) -> String {
    format!("datakey:{org}")
}

/// Associated data of a payload sealed with a data key: a ciphertext moved to another
/// row does not decrypt.
pub fn payload_context(org: &str, request_id: &str) -> String {
    format!("payload:{org}:{request_id}")
}

/// The data key of an organization, created on first use.
pub async fn data_key(conn: &mut PgConnection, vault: &Vault, org: &str) -> ApiResult<DataKey> {
    let existing: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT sealed_key FROM organization_data_keys WHERE organization_id = $1",
    )
    .bind(org)
    .fetch_optional(&mut *conn)
    .await?;
    let sealed = match existing {
        Some(s) => s,
        None => {
            let (_, sealed) = DataKey::generate(vault, &key_context(org));
            // Two batches may race to create it: the first one wins, both use it.
            sqlx::query(
                "INSERT INTO organization_data_keys (organization_id, sealed_key) VALUES ($1, $2)
                 ON CONFLICT DO NOTHING",
            )
            .bind(org)
            .bind(&sealed)
            .execute(&mut *conn)
            .await?;
            sqlx::query_scalar(
                "SELECT sealed_key FROM organization_data_keys WHERE organization_id = $1",
            )
            .bind(org)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    DataKey::unseal(vault, &key_context(org), &sealed).map_err(|_| {
        tracing::error!(
            org,
            "organization data key does not decrypt: wrong GATEWAY_MASTER_KEY?"
        );
        ApiError::internal()
    })
}

/// One payload, checked and ready to store.
struct Item {
    event_id: String,
    request_id: String,
    org: String,
    project: String,
    key: String,
    captured_at: OffsetDateTime,
    retention_days: i64,
    model: String,
    dialect: String,
    stream: bool,
    status: String,
    http_status: Option<i32>,
    redacted: bool,
    size_bytes: i64,
    /// `{redactions, request, response}`, the part that is encrypted.
    content: Value,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn parse(e: &Value, now: OffsetDateTime) -> Result<Item, String> {
    if e["type"] != PAYLOAD_TYPE {
        return Err(format!("type must be {PAYLOAD_TYPE}"));
    }
    let errors: Vec<String> = validator()
        .iter_errors(e)
        .take(3)
        .map(|err| format!("{err} at {}", err.instance_path()))
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    let d = &e["data"];
    let mut captured_at = OffsetDateTime::parse(
        e["time"].as_str().unwrap_or_default(),
        &time::format_description::well_known::Rfc3339,
    )
    .map_err(|_| "time is not RFC 3339".to_string())?;
    // A node clock far ahead would keep the payload longer than its policy says.
    if captured_at > now + time::Duration::minutes(5) {
        captured_at = now;
    }
    let size = |b: &Value| b["size_bytes"].as_i64().unwrap_or(0);
    let mut content = json!({"request": d["request"]});
    if !d["response"].is_null() {
        content["response"] = d["response"].clone();
    }
    if let Some(r) = d.get("redactions") {
        content["redactions"] = r.clone();
    }
    Ok(Item {
        event_id: text(&e["id"]),
        request_id: text(&d["request_id"]),
        org: text(&d["tenant"]["organization_id"]),
        project: text(&d["tenant"]["project_id"]),
        key: text(&d["tenant"]["api_key_id"]),
        captured_at,
        retention_days: d["retention_days"].as_i64().unwrap_or(1),
        model: text(&d["model"]),
        dialect: text(&d["dialect"]),
        stream: d["stream"].as_bool().unwrap_or(false),
        status: text(&d["status"]),
        http_status: d["http_status"]
            .as_i64()
            .and_then(|h| i32::try_from(h).ok()),
        redacted: d["redacted"].as_bool().unwrap_or(false),
        size_bytes: size(&d["request"]) + size(&d["response"]),
        content,
    })
}

/// Stores a batch; returns (accepted, duplicates, dropped).
async fn store(
    pool: &PgPool,
    vault: &Vault,
    items: Vec<Item>,
    now: OffsetDateTime,
) -> ApiResult<(usize, usize, usize)> {
    let mut tx = pool.begin().await?;
    let mut keys: HashMap<String, DataKey> = HashMap::new();
    let (mut accepted, mut duplicates, mut dropped) = (0, 0, 0);
    for it in items {
        let tenant_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM api_keys k JOIN organizations o ON o.id = k.organization_id
                            WHERE k.id = $1 AND k.project_id = $2 AND k.organization_id = $3
                              AND o.status = 'active')",
        )
        .bind(&it.key)
        .bind(&it.project)
        .bind(&it.org)
        .fetch_one(&mut *tx)
        .await?;
        let expires_at = it.captured_at + time::Duration::days(it.retention_days);
        if !tenant_ok || expires_at <= now {
            dropped += 1;
            continue;
        }
        if !keys.contains_key(&it.org) {
            let k = data_key(&mut tx, vault, &it.org).await?;
            keys.insert(it.org.clone(), k);
        }
        let key = &keys[&it.org];
        let plain = serde_json::to_vec(&it.content).map_err(|_| ApiError::internal())?;
        let sealed = key.seal(&payload_context(&it.org, &it.request_id), &plain);
        let stored: Option<String> = sqlx::query_scalar(
            "INSERT INTO payloads (request_id, event_id, organization_id, project_id, api_key_id,
                captured_at, expires_at, model, dialect, stream, status, http_status, redacted,
                size_bytes, sealed)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
             ON CONFLICT DO NOTHING RETURNING request_id",
        )
        .bind(&it.request_id)
        .bind(&it.event_id)
        .bind(&it.org)
        .bind(&it.project)
        .bind(&it.key)
        .bind(it.captured_at)
        .bind(expires_at)
        .bind(&it.model)
        .bind(&it.dialect)
        .bind(it.stream)
        .bind(&it.status)
        .bind(it.http_status)
        .bind(it.redacted)
        .bind(it.size_bytes)
        .bind(sealed)
        .fetch_optional(&mut *tx)
        .await?;
        if stored.is_some() {
            accepted += 1;
        } else {
            duplicates += 1;
        }
    }
    tx.commit().await?;
    Ok((accepted, duplicates, dropped))
}

/// `POST /distribution/v1/payloads`.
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
        return Err(ApiError::validation("", "at least one payload"));
    }
    if batch.len() > MAX_BATCH {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "batch_too_large",
            format!("At most {MAX_BATCH} payloads per batch."),
        ));
    }
    let now = OffsetDateTime::now_utc();
    let mut items = Vec::with_capacity(batch.len());
    for (i, e) in batch.iter().enumerate() {
        let item = parse(e, now).map_err(|why| {
            ApiError::unprocessable("event_invalid", format!("Payload {i} is not valid: {why}"))
                .field(format!("/{i}"), why)
        })?;
        items.push(item);
    }
    let (accepted, duplicates, dropped) = store(&state.pool, &state.vault, items, now).await?;
    tracing::debug!(node, accepted, duplicates, dropped, "payloads stored");
    Ok(Json(
        json!({"accepted": accepted, "duplicates": duplicates, "dropped": dropped}),
    ))
}

/// Deletes the expired payloads; returns how many.
pub async fn purge(pool: &PgPool) -> ApiResult<u64> {
    let mut total = 0;
    loop {
        let n = sqlx::query(
            "DELETE FROM payloads WHERE request_id IN (
                SELECT request_id FROM payloads WHERE expires_at <= now() LIMIT $1)",
        )
        .bind(PURGE_BATCH)
        .execute(pool)
        .await?
        .rows_affected();
        total += n;
        if n < PURGE_BATCH as u64 {
            return Ok(total);
        }
    }
}

/// Deletes expired payloads at start and then every ten minutes.
pub async fn run_retention(pool: PgPool) {
    loop {
        match purge(&pool).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(deleted = n, "expired payloads deleted"),
            Err(e) => tracing::error!(error = %e.detail, "payload expiry failed"),
        }
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_parse() {
        let now = OffsetDateTime::now_utc();
        for raw in [
            include_str!("../../../spec/fixtures/events/0.1/payload-chat-redacted.json"),
            include_str!("../../../spec/fixtures/events/0.1/payload-messages-stream.json"),
        ] {
            let e: Value = serde_json::from_str(raw).unwrap();
            let it = parse(&e, now).unwrap();
            assert!(it.size_bytes > 0);
            assert!(it.content["request"]["encoding"].is_string());
        }
        let mut wrong: Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/events/0.1/payload-chat-redacted.json"
        ))
        .unwrap();
        wrong["data"]["redactions"] = json!({"name": 1});
        assert!(parse(&wrong, now).is_err());
    }
}
