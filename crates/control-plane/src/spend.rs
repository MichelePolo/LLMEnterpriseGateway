//! Spend of budgets from the ledger (ADR-0024): what the nodes download as their baseline
//! (`GET /distribution/v1/spend`) and what the console shows next to each budget.
//!
//! The amount of a budget sums the cost of the events with `occurred_at` in
//! `[period start, cutoff)`: the hourly aggregates for the whole hours, the raw events for
//! the last partial hour. `cutoff` lags a minute behind the clock so that the events a
//! node has not delivered yet are counted by the node and never twice.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use lgw_config::{BudgetPeriod, LimitLevel, money};
use serde_json::json;
use sqlx::{AssertSqlSafe, PgConnection, Row};
use time::{Duration, OffsetDateTime};

use crate::error::ApiResult;
use crate::http::ts;
use crate::state::AppState;

/// How far behind the clock the ledger is trusted.
pub const LAG: Duration = Duration::seconds(60);

/// End (excluded) of the time the baseline covers: `now - LAG`, aligned down to 10 s, the
/// bucket size of the nodes.
pub fn cutoff(now: OffsetDateTime) -> OffsetDateTime {
    let t = (now - LAG).unix_timestamp();
    OffsetDateTime::from_unix_timestamp(t - t.rem_euclid(10)).unwrap_or(now)
}

/// One budget to measure.
#[derive(Debug, Clone)]
pub struct Target {
    pub level: LimitLevel,
    pub id: String,
    pub organization_id: String,
    pub period: BudgetPeriod,
    pub currency: String,
}

pub fn level_str(level: LimitLevel) -> &'static str {
    match level {
        LimitLevel::Organization => "organization",
        LimitLevel::Project => "project",
        LimitLevel::Key => "key",
    }
}

pub fn period_str(period: BudgetPeriod) -> &'static str {
    match period {
        BudgetPeriod::Day => "day",
        BudgetPeriod::Week => "week",
        BudgetPeriod::Month => "month",
    }
}

fn column(level: LimitLevel) -> &'static str {
    match level {
        LimitLevel::Organization => "organization_id",
        LimitLevel::Project => "project_id",
        LimitLevel::Key => "api_key_id",
    }
}

fn hour_floor(t: OffsetDateTime) -> OffsetDateTime {
    let s = t.unix_timestamp();
    OffsetDateTime::from_unix_timestamp(s - s.rem_euclid(3600)).unwrap_or(t)
}

/// Spend of each target in its period current at `now`, up to `cutoff`, in the scale of
/// [`money`]. One pair of queries per level and period, whatever the number of targets.
pub async fn measure(
    conn: &mut PgConnection,
    targets: &[Target],
    now: OffsetDateTime,
    cutoff: OffsetDateTime,
) -> ApiResult<Vec<money::Amount>> {
    let mut groups: HashMap<(LimitLevel, BudgetPeriod), Vec<usize>> = HashMap::new();
    for (i, t) in targets.iter().enumerate() {
        groups.entry((t.level, t.period)).or_default().push(i);
    }
    let mut out = vec![0; targets.len()];
    for ((level, period), idx) in groups {
        let start = period.start(now);
        if start >= cutoff {
            continue;
        }
        let split = hour_floor(cutoff).max(start);
        let ids: Vec<&str> = idx.iter().map(|&i| targets[i].id.as_str()).collect();
        let orgs: Vec<&str> = idx
            .iter()
            .map(|&i| targets[i].organization_id.as_str())
            .collect();
        let col = column(level);
        // `col` comes from a fixed list above, never from the request.
        let hourly = format!(
            "SELECT {col} AS id, currency, sum(cost)::text AS cost FROM usage_hourly
             WHERE {col} = ANY($1) AND bucket >= $2 AND bucket < $3 GROUP BY 1, 2"
        );
        let raw = format!(
            "SELECT {col} AS id, currency, sum(cost)::text AS cost FROM usage_events
             WHERE organization_id = ANY($4) AND {col} = ANY($1)
               AND occurred_at >= $2 AND occurred_at < $3 AND cost IS NOT NULL
             GROUP BY 1, 2"
        );
        let mut sums: HashMap<(String, String), money::Amount> = HashMap::new();
        for (sql, from, to) in [(hourly, start, split), (raw, split, cutoff)] {
            if from >= to {
                continue;
            }
            let rows = sqlx::query(AssertSqlSafe(sql))
                .bind(&ids)
                .bind(from)
                .bind(to)
                .bind(&orgs)
                .fetch_all(&mut *conn)
                .await?;
            for r in rows {
                let cost: Option<String> = r.try_get("cost")?;
                let amount = cost.as_deref().and_then(money::parse).unwrap_or(0);
                *sums
                    .entry((r.try_get("id")?, r.try_get("currency")?))
                    .or_default() += amount;
            }
        }
        for i in idx {
            let t = &targets[i];
            out[i] = sums
                .get(&(t.id.clone(), t.currency.clone()))
                .copied()
                .unwrap_or(0);
        }
    }
    Ok(out)
}

/// Budgets of every active organization, as the compiler writes them in the snapshot.
pub async fn all_targets(conn: &mut PgConnection) -> ApiResult<Vec<Target>> {
    let rows = sqlx::query(
        "SELECT l.level, l.target_id, l.organization_id, l.budget->>'period' AS period,
                COALESCE(o.settings->>'currency', 'USD') AS currency
         FROM limit_sets l JOIN organizations o ON o.id = l.organization_id
         WHERE l.budget IS NOT NULL AND o.status = 'active'
         ORDER BY l.organization_id, l.level, l.target_id",
    )
    .fetch_all(conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let (Some(level), Some(period)) = (
            parse_level(&r.try_get::<String, _>("level")?),
            parse_period(
                &r.try_get::<Option<String>, _>("period")?
                    .unwrap_or_default(),
            ),
        ) else {
            continue;
        };
        out.push(Target {
            level,
            id: r.try_get("target_id")?,
            organization_id: r.try_get("organization_id")?,
            period,
            currency: r.try_get("currency")?,
        });
    }
    Ok(out)
}

pub fn parse_level(s: &str) -> Option<LimitLevel> {
    match s {
        "organization" => Some(LimitLevel::Organization),
        "project" => Some(LimitLevel::Project),
        "key" => Some(LimitLevel::Key),
        _ => None,
    }
}

pub fn parse_period(s: &str) -> Option<BudgetPeriod> {
    match s {
        "day" => Some(BudgetPeriod::Day),
        "week" => Some(BudgetPeriod::Week),
        "month" => Some(BudgetPeriod::Month),
        _ => None,
    }
}

/// `GET /distribution/v1/spend`.
pub async fn baseline(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    crate::distribution::authenticate_node(&state, &headers).await?;
    let now = OffsetDateTime::now_utc();
    let cut = cutoff(now);
    let mut conn = state.pool.acquire().await?;
    let targets = all_targets(&mut conn).await?;
    let amounts = measure(&mut conn, &targets, now, cut).await?;
    let entries: Vec<_> = targets
        .iter()
        .zip(amounts)
        .map(|(t, a)| {
            json!({
                "level": level_str(t.level),
                "id": t.id,
                "period": period_str(t.period),
                "period_start": ts(t.period.start(now)),
                "amount": money::format(a.max(0)),
                "currency": t.currency,
            })
        })
        .collect();
    Ok(Json(json!({"cutoff": ts(cut), "entries": entries})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_lags_and_aligns() {
        let now = OffsetDateTime::from_unix_timestamp(1_797_177_347).unwrap();
        assert_eq!(cutoff(now).unix_timestamp(), 1_797_177_280);
        assert_eq!(hour_floor(now).unix_timestamp() % 3600, 0);
    }
}
