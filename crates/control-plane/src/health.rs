//! Provider health, computed when a provider is read from the attempts the ledger
//! recorded in the last [`WINDOW_SECONDS`] (ADR-0028), and the same computation on each
//! hour of the last day for the uptime bar of the console. No probe, no background task,
//! no OpenTelemetry: the real traffic measures the provider. Never sent to the nodes.

use std::collections::HashMap;

use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;

use crate::error::ApiResult;
use crate::http::{ts, ts_opt};

/// Length of the window the state is computed on.
pub const WINDOW_SECONDS: i64 = 15 * 60;
/// Length of a bucket of the history (UTC hours).
pub const BUCKET_SECONDS: i64 = 3600;
/// Buckets of the history: the current hour and the 23 before it.
pub const BUCKETS: usize = 24;

/// What one attempt says about its provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// The provider answered.
    Success,
    /// The provider does not answer, answers badly, or cannot serve us (key, model).
    Failure,
    /// The provider works but holds us back.
    Limited,
    /// The request or the gateway caused the error: it says nothing about the provider.
    Neutral,
}

/// Class of an attempt from its status and canonical error category. A category this
/// control plane does not know, from a newer node, does not count.
pub fn classify(status: &str, category: Option<&str>) -> Class {
    match (status, category) {
        ("success", _) => Class::Success,
        (
            _,
            Some(
                "provider_error"
                | "provider_overloaded"
                | "timeout"
                | "authentication"
                | "permission"
                | "not_found",
            ),
        ) => Class::Failure,
        (_, Some("rate_limited" | "quota_exceeded")) => Class::Limited,
        _ => Class::Neutral,
    }
}

/// State from the classes of the counted attempts (no `Neutral`), oldest first:
/// `unknown` without attempts; `down` when the last three failed, or when none succeeded
/// and at least three failed; `degraded` with at least one failure in ten attempts, or
/// any limited attempt; `healthy` otherwise.
fn status(counted: &[Class]) -> &'static str {
    use Class::{Failure, Limited, Success};
    let failures = counted.iter().filter(|c| **c == Failure).count();
    if counted.is_empty() {
        "unknown"
    // A limited attempt is counted, so it breaks a run of failures.
    } else if counted.ends_with(&[Failure; 3]) || (!counted.contains(&Success) && failures >= 3) {
        "down"
    // Integers: one failure in ten attempts is degraded, one in eleven is not.
    } else if failures * 10 >= counted.len() || counted.contains(&Limited) {
        "degraded"
    } else {
        "healthy"
    }
}

/// One attempt of the window, as the ledger read it.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub at: OffsetDateTime,
    pub class: Class,
    pub category: Option<String>,
}

/// The state of one provider and the numbers it comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    pub status: &'static str,
    pub attempts: usize,
    pub failures: usize,
    pub limited: usize,
    pub checked_at: Option<OffsetDateTime>,
    pub last_failure_category: Option<String>,
    pub last_success_at: Option<OffsetDateTime>,
}

impl Health {
    /// The current state of the `ProviderHealth` of the Admin API, without the history.
    fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "checked_at": ts_opt(self.checked_at),
            "detail": self.detail(),
            "window_seconds": WINDOW_SECONDS,
            "attempts": self.attempts,
            "failures": self.failures,
            "limited": self.limited,
            "last_failure_category": self.last_failure_category,
            "last_success_at": ts_opt(self.last_success_at),
        })
    }

    /// Summary in English for API clients; the console writes its own from the numbers.
    fn detail(&self) -> String {
        let minutes = WINDOW_SECONDS / 60;
        if self.attempts == 0 {
            return format!("No attempt in the last {minutes} minutes.");
        }
        let mut s = format!(
            "{} attempts in the last {minutes} minutes: {} failed, {} rate limited.",
            self.attempts, self.failures, self.limited
        );
        if let Some(c) = &self.last_failure_category {
            s.push_str(&format!(" Last failure: {c}."));
        }
        s
    }
}

/// Health from the attempts of one provider in the window, oldest first.
pub fn assess(window: &[Attempt]) -> Health {
    let counted: Vec<&Attempt> = window
        .iter()
        .filter(|a| a.class != Class::Neutral)
        .collect();
    let classes: Vec<Class> = counted.iter().map(|a| a.class).collect();
    let last = |class: Class| counted.iter().rev().find(|a| a.class == class);
    Health {
        status: status(&classes),
        attempts: counted.len(),
        failures: classes.iter().filter(|c| **c == Class::Failure).count(),
        limited: classes.iter().filter(|c| **c == Class::Limited).count(),
        checked_at: counted.last().map(|a| a.at),
        last_failure_category: last(Class::Failure).and_then(|a| a.category.clone()),
        last_success_at: last(Class::Success).map(|a| a.at),
    }
}

/// The current state of one provider and its history, hour by hour.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub current: Health,
    pub history_start: OffsetDateTime,
    /// [`BUCKETS`] states, oldest first.
    pub history: Vec<Health>,
}

impl Report {
    /// The `ProviderHealth` of the Admin API.
    pub fn to_json(&self) -> Value {
        let mut v = self.current.to_json();
        let buckets: Vec<Value> = (0_i64..)
            .zip(&self.history)
            .map(|(i, h)| {
                json!({
                    "start": ts(self.history_start + time::Duration::seconds(i * BUCKET_SECONDS)),
                    "status": h.status,
                    "attempts": h.attempts,
                    "failures": h.failures,
                    "limited": h.limited,
                })
            })
            .collect();
        v["history"] = json!({"bucket_seconds": BUCKET_SECONDS, "buckets": buckets});
        v
    }
}

/// Start of the oldest bucket: the UTC hour of `now`, minus the other buckets.
fn history_start(now: OffsetDateTime) -> OffsetDateTime {
    let t = now.unix_timestamp();
    let hour = t - t.rem_euclid(BUCKET_SECONDS);
    OffsetDateTime::from_unix_timestamp(hour - (BUCKETS as i64 - 1) * BUCKET_SECONDS)
        .expect("a time near now")
}

/// State and history at `now` from the attempts of one provider, oldest first, none
/// older than the history. Every slice is cut from the same sorted list; an attempt from
/// a node whose clock runs ahead lands in the current hour.
pub fn report(attempts: &[Attempt], now: OffsetDateTime) -> Report {
    let since = |t: OffsetDateTime| attempts.partition_point(|a| a.at < t);
    let window_start = now - time::Duration::seconds(WINDOW_SECONDS);
    let current = &attempts[attempts.partition_point(|a| a.at <= window_start)..];
    let start = history_start(now);
    let edge = |i: usize| start + time::Duration::seconds(i as i64 * BUCKET_SECONDS);
    let history = (0..BUCKETS)
        .map(|i| {
            let to = if i + 1 == BUCKETS {
                attempts.len()
            } else {
                since(edge(i + 1))
            };
            assess(&attempts[since(edge(i))..to])
        })
        .collect();
    Report {
        current: assess(current),
        history_start: start,
        history,
    }
}

/// Health of the providers of an organization at one moment.
pub struct Reports {
    now: OffsetDateTime,
    by_provider: HashMap<String, Report>,
}

impl Reports {
    /// The `ProviderHealth` of a provider: `unknown` everywhere without attempts.
    pub fn json(&self, provider_id: &str) -> Value {
        match self.by_provider.get(provider_id) {
            Some(r) => r.to_json(),
            None => report(&[], self.now).to_json(),
        }
    }
}

/// Health of the providers of an organization (of one, with `provider_id`) at `now`,
/// from the attempts of the history ([`BUCKETS`] hours), which covers the window too.
///
/// An attempt has no time of its own: it takes the time of its event, and within an
/// event the order of the list. Attempts of deleted deployments are lost with them.
pub async fn for_org(
    pool: &PgPool,
    org_id: &str,
    provider_id: Option<&str>,
    now: OffsetDateTime,
) -> ApiResult<Reports> {
    let rows = sqlx::query(
        "SELECT d.provider_id, e.occurred_at, a.item->>'status' AS status,
                a.item->>'error_category' AS category
           FROM usage_events e
           CROSS JOIN LATERAL jsonb_array_elements(e.attempt_details) WITH ORDINALITY AS a(item, n)
           JOIN deployments d ON d.id = a.item->>'deployment_id' AND d.organization_id = e.organization_id
          WHERE e.organization_id = $1
            AND e.occurred_at >= $2
            AND e.attempt_details IS NOT NULL
            AND ($3::text IS NULL OR d.provider_id = $3)
          ORDER BY e.occurred_at, e.event_id, a.n",
    )
    .bind(org_id)
    .bind(history_start(now))
    .bind(provider_id)
    .fetch_all(pool)
    .await?;
    let mut by_provider: HashMap<String, Vec<Attempt>> = HashMap::new();
    for r in rows {
        let status: Option<String> = r.try_get("status")?;
        let category: Option<String> = r.try_get("category")?;
        by_provider
            .entry(r.try_get("provider_id")?)
            .or_default()
            .push(Attempt {
                at: r.try_get("occurred_at")?,
                class: classify(status.as_deref().unwrap_or_default(), category.as_deref()),
                category,
            });
    }
    Ok(Reports {
        now,
        by_provider: by_provider
            .into_iter()
            .map(|(id, attempts)| (id, report(&attempts, now)))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Class::{Failure as F, Limited as L, Neutral as N, Success as S};

    fn st(classes: &[Class]) -> &'static str {
        status(classes)
    }

    #[test]
    fn categories_fall_in_the_classes_of_the_adr() {
        assert_eq!(classify("success", None), S);
        for c in [
            "provider_error",
            "provider_overloaded",
            "timeout",
            "authentication",
            "permission",
            "not_found",
        ] {
            assert_eq!(classify("error", Some(c)), F, "{c}");
        }
        for c in ["rate_limited", "quota_exceeded"] {
            assert_eq!(classify("error", Some(c)), L, "{c}");
        }
        for c in [
            "invalid_request",
            "unsupported_feature",
            "context_exceeded",
            "content_filter",
            "internal",
            "from_the_future",
        ] {
            assert_eq!(classify("error", Some(c)), N, "{c}");
        }
        assert_eq!(classify("error", None), N);
    }

    #[test]
    fn no_counted_attempt_is_unknown() {
        assert_eq!(st(&[]), "unknown");
    }

    #[test]
    fn three_failures_in_a_row_are_down_even_after_successes() {
        assert_eq!(st(&[S, S, S, S, F, F, F]), "down");
        assert_eq!(st(&[F, F]), "degraded");
        assert_eq!(st(&[F, F, F]), "down");
    }

    #[test]
    fn no_success_and_three_failures_is_down_even_if_not_in_a_row() {
        assert_eq!(st(&[F, L, F, L, F]), "down");
        assert_eq!(st(&[F, L, F, S, F]), "degraded");
    }

    #[test]
    fn one_failure_in_ten_or_any_limit_is_degraded() {
        let mut ten = vec![S; 9];
        ten.push(F);
        assert_eq!(st(&ten), "degraded");
        let mut eleven = vec![S; 10];
        eleven.insert(0, F);
        assert_eq!(st(&eleven), "healthy");
        assert_eq!(st(&[S, S, L, S]), "degraded");
        assert_eq!(st(&[S, S, S]), "healthy");
    }

    #[test]
    fn the_numbers_skip_neutral_attempts() {
        let t = |m: i64| OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(m);
        let a = |m, class, cat: Option<&str>| Attempt {
            at: t(m),
            class,
            category: cat.map(str::to_string),
        };
        let h = assess(&[
            a(1, F, Some("timeout")),
            a(2, S, None),
            a(3, L, Some("rate_limited")),
            a(4, N, Some("invalid_request")),
        ]);
        assert_eq!((h.attempts, h.failures, h.limited), (3, 1, 1));
        assert_eq!(h.checked_at, Some(t(3)));
        assert_eq!(h.last_failure_category.as_deref(), Some("timeout"));
        assert_eq!(h.last_success_at, Some(t(2)));
        assert_eq!(assess(&[]).to_json()["checked_at"], Value::Null);
    }

    #[test]
    fn the_history_cuts_the_day_in_utc_hours() {
        // 1_800_000_000 is a whole UTC hour (08:00): 40 minutes past it, the history
        // starts at 09:00 of the day before.
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000 + 40 * 60).unwrap();
        let at = |min_ago: i64, class| Attempt {
            at: now - time::Duration::minutes(min_ago),
            class,
            category: None,
        };
        let attempts = [
            at(24 * 60, F),      // before the history: out
            at(23 * 60 + 39, F), // first bucket
            at(90, F),           // 07:10, the hour before the current one
            at(50, F),           // 07:50
            at(30, S),           // 08:10, current hour, outside the window
            at(10, F),           // 08:30, in the window
            at(-5, S),           // a node clock ahead: current hour
        ];
        let r = report(&attempts[1..], now);
        assert_eq!(r.history.len(), BUCKETS);
        assert_eq!(r.history_start, now - time::Duration::minutes(23 * 60 + 40));
        let counts: Vec<usize> = r.history.iter().map(|h| h.attempts).collect();
        assert_eq!((counts[0], counts[22], counts[23]), (1, 2, 3), "{counts:?}");
        assert_eq!(counts.iter().sum::<usize>(), 6);
        assert_eq!(
            (
                r.history[22].status,
                r.history[23].status,
                r.history[1].status
            ),
            ("degraded", "degraded", "unknown")
        );
        assert_eq!((r.current.attempts, r.current.failures), (2, 1));
        let v = r.to_json();
        assert_eq!(v["history"]["buckets"].as_array().unwrap().len(), 24);
        assert_eq!(v["history"]["bucket_seconds"], 3600);
        assert_eq!(v["history"]["buckets"][23]["attempts"], 3);
    }
}
