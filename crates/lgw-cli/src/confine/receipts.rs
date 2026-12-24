//! The receipts of the key of `lgw confine`, read from the Admin API at the end of the run
//! (docs/spec/lgw.md, "Le ricevute"; ADR-0054). The node hands its usage events to the
//! control plane a few seconds after each request: `lgw` reads the receipts again until
//! two readings in a row give the same list.

use std::collections::BTreeMap;
use std::thread;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::header::ACCEPT;
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use url::Url;

use crate::dir::Secret;
use crate::report::{Code, Failure};

/// The margin before the start of the command, for the clock of the gateway.
pub const MARGIN: Duration = Duration::from_secs(60);
/// Receipts per page: the most the Admin API gives.
const PAGE: &str = "200";
/// How many request ids `confine.not_local` names.
const MAX_IDS: usize = 20;

/// When the readings happen: the first one `first` after the end of the command, then one
/// every `every`, until the list has stayed the same for `stable`.
pub struct Polling {
    pub first: Duration,
    pub every: Duration,
    pub stable: Duration,
}

/// Two equal readings in a row: the node hands its events over within a second or two.
pub const POLLING: Polling = Polling {
    first: Duration::from_secs(5),
    every: Duration::from_secs(5),
    stable: Duration::from_secs(5),
};

/// With `--require-local`: the list stays the same for longer than the node waits between
/// two attempts to deliver (a 30 second timeout, then at most 30 seconds of backoff), so
/// that a receipt late for a moment of trouble does not slip past the proof.
pub const REQUIRE_LOCAL: Polling = Polling {
    first: Duration::from_secs(5),
    every: Duration::from_secs(5),
    stable: Duration::from_secs(65),
};

/// What the receipts of the run say.
#[derive(Debug, PartialEq)]
pub struct Summary {
    pub from: OffsetDateTime,
    /// When the last reading started.
    pub to: OffsetDateTime,
    pub requests: usize,
    /// The request ids of the receipts without `local` true, newest first.
    pub not_local: Vec<String>,
    /// The warning codes of the receipts, with how many times each.
    pub warnings: BTreeMap<String, u64>,
}

/// A time of the contract: UTC, to the second.
pub fn rfc3339(t: OffsetDateTime) -> String {
    t.replace_nanosecond(0)
        .unwrap_or(t)
        .format(&Rfc3339)
        .unwrap_or_default()
}

impl Summary {
    pub fn of(from: OffsetDateTime, to: OffsetDateTime, receipts: &[Value]) -> Summary {
        let mut warnings = BTreeMap::new();
        for code in receipts
            .iter()
            .filter_map(|r| r["warnings"].as_array())
            .flatten()
            .filter_map(|w| w["code"].as_str())
        {
            *warnings.entry(code.to_string()).or_insert(0) += 1;
        }
        Summary {
            from,
            to,
            requests: receipts.len(),
            // An absent `local`, from a node before 0.6.0, does not prove anything.
            not_local: receipts
                .iter()
                .filter(|r| r["local"] != Value::Bool(true))
                .map(|r| r["request_id"].as_str().unwrap_or("?").to_string())
                .collect(),
            warnings,
        }
    }

    pub fn to_json(&self, key_id: &str) -> Value {
        let warnings: Vec<Value> = self
            .warnings
            .iter()
            .map(|(code, count)| json!({ "code": code, "count": count }))
            .collect();
        json!({
            "key_id": key_id,
            "from": rfc3339(self.from),
            "to": rfc3339(self.to),
            "requests": self.requests,
            "not_local": self.not_local.len(),
            "warnings": warnings,
        })
    }

    /// One line for people.
    pub fn text(&self, key_id: &str) -> String {
        let requests = if self.requests == 1 {
            "1 richiesta".to_string()
        } else {
            format!("{} richieste", self.requests)
        };
        let not_local = match self.not_local.len() {
            0 => "tutte locali".to_string(),
            1 => "1 non locale".to_string(),
            n => format!("{n} non locali"),
        };
        let not_local = if self.requests == 0 {
            String::new()
        } else {
            format!(", {not_local}")
        };
        let warnings = if self.warnings.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = self
                .warnings
                .iter()
                .map(|(code, count)| format!("{code} ×{count}"))
                .collect();
            format!("; avvisi: {}", list.join(", "))
        };
        format!("Ricevute della chiave {key_id}: {requests}{not_local}{warnings}.")
    }

    /// `confine.not_local`, when some receipt does not have `local` true.
    pub fn not_local_failure(&self) -> Option<Failure> {
        let n = self.not_local.len();
        if n == 0 {
            return None;
        }
        let message = if n == 1 {
            format!(
                "1 richiesta su {} non risulta rimasta in locale: la sua ricevuta ha local falso, o non lo dice.",
                self.requests
            )
        } else {
            format!(
                "{n} richieste su {} non risultano rimaste in locale: le loro ricevute hanno local falso, o non lo dicono.",
                self.requests
            )
        };
        Some(
            Failure::new(
                Code::ConfineNotLocal,
                message,
                "Guarda le ricevute di quelle richieste, nella console o con GET /usage/receipts: con local falso di solito il routing del gateway ha ripiegato su un provider, e l'applicazione può chiedere che una richiesta resti in casa con il vincolo local di x-gateway-constraints; senza local, il nodo è precedente alla 0.6.0 e va aggiornato.",
            )
            .with_details(json!({
                "request_ids": self.not_local.iter().take(MAX_IDS).collect::<Vec<_>>(),
            })),
        )
    }
}

/// Reads the receipts of one key from the Admin API, with a token.
pub struct Reader {
    client: Client,
    /// The Admin API without `/admin/v1`.
    base: String,
    token: Secret,
    pub key_id: String,
}

impl Reader {
    pub fn new(base: &str, token: Secret, key_id: &str) -> Result<Reader, Failure> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(Policy::none())
            .user_agent(concat!("lgw/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(Failure::internal)?;
        Ok(Reader {
            client,
            base: base.to_string(),
            token,
            key_id: key_id.to_string(),
        })
    }

    fn unavailable(&self, why: String) -> Failure {
        Failure::new(
            Code::ApiUnavailable,
            format!("L'Admin API {} {why}.", self.base),
            "Controlla --admin-url e che il piano di controllo sia in servizio, poi riprova.",
        )
        .with_details(json!({ "url": self.base }))
    }

    /// One page of `GET /usage/receipts` for the key: the receipts and the next cursor.
    fn page(
        &self,
        from: &str,
        cursor: Option<&str>,
        limit: &str,
    ) -> Result<(Vec<Value>, Option<String>), Failure> {
        let mut url = Url::parse(&format!("{}/admin/v1/usage/receipts", self.base))
            .map_err(Failure::internal)?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("key_id", &self.key_id)
                .append_pair("from", from)
                .append_pair("limit", limit);
            if let Some(cursor) = cursor {
                query.append_pair("cursor", cursor);
            }
        }
        let resp = self
            .client
            .get(url)
            .header(ACCEPT, "application/json")
            .bearer_auth(self.token.expose())
            .send()
            .map_err(|e| self.unavailable(format!("non risponde ({})", e.without_url())))?;
        let status = resp.status().as_u16();
        let text = resp
            .text()
            .map_err(|e| self.unavailable(format!("non risponde ({})", e.without_url())))?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        if (400..500).contains(&status) {
            let remedy = if status == 401 || status == 403 {
                "Il token di --token-file deve valere per l'Admin API di --admin-url e avere almeno il ruolo project_viewer sul progetto della chiave."
            } else {
                "Controlla --admin-url e --key-id."
            };
            return Err(Failure::new(
                Code::ApiRequestRefused,
                format!(
                    "L'Admin API {} rifiuta la lettura delle ricevute ({status}).",
                    self.base
                ),
                remedy,
            )
            .with_details(json!({
                "status": status,
                "problem": body.unwrap_or(Value::String(text)),
            })));
        }
        if !(200..300).contains(&status) {
            return Err(
                self.unavailable(format!("risponde {status} a GET /admin/v1/usage/receipts"))
            );
        }
        let page = body.unwrap_or_default();
        let Some(data) = page["data"].as_array() else {
            return Err(self.unavailable(
                "non risponde come l'Admin API del gateway a GET /admin/v1/usage/receipts".into(),
            ));
        };
        Ok((
            data.clone(),
            page["next_cursor"].as_str().map(str::to_string),
        ))
    }

    /// Before the run: the URL answers like the Admin API and accepts the token.
    pub fn check(&self) -> Result<(), Failure> {
        let from = OffsetDateTime::now_utc() - MARGIN;
        self.page(&rfc3339(from), None, "1").map(|_| ())
    }

    /// Every receipt of the key since `from`, newest first.
    pub fn read(&self, from: OffsetDateTime) -> Result<Vec<Value>, Failure> {
        let from = rfc3339(from);
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let (data, next) = self.page(&from, cursor.as_deref(), PAGE)?;
            all.extend(data);
            match next {
                // A cursor that does not move would loop for ever.
                Some(next) if Some(&next) == cursor.as_ref() => {
                    return Err(self.unavailable("ripete lo stesso cursore".into()));
                }
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
    }

    /// Readings from `polling.first` on, one every `polling.every`, until the list has
    /// stayed the same for `polling.stable`, without failed readings in between. `None`
    /// if that does not happen by `deadline`. An Admin API that does not answer for a
    /// moment is read again, and the stable time starts over; a refusal ends the wait.
    pub fn settle(
        &self,
        from: OffsetDateTime,
        polling: &Polling,
        deadline: Instant,
    ) -> Result<Option<Summary>, Failure> {
        let first = (Instant::now() + polling.first).min(deadline);
        thread::sleep(first.saturating_duration_since(Instant::now()));
        // The list of the last reading, and when a reading first gave it.
        let mut last: Option<(Vec<String>, Instant)> = None;
        loop {
            let at = OffsetDateTime::now_utc();
            let seen = Instant::now();
            let error = match self.read(from) {
                Ok(receipts) => {
                    let ids = ids(&receipts);
                    match &last {
                        Some((same, since)) if *same == ids => {
                            if seen.duration_since(*since) >= polling.stable {
                                return Ok(Some(Summary::of(from, at, &receipts)));
                            }
                        }
                        _ => last = Some((ids, seen)),
                    }
                    None
                }
                // Time without a reading is not time the list stayed the same: during
                // an outage of the control plane the node cannot deliver either.
                Err(f) if f.code == Code::ApiUnavailable => {
                    last = None;
                    Some(f)
                }
                Err(f) => return Err(f),
            };
            if Instant::now() + polling.every > deadline {
                return error.map_or(Ok(None), Err);
            }
            thread::sleep(polling.every);
        }
    }
}

fn ids(receipts: &[Value]) -> Vec<String> {
    receipts
        .iter()
        .map(|r| r["request_id"].as_str().unwrap_or("?").to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Reply, serve};

    const TOKEN: &str = "lgw-test-admin-token";
    const KEY: &str = "key_0123456789abcdef";

    fn reader(port: u16) -> Reader {
        Reader::new(
            &format!("http://127.0.0.1:{port}"),
            Secret::new(TOKEN.into()),
            KEY,
        )
        .unwrap()
    }

    fn receipt(id: &str, local: Option<bool>, warnings: &[&str]) -> Value {
        let mut r = json!({
            "request_id": id,
            "key_id": KEY,
            "warnings": warnings.iter().map(|c| json!({"code": c})).collect::<Vec<_>>(),
        });
        if let Some(local) = local {
            r["local"] = local.into();
        }
        r
    }

    fn page(receipts: &[Value], next: Option<&str>) -> Reply {
        Reply::json(
            200,
            &json!({ "data": receipts, "next_cursor": next }).to_string(),
        )
    }

    fn at(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &Rfc3339).unwrap()
    }

    const FAST: Polling = Polling {
        first: Duration::from_millis(10),
        every: Duration::from_millis(10),
        stable: Duration::from_millis(10),
    };

    #[test]
    fn the_summary_counts_requests_not_local_and_warnings() {
        let receipts = [
            receipt("req_c", Some(false), &["parameter_dropped"]),
            receipt(
                "req_b",
                None,
                &["parameter_dropped", "feature_approximated"],
            ),
            receipt("req_a", Some(true), &[]),
        ];
        let s = Summary::of(
            at("2026-12-28T09:14:02.250Z"),
            at("2026-12-28T09:15:57Z"),
            &receipts,
        );
        assert_eq!(s.requests, 3);
        assert_eq!(
            s.not_local,
            ["req_c", "req_b"],
            "an absent local does not prove anything"
        );
        assert_eq!(
            s.to_json(KEY),
            json!({
                "key_id": KEY,
                "from": "2026-12-28T09:14:02Z",
                "to": "2026-12-28T09:15:57Z",
                "requests": 3,
                "not_local": 2,
                "warnings": [
                    {"code": "feature_approximated", "count": 1},
                    {"code": "parameter_dropped", "count": 2}
                ],
            })
        );
        assert_eq!(
            s.text(KEY),
            format!(
                "Ricevute della chiave {KEY}: 3 richieste, 2 non locali; avvisi: feature_approximated ×1, parameter_dropped ×2."
            )
        );
        let f = s.not_local_failure().unwrap();
        assert_eq!(f.code, Code::ConfineNotLocal);
        assert_eq!(f.details.unwrap()["request_ids"], json!(["req_c", "req_b"]));

        let none = Summary::of(at("2026-12-28T09:14:02Z"), at("2026-12-28T09:15:57Z"), &[]);
        assert_eq!(none.not_local_failure(), None);
        assert_eq!(
            none.text(KEY),
            format!("Ricevute della chiave {KEY}: 0 richieste.")
        );
    }

    #[test]
    fn not_local_names_at_most_twenty_requests() {
        let receipts: Vec<Value> = (0..25)
            .map(|i| receipt(&format!("req_{i:02}"), Some(false), &[]))
            .collect();
        let s = Summary::of(
            OffsetDateTime::now_utc(),
            OffsetDateTime::now_utc(),
            &receipts,
        );
        let f = s.not_local_failure().unwrap();
        assert!(f.message.starts_with("25 richieste su 25"), "{}", f.message);
        assert_eq!(
            f.details.unwrap()["request_ids"].as_array().unwrap().len(),
            20
        );
    }

    #[test]
    fn a_reading_follows_the_pages_with_the_key_and_the_token() {
        let (port, seen) = serve(vec![
            page(&[receipt("req_b", Some(true), &[])], Some("c1")),
            page(&[receipt("req_a", Some(true), &[])], None),
        ]);
        let from = at("2026-12-28T09:14:02.900Z");
        let receipts = reader(port).read(from).unwrap();
        assert_eq!(ids(&receipts), ["req_b", "req_a"]);
        let first = seen.recv().unwrap();
        assert_eq!(
            first.request_line,
            format!(
                "GET /admin/v1/usage/receipts?key_id={KEY}&from=2026-12-28T09%3A14%3A02Z&limit=200 HTTP/1.1"
            )
        );
        assert_eq!(
            first.header("authorization"),
            Some(format!("Bearer {TOKEN}").as_str())
        );
        assert!(seen.recv().unwrap().request_line.contains("&cursor=c1 "));
    }

    #[test]
    fn a_cursor_that_does_not_move_ends_the_reading() {
        let (port, _) = serve(vec![page(&[], Some("c1")), page(&[], Some("c1"))]);
        let f = reader(port).read(OffsetDateTime::now_utc()).unwrap_err();
        assert_eq!(f.code, Code::ApiUnavailable);
    }

    #[test]
    fn the_receipts_settle_when_two_readings_agree() {
        let a = receipt("req_a", Some(true), &[]);
        let b = receipt("req_b", Some(false), &[]);
        let (port, seen) = serve(vec![
            page(std::slice::from_ref(&a), None),
            Reply::status(502),
            page(&[b.clone(), a.clone()], None),
            page(&[b, a], None),
        ]);
        let deadline = Instant::now() + Duration::from_secs(10);
        let s = reader(port)
            .settle(OffsetDateTime::now_utc(), &FAST, deadline)
            .unwrap()
            .expect("settled");
        assert_eq!(s.requests, 2);
        assert_eq!(s.not_local, ["req_b"]);
        assert_eq!(seen.try_iter().count(), 4, "a 502 is read again");
    }

    #[test]
    fn a_list_must_stay_the_same_for_the_whole_stable_time() {
        let a = receipt("req_a", Some(true), &[]);
        let replies = (0..100)
            .map(|_| page(std::slice::from_ref(&a), None))
            .collect();
        let (port, seen) = serve(replies);
        let slow = Polling {
            stable: Duration::from_millis(100),
            ..FAST
        };
        let started = Instant::now();
        let s = reader(port)
            .settle(
                OffsetDateTime::now_utc(),
                &slow,
                Instant::now() + Duration::from_secs(10),
            )
            .unwrap()
            .expect("settled");
        assert_eq!(s.requests, 1);
        assert!(started.elapsed() >= Duration::from_millis(110));
        assert!(seen.try_iter().count() > 2, "more than two readings");

        let (port, _) = serve((0..100).map(|_| page(&[], None)).collect());
        let deadline = Instant::now() + Duration::from_millis(60);
        assert_eq!(
            reader(port)
                .settle(OffsetDateTime::now_utc(), &slow, deadline)
                .unwrap(),
            None,
            "not stable long enough before the deadline"
        );
    }

    #[test]
    fn a_failed_reading_starts_the_stable_time_over() {
        let a = receipt("req_a", Some(true), &[]);
        let mut replies = vec![page(std::slice::from_ref(&a), None)];
        replies.extend((0..5).map(|_| Reply::status(503)));
        replies.extend((0..30).map(|_| page(std::slice::from_ref(&a), None)));
        let (port, seen) = serve(replies);
        let polling = Polling {
            stable: Duration::from_millis(30),
            ..FAST
        };
        let s = reader(port)
            .settle(
                OffsetDateTime::now_utc(),
                &polling,
                Instant::now() + Duration::from_secs(10),
            )
            .unwrap()
            .expect("settled");
        assert_eq!(s.requests, 1);
        // The first reading after the outage starts over: at least three more, 10 ms
        // apart, to cover 30 ms.
        assert!(seen.try_iter().count() >= 10);
    }

    #[test]
    fn receipts_that_keep_changing_are_not_ready() {
        let replies = (0..100)
            .map(|i| page(&[receipt(&format!("req_{i}"), Some(true), &[])], None))
            .collect();
        let (port, _) = serve(replies);
        let deadline = Instant::now() + Duration::from_millis(200);
        let settled = reader(port)
            .settle(OffsetDateTime::now_utc(), &FAST, deadline)
            .unwrap();
        assert_eq!(settled, None);
    }

    #[test]
    fn a_refused_token_ends_the_wait_and_a_dead_api_is_unavailable() {
        let (port, _) = serve(vec![Reply::json(
            401,
            r#"{"type":"about:blank","title":"Unauthorized","status":401}"#,
        )]);
        let f = reader(port)
            .settle(
                OffsetDateTime::now_utc(),
                &FAST,
                Instant::now() + Duration::from_secs(10),
            )
            .unwrap_err();
        assert_eq!(f.code, Code::ApiRequestRefused);
        let details = f.details.unwrap();
        assert_eq!(details["status"], 401);
        assert_eq!(details["problem"]["title"], "Unauthorized");
        assert!(!f.message.contains(TOKEN));

        let (port, _) = serve(vec![Reply::json(200, r#"{"object":"list"}"#)]);
        assert_eq!(
            reader(port).check().unwrap_err().code,
            Code::ApiUnavailable,
            "a page without data is not the Admin API"
        );

        // A port nobody listens on: bound, then released.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let f = reader(port)
            .settle(
                OffsetDateTime::now_utc(),
                &FAST,
                Instant::now() + Duration::from_millis(50),
            )
            .unwrap_err();
        assert_eq!(f.code, Code::ApiUnavailable, "still down at the deadline");
    }
}
