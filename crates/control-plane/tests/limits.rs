//! Budgets and rate limits on the three levels, their effective settings, the preview and
//! the spend baseline of the nodes, against a real PostgreSQL. Runs only with
//! `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::harness;
use lgw_config::{BudgetPeriod, LimitLevel, LoggingMode};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

fn event(id: &str, tenant: (&str, &str, &str), time: &str, cost: &str) -> Value {
    json!({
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
            "tenant": {"organization_id": tenant.0, "project_id": tenant.1, "api_key_id": tenant.2},
            "model": "chat",
            "dialect": "chat_completions",
            "stream": false,
            "usage": {"input_tokens": 10, "output_tokens": 5, "source": "provider"},
            "cost": {"amount": cost, "currency": "USD", "price_list_id": "prl_x"},
            "outcome": {"status": "success", "http_status": 200},
            "attempts": [],
            "timing": {"duration_ms": 10}
        }
    })
}

#[tokio::test]
async fn limits_effective_settings_and_spend() {
    let Some(h) = harness().await else { return };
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
    let base = format!("/admin/v1/organizations/{org}");
    let prj = format!("{base}/projects/{project}");
    let r = h
        .call(
            "POST",
            &format!("{prj}/keys"),
            &token,
            &[],
            Some(json!({"name": "app"})),
        )
        .await;
    let key = r.body["id"].as_str().unwrap().to_string();
    let key_path = format!("{prj}/keys/{key}");

    // Never set: empty limits with ETag "0"; a write needs If-Match.
    let r = h
        .call("GET", &format!("{base}/limits"), &token, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({"budget": null, "rate_limits": []}));
    let org_limits = json!({
        "budget": {"amount": {"amount": "10", "currency": "USD"}, "period": "month"},
        "rate_limits": [{"metric": "requests", "limit": 60, "window_seconds": 60}]
    });
    let r = h
        .call(
            "PUT",
            &format!("{base}/limits"),
            &token,
            &[],
            Some(org_limits.clone()),
        )
        .await;
    assert_eq!(r.status, 428, "{}", r.body);
    let r = h
        .call(
            "PUT",
            &format!("{base}/limits"),
            &token,
            &[("if-match", "\"0\"")],
            Some(org_limits),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["budget"]["alert_thresholds"], json!([80, 100]));

    // A project cannot ask for more than its organization.
    let put = |path: String, body: Value| {
        let h = &h;
        let token = token.clone();
        async move {
            let etag = h.etag(&path, &token).await;
            h.call("PUT", &path, &token, &[("if-match", &etag)], Some(body))
                .await
        }
    };
    let r = put(
        format!("{prj}/limits"),
        json!({"budget": {"amount": {"amount": "20", "currency": "USD"}, "period": "month"}}),
    )
    .await;
    assert_eq!(r.body["code"], "limit_exceeds_parent", "{}", r.body);
    let r = put(
        format!("{prj}/limits"),
        json!({"budget": {"amount": {"amount": "5", "currency": "USD"}, "period": "month"}}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = put(
        format!("{key_path}/limits"),
        json!({"rate_limits": [{"metric": "requests", "limit": 100, "window_seconds": 60}]}),
    )
    .await;
    assert_eq!(r.body["code"], "limit_exceeds_parent", "{}", r.body);
    let r = put(
        format!("{key_path}/limits"),
        json!({"budget": {"amount": {"amount": "1", "currency": "EUR"}, "period": "day"}}),
    )
    .await;
    assert_eq!(r.body["code"], "currency_mismatch", "{}", r.body);
    let r = put(
        format!("{key_path}/limits"),
        json!({"rate_limits": [{"metric": "requests", "limit": 30, "window_seconds": 60}]}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // A budget fixes the currency of the organization.
    let etag = h.etag(&base, &token).await;
    let r = h
        .call(
            "PATCH",
            &base,
            &token,
            &[("if-match", &etag)],
            Some(json!({"settings": {"currency": "EUR"}})),
        )
        .await;
    assert_eq!(r.body["code"], "currency_in_use", "{}", r.body);

    // The snapshot carries every level, with the organization currency.
    let snap = h.settled().await;
    let org_set = snap.limits(LimitLevel::Organization, &org).unwrap();
    let budget = org_set.budget.as_ref().unwrap();
    assert_eq!(
        (budget.amount.as_str(), budget.currency.as_str()),
        ("10", "USD")
    );
    assert_eq!(budget.period, BudgetPeriod::Month);
    assert_eq!(
        snap.limits(LimitLevel::Key, &key).unwrap().rate_limits[0].limit,
        30
    );

    // Spend: two events a little before the cutoff of the baseline.
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &token,
            &[],
            Some(json!({"name": "n1"})),
        )
        .await;
    let node = r.body["token"].as_str().unwrap().to_string();
    let now = OffsetDateTime::now_utc();
    let at = now - time::Duration::seconds(150);
    let same_month = BudgetPeriod::Month.start(now) <= at;
    if same_month {
        let t = at.format(&Rfc3339).unwrap();
        let tenant = (org.as_str(), project.as_str(), key.as_str());
        let batch = json!([
            event("evt_a", tenant, &t, "1.5"),
            event("evt_b", tenant, &t, "1.5"),
        ]);
        let r = h
            .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let spent = if same_month { "3" } else { "0" };
    let r = h.call("GET", "/distribution/v1/spend", "", &[], None).await;
    assert_eq!(r.status, 401);
    let r = h
        .call("GET", "/distribution/v1/spend", &node, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let entries = r.body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{}", r.body);
    for e in entries {
        assert_eq!(e["amount"], spent, "{}", r.body);
        assert_eq!(e["currency"], "USD");
        assert_eq!(e["period"], "month");
    }

    // Effective settings of the key: every level, nearest first, with spend.
    let r = h
        .call(
            "GET",
            &format!("{key_path}/effective-settings"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let l = &r.body["limits"];
    let sources: Vec<&str> = l["budgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["source"]["level"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["project", "organization"]);
    assert_eq!(l["budgets"][0]["spent"]["amount"], spent);
    assert_eq!(l["rate_limits"][0]["limit"], 30);
    assert_eq!(l["rate_limits"][0]["source"]["level"], "key");
    assert_eq!(l["rate_limits"][1]["source"]["level"], "organization");

    // Preview: lowering the organization budget changes the project below it too.
    let r = h
        .call(
            "POST",
            &format!("{base}/settings-previews"),
            &token,
            &[],
            Some(json!({"level": "organization", "id": org, "limits": {
                "budget": {"amount": {"amount": "2", "currency": "USD"}, "period": "month"}
            }})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["valid"], true, "{}", r.body);
    let affected: Vec<&str> = r.body["affected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["level"].as_str().unwrap())
        .collect();
    assert_eq!(affected, ["organization", "project", "key"], "{}", r.body);
    let r = h
        .call(
            "POST",
            &format!("{base}/settings-previews"),
            &token,
            &[],
            Some(json!({"level": "project", "id": project, "limits": {
                "budget": {"amount": {"amount": "50", "currency": "USD"}, "period": "month"}
            }})),
        )
        .await;
    assert_eq!(r.body["valid"], false, "{}", r.body);
    assert_eq!(r.body["problems"][0]["code"], "limit_exceeds_parent");

    // Clearing the key limits takes them out of the snapshot.
    let r = put(format!("{key_path}/limits"), json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let snap = h.settled().await;
    assert!(snap.limits(LimitLevel::Key, &key).is_none());
}

/// Rotating a key must not be a way to lose what restricts it: without its own logging
/// policy the new key would record the texts its project allows.
#[tokio::test]
async fn a_rotated_key_keeps_its_limits_and_logging_policy() {
    let Some(h) = harness().await else { return };
    let admin = json!({"administrator": {"email": "admin@example.com"}});
    let r = h
        .call("POST", "/admin/v1/setup", &h.setup_token, &[], Some(admin))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let token = r.body["access_token"]["secret"].as_str().unwrap();
    let base = format!(
        "/admin/v1/organizations/{}",
        r.body["organization_id"].as_str().unwrap()
    );
    let project = r.body["project_id"].as_str().unwrap();
    let keys = format!("{base}/projects/{project}/keys");
    let r = h
        .call("POST", &keys, token, &[], Some(json!({"name": "app"})))
        .await;
    let old = r.body["id"].as_str().unwrap().to_string();

    let limits = json!({
        "budget": {"amount": {"amount": "5", "currency": "USD"}, "period": "month"},
        "rate_limits": [{"metric": "requests", "limit": 30, "window_seconds": 60}]
    });
    for (path, body) in [
        (format!("{base}/logging-policy"), json!({"mode": "full"})),
        (
            format!("{keys}/{old}/logging-policy"),
            json!({"mode": "metadata_only"}),
        ),
        (format!("{keys}/{old}/limits"), limits),
    ] {
        let etag = h.etag(&path, token).await;
        let r = h
            .call("PUT", &path, token, &[("if-match", &etag)], Some(body))
            .await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
    }

    let etag = h.etag(&format!("{keys}/{old}"), token).await;
    let headers = [("if-match", etag.as_str())];
    let r = h
        .call(
            "POST",
            &format!("{keys}/{old}/rotate"),
            token,
            &headers,
            None,
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let new = r.body["id"].as_str().unwrap().to_string();

    // The same on both, as an administrator reads them and as the nodes apply them.
    for part in ["limits", "logging-policy"] {
        let was = h
            .call("GET", &format!("{keys}/{old}/{part}"), token, &[], None)
            .await;
        let is = h
            .call("GET", &format!("{keys}/{new}/{part}"), token, &[], None)
            .await;
        assert_eq!(is.status, 200, "{}", is.body);
        assert_eq!(is.body, was.body, "{part}");
    }
    let snap = h.settled().await;
    for id in [&old, &new] {
        let set = snap.limits(LimitLevel::Key, id).expect("limits of the key");
        assert_eq!(set.budget.as_ref().unwrap().amount, "5");
        assert_eq!(set.rate_limits[0].limit, 30);
        let key = snap.document.keys.iter().find(|k| &k.id == id).unwrap();
        let mode = key.logging.as_ref().unwrap().mode;
        assert_eq!(mode, LoggingMode::MetadataOnly);
    }
}
