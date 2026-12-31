//! Price lists, the event intake of the nodes and `GET /usage`, against a real
//! PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::{Harness, harness};
use serde_json::{Value, json};

struct Setup {
    token: String,
    org: String,
    project: String,
    deployment: String,
}

async fn setup(h: &Harness) -> Setup {
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "admin@example.com"}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let token = r.body["access_token"]["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let org = r.body["organization_id"].as_str().unwrap().to_string();
    let project = r.body["project_id"].as_str().unwrap().to_string();
    // A vendor provider needs no egress rule: Bifrost holds its endpoint.
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers"),
            &token,
            &[],
            Some(json!({"name": "anthropic", "family": "anthropic"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let prv = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers/{prv}/deployments"),
            &token,
            &[],
            Some(json!({"name": "haiku", "upstream_model": "claude-haiku-4-5"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    Setup {
        token,
        org,
        project,
        deployment: r.body["id"].as_str().unwrap().to_string(),
    }
}

fn event(id: &str, s: &Setup, key: &str, time: &str, cost: Option<&str>) -> Value {
    let mut e = json!({
        "specversion": "1.0",
        "id": id,
        "source": "/gateway/test",
        "type": "lgw.usage.recorded",
        "time": time,
        "datacontenttype": "application/json",
        "dataschema": "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/usage.schema.json",
        "subject": format!("req_{id}"),
        "data": {
            "request_id": format!("req_{id}"),
            "config_version": 1,
            "tenant": {"organization_id": s.org, "project_id": s.project, "api_key_id": key},
            "model": "haiku",
            "deployment": {"id": s.deployment, "provider_family": "anthropic", "upstream_model": "claude-haiku-4-5"},
            "dialect": "messages",
            "stream": false,
            "usage": {"input_tokens": 1000, "output_tokens": 500, "source": "provider"},
            "outcome": {"status": "success", "http_status": 200},
            "attempts": [{"deployment_id": s.deployment, "status": "success"}],
            "timing": {"duration_ms": 900}
        }
    });
    if let Some(c) = cost {
        e["data"]["cost"] = json!({"amount": c, "currency": "EUR", "price_list_id": "prl_x"});
    }
    e
}

#[tokio::test]
async fn price_lists_ledger_and_usage() {
    let Some(h) = harness().await else { return };
    let s = setup(&h).await;
    let lists = format!("/admin/v1/organizations/{}/price-lists", s.org);
    let entry = |currency: &str| {
        json!({"name": "Listino 2026", "effective_from": "2026-01-01T00:00:00Z",
               "entries": [{"deployment_id": s.deployment, "currency": currency,
                            "input_per_mtok": "0.8", "output_per_mtok": "4"}]})
    };

    // The organization uses USD until changed; a list in another currency is refused.
    let r = h
        .call("POST", &lists, &s.token, &[], Some(entry("EUR")))
        .await;
    assert_eq!(r.body["code"], "currency_mismatch", "{}", r.body);
    let org_path = format!("/admin/v1/organizations/{}", s.org);
    let etag = h.etag(&org_path, &s.token).await;
    let r = h
        .call(
            "PATCH",
            &org_path,
            &s.token,
            &[("if-match", &etag)],
            Some(json!({"settings": {"currency": "EUR"}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["settings"]["currency"], "EUR");
    let bad = json!({"name": "x", "effective_from": "2026-01-01T00:00:00Z",
                     "entries": [{"deployment_id": s.deployment, "currency": "EUR", "input_per_mtok": "1,5"}]});
    let r = h.call("POST", &lists, &s.token, &[], Some(bad)).await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = h
        .call("POST", &lists, &s.token, &[], Some(entry("EUR")))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let list_id = r.body["id"].as_str().unwrap().to_string();
    let r = h.call("GET", &lists, &s.token, &[], None).await;
    assert_eq!(r.body["data"][0]["id"], list_id.as_str());
    // Once a list uses it, the currency is fixed.
    let etag = h.etag(&org_path, &s.token).await;
    let r = h
        .call(
            "PATCH",
            &org_path,
            &s.token,
            &[("if-match", &etag)],
            Some(json!({"settings": {"currency": "USD"}})),
        )
        .await;
    assert_eq!(r.body["code"], "currency_in_use", "{}", r.body);

    let snap = h.settled().await;
    let now = time::OffsetDateTime::now_utc();
    let price = snap
        .price_at(&s.deployment, now)
        .expect("price in the snapshot");
    assert_eq!(
        (price.currency.as_str(), price.price_list_id.as_str()),
        ("EUR", list_id.as_str())
    );

    // A node hands events over; duplicates are ignored, invalid batches refused whole.
    let keys = format!(
        "/admin/v1/organizations/{}/projects/{}/keys",
        s.org, s.project
    );
    let r = h
        .call("POST", &keys, &s.token, &[], Some(json!({"name": "app"})))
        .await;
    let key_id = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &s.token,
            &[],
            Some(json!({"name": "n1"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let node = r.body["token"].as_str().unwrap().to_string();
    let t = |h: u8| format!("2026-12-10T{h:02}:15:00Z");
    // evt_2 was answered in translated mode (schema 0.1.2).
    let mut translated = event("evt_2", &s, &key_id, &t(9), Some("0.0028"));
    translated["data"]["translated"] = json!(true);
    let batch = json!([
        event("evt_1", &s, &key_id, &t(9), Some("0.0028")),
        translated,
        event("evt_3", &s, &key_id, &t(14), None),
    ]);
    let r = h
        .call(
            "POST",
            "/distribution/v1/events",
            "",
            &[],
            Some(batch.clone()),
        )
        .await;
    assert_eq!(r.status, 401);
    let r = h
        .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({"accepted": 3, "duplicates": 0}));
    let again = json!([event("evt_1", &s, &key_id, &t(9), Some("0.0028"))]);
    let r = h
        .call("POST", "/distribution/v1/events", &node, &[], Some(again))
        .await;
    assert_eq!(r.body, json!({"accepted": 0, "duplicates": 1}));
    let mut invalid = event("evt_4", &s, &key_id, &t(10), None);
    invalid["data"]["usage"]["output_tokens"] = json!("many");
    let r = h
        .call(
            "POST",
            "/distribution/v1/events",
            &node,
            &[],
            Some(json!([invalid])),
        )
        .await;
    assert_eq!(r.body["code"], "event_invalid", "{}", r.body);

    // Daily totals by model, then hourly buckets.
    let usage = |q: &str| {
        format!(
            "/admin/v1/usage?organization_id={}&from=2026-12-10T00:00:00Z&to=2026-12-11T00:00:00Z{q}",
            s.org
        )
    };
    let r = h
        .call("GET", &usage("&group_by=model"), &s.token, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let b = &r.body["buckets"];
    assert_eq!(b.as_array().unwrap().len(), 1, "{}", r.body);
    assert_eq!(b[0]["group"], json!({"model": "haiku"}));
    assert_eq!(b[0]["requests"], 3);
    assert_eq!(b[0]["translated_requests"], 1);
    assert_eq!(b[0]["output_tokens"], 1500);
    assert_eq!(b[0]["cost"], json!({"amount": "0.0056", "currency": "EUR"}));
    let r = h
        .call("GET", &usage("&granularity=hour"), &s.token, &[], None)
        .await;
    let hours: Vec<&str> = r.body["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["start"].as_str().unwrap())
        .collect();
    assert_eq!(hours, ["2026-12-10T09:00:00Z", "2026-12-10T14:00:00Z"]);
    let translated: Vec<i64> = r.body["buckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["translated_requests"].as_i64().unwrap())
        .collect();
    assert_eq!(translated, [1, 0]);
    let r = h
        .call(
            "GET",
            &usage("&granularity=total"),
            &s.token,
            &[("accept", "text/csv")],
            None,
        )
        .await;
    let csv = String::from_utf8(r.raw.to_vec()).unwrap();
    assert!(
        csv.starts_with("start,end,requests,errors,translated_requests"),
        "{csv}"
    );
    assert!(csv.contains(",0.0056,EUR,false"), "{csv}");
    let wide = format!(
        "/admin/v1/usage?organization_id={}&from=2026-12-01T00:00:00Z&to=2027-02-01T00:00:00Z&granularity=hour",
        s.org
    );
    let r = h.call("GET", &wide, &s.token, &[], None).await;
    assert_eq!(r.body["code"], "range_too_large");

    // The key shows when it was last used.
    let r = h
        .call("GET", &format!("{keys}/{key_id}"), &s.token, &[], None)
        .await;
    assert_eq!(r.body["last_used_at"], "2026-12-10T14:15:00Z", "{}", r.body);

    // Admin of another organization: naming it next to this project reads nothing.
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &s.token,
            &[],
            Some(json!({"name": "Other"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let other = r.body["id"].as_str().unwrap();
    let r = h
        .call(
            "GET",
            &format!(
                "/admin/v1/usage?organization_id={other}&project_id={}&from=2026-12-10T00:00:00Z&to=2026-12-11T00:00:00Z",
                s.project
            ),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
}

/// Noon of the 11th, `back` months before the current one.
fn months_ago(now: time::OffsetDateTime, back: i32) -> time::OffsetDateTime {
    let index = now.year() * 12 + i32::from(u8::from(now.month())) - 1 - back;
    let month = time::Month::try_from(u8::try_from(index.rem_euclid(12) + 1).unwrap()).unwrap();
    time::Date::from_calendar_date(index.div_euclid(12), month, 11)
        .unwrap()
        .with_hms(12, 0, 0)
        .unwrap()
        .assume_utc()
}

#[tokio::test]
async fn the_ledger_keeps_the_months_the_installation_chooses() {
    let Some(h) = harness().await else { return };
    let s = setup(&h).await;
    let keys = format!(
        "/admin/v1/organizations/{}/projects/{}/keys",
        s.org, s.project
    );
    let r = h
        .call("POST", &keys, &s.token, &[], Some(json!({"name": "app"})))
        .await;
    let key_id = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &s.token,
            &[],
            Some(json!({"name": "n1"})),
        )
        .await;
    let node = r.body["token"].as_str().unwrap().to_string();
    let now = time::OffsetDateTime::now_utc();
    let rfc = |t: time::OffsetDateTime| {
        t.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let ingest = |batch: Value| {
        let (h, node) = (&h, node.clone());
        async move {
            let r = h
                .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
                .await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
    };
    let (recent, old) = (months_ago(now, 1), months_ago(now, 4));
    ingest(json!([
        event("evt_recent", &s, &key_id, &rfc(recent), Some("0.01")),
        event("evt_old", &s, &key_id, &rfc(old), Some("0.02")),
    ]))
    .await;
    let count = |sql: &'static str, at: time::OffsetDateTime| {
        let pool = h.state.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(at)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let events = "SELECT count(*) FROM usage_events WHERE occurred_at = $1";
    let hourly =
        "SELECT count(*) FROM usage_hourly WHERE bucket = date_trunc('hour', $1::timestamptz)";
    let daily =
        "SELECT count(*) FROM usage_daily WHERE bucket = date_trunc('day', $1::timestamptz)";

    // 13 months by default: both months stay.
    lgw_control_plane::ledger::retention(&h.state, now)
        .await
        .unwrap();
    assert_eq!(count(events, old).await, 1);

    // The installation keeps between 2 and 120 months.
    let etag = h.etag("/admin/v1/installation/settings", &s.token).await;
    let put = |months: u16, etag: String| {
        let h = &h;
        let token = s.token.clone();
        async move {
            h.call(
                "PUT",
                "/admin/v1/installation/settings",
                &token,
                &[("if-match", &etag)],
                Some(json!({"ledger_retention_months": months})),
            )
            .await
        }
    };
    let r = put(1, etag.clone()).await;
    assert_eq!(r.body["code"], "validation_failed", "{}", r.body);
    assert_eq!(r.body["errors"][0]["pointer"], "/ledger_retention_months");
    let r = put(2, etag).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["ledger_retention_months"], 2);
    assert_eq!(h.state.retention.months(), 2);

    // With 2, the month of four months ago leaves whole, events and hourly aggregates;
    // its daily aggregates stay.
    lgw_control_plane::ledger::retention(&h.state, now)
        .await
        .unwrap();
    assert_eq!(count(events, old).await, 0);
    assert_eq!(count(hourly, old).await, 0);
    assert_eq!(count(daily, old).await, 1);
    assert_eq!(count(events, recent).await, 1);
    assert_eq!(count(hourly, recent).await, 1);

    // An event older than the retention, from a node clock far off, is kept at the time
    // it arrived instead of reopening a month already dropped.
    ingest(json!([event(
        "evt_late",
        &s,
        &key_id,
        &rfc(months_ago(now, 5)),
        Some("0.03")
    )]))
    .await;
    let at: time::OffsetDateTime =
        sqlx::query_scalar("SELECT occurred_at FROM usage_events WHERE event_id = 'evt_late'")
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
    assert!(at > now - time::Duration::minutes(5), "{at}");
}

/// `GET /usage/receipts`: one receipt per event, newest first, with the fields of usage
/// event 0.1.4 when the event has them; filters, pages and the 31-day window.
#[tokio::test]
async fn receipts_come_from_the_ledger() {
    let Some(h) = harness().await else { return };
    let s = setup(&h).await;
    let keys = format!(
        "/admin/v1/organizations/{}/projects/{}/keys",
        s.org, s.project
    );
    let mut key = Vec::new();
    for name in ["app", "batch"] {
        let r = h
            .call("POST", &keys, &s.token, &[], Some(json!({"name": name})))
            .await;
        key.push(r.body["id"].as_str().unwrap().to_string());
    }
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &s.token,
            &[],
            Some(json!({"name": "n1"})),
        )
        .await;
    let node = r.body["token"].as_str().unwrap().to_string();
    let t = |h: u8| format!("2026-12-10T{h:02}:15:00Z");
    let dep = s.deployment.as_str();

    // In house, strict, with a warning.
    let mut in_house = event("evt_r1", &s, &key[0], &t(9), None);
    in_house["data"]["attempts"] =
        json!([{"deployment_id": dep, "status": "success", "local": true}]);
    in_house["data"]["constraints"] = json!({"local": true, "fallback": true, "mode": "strict"});
    in_house["data"]["warnings"] =
        json!([{"code": "parameter_dropped", "field": "generation.seed"}]);
    // Signed by the node (usage event 0.1.7): the ledger keeps it as it is.
    in_house["data"]["signed_receipt"] = json!("aGVhZGVy.Y2xhaW1z.c2lnbmF0dXJl");
    // A content rule matched and an image was not read (usage event 0.1.8).
    let guardrails = json!({
        "matches": [{"level": "project", "rule": "iban", "action": "flag", "on": "request", "matches": 2}],
        "unread": ["image"]
    });
    in_house["data"]["guardrails"] = guardrails.clone();
    // A failed attempt in house, then a remote one that answered, translated.
    let mut fell_back = event("evt_r2", &s, &key[0], &t(10), None);
    fell_back["data"]["attempts"] = json!([
        {"deployment_id": dep, "status": "error", "error_category": "provider_unavailable", "local": true},
        {"deployment_id": dep, "status": "success", "local": false}
    ]);
    let trace = "1234567890abcdef1234567890abcdef";
    fell_back["data"]["attempts"][0]["trace_id"] = json!(trace);
    fell_back["data"]["translated"] = json!(true);
    // Recorded by a node before usage event 0.1.4: no `local` anywhere.
    let old = event("evt_r3", &s, &key[0], &t(11), None);
    let mut other_key = event("evt_r4", &s, &key[1], &t(12), None);
    other_key["data"]["attempts"] =
        json!([{"deployment_id": dep, "status": "success", "local": true}]);
    let outside = event("evt_r5", &s, &key[0], "2026-12-12T09:00:00Z", None);
    let batch = json!([in_house, fell_back, old, other_key, outside]);
    let r = h
        .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
        .await;
    assert_eq!(
        r.body,
        json!({"accepted": 5, "duplicates": 0}),
        "{}",
        r.body
    );

    let receipts = |q: &str| {
        format!(
            "/admin/v1/usage/receipts?organization_id={}&from=2026-12-10T00:00:00Z&to=2026-12-11T00:00:00Z{q}",
            s.org
        )
    };
    let ids = |body: &Value| -> Vec<String> {
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["request_id"].as_str().unwrap().to_string())
            .collect()
    };
    let r = h.call("GET", &receipts(""), &s.token, &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        ids(&r.body),
        ["req_evt_r4", "req_evt_r3", "req_evt_r2", "req_evt_r1"]
    );
    assert_eq!(r.body["next_cursor"], Value::Null);
    let data = r.body["data"].as_array().unwrap();
    assert_eq!(
        data[3],
        json!({
            "request_id": "req_evt_r1", "recorded_at": "2026-12-10T09:15:00Z",
            "organization_id": s.org, "project_id": s.project, "key_id": key[0],
            "model": "haiku", "dialect": "messages", "stream": false,
            "status": "success", "http_status": 200,
            "attempts": [{"deployment_id": dep, "status": "success", "local": true}],
            "local": true, "translated": false,
            "constraints": {"local": true, "fallback": true, "mode": "strict"},
            "mode": "strict",
            "warnings": [{"code": "parameter_dropped", "field": "generation.seed"}],
            "guardrails": guardrails,
            "config_version": 1,
            "signed_receipt": "aGVhZGVy.Y2xhaW1z.c2lnbmF0dXJl"
        })
    );
    assert!(data[2].get("guardrails").is_none(), "{}", data[2]);
    assert!(data[2].get("signed_receipt").is_none(), "{}", data[2]);
    assert_eq!(
        data[2]["local"], false,
        "the failed attempt in house does not save it"
    );
    assert_eq!(data[2]["translated"], true);
    assert_eq!(data[2]["mode"], "compatible");
    assert_eq!(
        data[2]["attempts"][0]["error_category"],
        "provider_unavailable"
    );
    let before = data[1].as_object().unwrap();
    assert!(!before.contains_key("local"), "{}", data[1]);
    assert!(!before.contains_key("constraints") && !before.contains_key("warnings"));
    assert_eq!(
        data[1]["attempts"],
        json!([{"deployment_id": dep, "status": "success"}])
    );

    let r = h
        .call(
            "GET",
            &receipts("&request_id=req_evt_r2"),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(ids(&r.body), ["req_evt_r2"]);
    assert_eq!(r.body["data"][0]["attempts"][0]["trace_id"], trace);
    assert!(r.body["data"][0]["attempts"][1].get("trace_id").is_none());

    // Filters: local, key; an event before 0.1.4 matches neither value of local.
    let r = h
        .call("GET", &receipts("&local=false"), &s.token, &[], None)
        .await;
    assert_eq!(ids(&r.body), ["req_evt_r2"]);
    let r = h
        .call("GET", &receipts("&local=true"), &s.token, &[], None)
        .await;
    assert_eq!(ids(&r.body), ["req_evt_r4", "req_evt_r1"]);
    let r = h
        .call(
            "GET",
            &receipts(&format!("&key_id={}", key[1])),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(ids(&r.body), ["req_evt_r4"]);
    let r = h
        .call("GET", &receipts("&local=yes"), &s.token, &[], None)
        .await;
    assert_eq!(r.status, 400, "{}", r.body);

    // Pages of one, following the cursor.
    let mut seen = Vec::new();
    let mut cursor = String::new();
    loop {
        let r = h
            .call(
                "GET",
                &receipts(&format!("&limit=1{cursor}")),
                &s.token,
                &[],
                None,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        seen.extend(ids(&r.body));
        match r.body["next_cursor"].as_str() {
            Some(c) => cursor = format!("&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(
        seen,
        ["req_evt_r4", "req_evt_r3", "req_evt_r2", "req_evt_r1"]
    );

    // The window: required, ordered, at most 31 days.
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/usage/receipts?organization_id={}", s.org),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = h
        .call(
            "GET",
            &format!(
                "/admin/v1/usage/receipts?organization_id={}&from=2026-11-01T00:00:00Z&to=2026-12-11T00:00:00Z",
                s.org
            ),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["code"], "range_too_large", "{}", r.body);

    // Another organization's admin reads nothing of this project.
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &s.token,
            &[],
            Some(json!({"name": "Other"})),
        )
        .await;
    let other = r.body["id"].as_str().unwrap();
    let r = h
        .call(
            "GET",
            &format!(
                "/admin/v1/usage/receipts?organization_id={other}&project_id={}&from=2026-12-10T00:00:00Z&to=2026-12-11T00:00:00Z",
                s.project
            ),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
}
