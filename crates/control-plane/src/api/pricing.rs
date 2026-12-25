//! Price lists. A list never changes once saved: a price change is a new list with a
//! later `effective_from`. For each deployment the data plane uses the entry of the most
//! recent list in force at the time of the request, so a list may name only the
//! deployments whose price changes.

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
use time::OffsetDateTime;

use crate::api::orgs::currency_of;
use crate::audit::{self, Change, Event};
use crate::auth::{OrgRole, Principal};
use crate::crypto::new_id;
use crate::error::{ApiError, ApiResult};
use crate::http::{
    PageParams, change_reason, page, parse_body, parse_ts, plain_name, resource, ts,
};
use crate::idempotency;
use crate::state::AppState;

/// One `PriceEntry` of the Admin API. Prices are per million tokens, as decimal strings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PriceEntry {
    pub deployment_id: String,
    pub currency: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_request: Option<String>,
}

impl PriceEntry {
    fn prices(&self) -> [(&'static str, &Option<String>); 5] {
        [
            ("input_per_mtok", &self.input_per_mtok),
            ("cached_input_per_mtok", &self.cached_input_per_mtok),
            ("cache_write_per_mtok", &self.cache_write_per_mtok),
            ("output_per_mtok", &self.output_per_mtok),
            ("per_request", &self.per_request),
        ]
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceListInput {
    name: String,
    effective_from: String,
    entries: Vec<PriceEntry>,
}

/// `^[0-9]+(\.[0-9]{1,10})?$`, at most 14 integer digits (the ledger column).
pub fn valid_decimal(s: &str) -> bool {
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    !int.is_empty()
        && int.len() <= 14
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| (1..=10).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit()))
}

/// True if a price list or a budget of the organization uses its currency.
pub async fn currency_in_use(conn: &mut PgConnection, org_id: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM price_lists WHERE organization_id = $1)
                 OR EXISTS (SELECT 1 FROM limit_sets WHERE organization_id = $1
                            AND budget IS NOT NULL)",
    )
    .bind(org_id)
    .fetch_one(conn)
    .await?)
}

impl PriceListInput {
    async fn validate(&self, conn: &mut PgConnection, org_id: &str) -> ApiResult<OffsetDateTime> {
        if self.name.trim().is_empty() || self.name.len() > 200 {
            return Err(ApiError::validation("/name", "1 to 200 characters"));
        }
        plain_name("/name", &self.name)?;
        let effective_from = parse_ts("/effective_from", &self.effective_from)?;
        if self.entries.is_empty() {
            return Err(ApiError::validation("/entries", "at least one entry"));
        }
        if self.entries.len() > 1000 {
            return Err(ApiError::validation("/entries", "at most 1000 entries"));
        }
        let currency = currency_of(conn, org_id).await?;
        let mut seen = HashSet::new();
        for (i, e) in self.entries.iter().enumerate() {
            if e.currency != currency {
                return Err(ApiError::unprocessable(
                    "currency_mismatch",
                    format!("The organization uses {currency}; every entry must use it."),
                )
                .field(
                    format!("/entries/{i}/currency"),
                    "not the organization currency",
                ));
            }
            for (name, value) in e.prices() {
                if let Some(v) = value
                    && !valid_decimal(v)
                {
                    return Err(ApiError::validation(
                        &format!("/entries/{i}/{name}"),
                        "a non-negative decimal such as 3 or 0.25, at most 10 decimals",
                    ));
                }
            }
            let ok: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM deployments WHERE id = $1 AND organization_id = $2)",
            )
            .bind(&e.deployment_id)
            .bind(org_id)
            .fetch_one(&mut *conn)
            .await?;
            if !ok || !seen.insert(&e.deployment_id) {
                return Err(ApiError::unprocessable(
                    "unknown_deployment",
                    format!(
                        "{} is not a deployment of this organization, or is repeated",
                        e.deployment_id
                    ),
                )
                .field(
                    format!("/entries/{i}/deployment_id"),
                    "unknown or repeated deployment",
                ));
            }
        }
        Ok(effective_from)
    }
}

fn list_json(r: &PgRow) -> ApiResult<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?,
        "organization_id": r.try_get::<String, _>("organization_id")?,
        "name": r.try_get::<String, _>("name")?,
        "effective_from": ts(r.try_get("effective_from")?),
        "entries": r.try_get::<Value, _>("entries")?,
        "created_at": ts(r.try_get("created_at")?),
        "updated_at": ts(r.try_get("updated_at")?),
    }))
}

/// Newest `effective_from` first, then by id.
pub async fn list(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path(org_id): Path<String>,
    Query(p): Query<PageParams>,
) -> ApiResult<Json<Value>> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let limit = p.limit()?;
    // Ids are UUIDv7: creation order. The cursor keeps the simple "after id" form.
    let rows = sqlx::query(
        "SELECT * FROM price_lists WHERE organization_id = $1 AND ($2::text IS NULL OR id < $2)
         ORDER BY id DESC LIMIT $3",
    )
    .bind(&org_id)
    .bind(p.after()?)
    .bind(limit + 1)
    .fetch_all(&state.pool)
    .await?;
    let ids = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let items = rows.iter().map(list_json).collect::<ApiResult<_>>()?;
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
    let fingerprint = format!("POST /organizations/{org_id}/price-lists {body}");
    idempotency::run(&state, &who, &headers, &fingerprint, || async {
        let input: PriceListInput = parse_body(body)?;
        let mut tx = state.pool.begin().await?;
        let effective_from = input.validate(&mut tx, &org_id).await?;
        let id = new_id("prl");
        let currency = currency_of(&mut tx, &org_id).await?;
        let row = sqlx::query(
            "INSERT INTO price_lists (id, organization_id, name, effective_from, currency, entries)
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING *",
        )
        .bind(&id)
        .bind(&org_id)
        .bind(input.name.trim())
        .bind(effective_from)
        .bind(&currency)
        .bind(serde_json::to_value(&input.entries).map_err(|_| ApiError::internal())?)
        .fetch_one(&mut *tx)
        .await?;
        let reason = change_reason(&headers);
        let v = audit::config_change(
            &mut tx,
            &who,
            reason.as_deref(),
            Change::Created,
            Event::new("price_list.created", "price_list")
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
            Some(format!("/admin/v1/organizations/{org_id}/price-lists/{id}")),
            list_json(&row)?,
        ))
    })
    .await
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    who: Principal,
    Path((org_id, list_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    who.require_org(&state, &org_id, OrgRole::Admin).await?;
    let row = sqlx::query("SELECT * FROM price_lists WHERE id = $1 AND organization_id = $2")
        .bind(&list_id)
        .bind(&org_id)
        .fetch_optional(&state.pool)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(resource(
        StatusCode::OK,
        row.try_get("revision")?,
        None,
        None,
        list_json(&row)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        for ok in ["0", "3", "0.25", "15.0000000001", "12345678901234"] {
            assert!(valid_decimal(ok), "{ok}");
        }
        for bad in [
            "",
            ".5",
            "1.",
            "-1",
            "1e3",
            "1.12345678901",
            "123456789012345",
            "1,5",
        ] {
            assert!(!valid_decimal(bad), "{bad}");
        }
    }
}
