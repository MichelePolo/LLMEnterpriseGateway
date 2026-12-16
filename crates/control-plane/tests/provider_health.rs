//! Provider health from the attempts in the ledger (ADR-0028), against a real
//! PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::harness;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

fn ago(minutes: i64) -> String {
    (OffsetDateTime::now_utc() - Duration::minutes(minutes))
        .format(&Rfc3339)
        .unwrap()
}

/// A usage event whose `attempts` are `(deployment, error category)`, `None` for success.
fn event(
    id: &str,
    tenant: (&str, &str, &str),
    time: &str,
    attempts: &[(&str, Option<&str>)],
) -> Value {
    let (org, project, key) = tenant;
    let list: Vec<Value> = attempts
        .iter()
        .map(|(d, c)| match c {
            None => json!({"deployment_id": d, "status": "success"}),
            Some(c) => json!({"deployment_id": d, "status": "error", "error_category": c}),
        })
        .collect();
    let (last, category) = *attempts.last().unwrap();
    let outcome = match category {
        None => json!({"status": "success", "http_status": 200}),
        Some(c) => json!({"status": "error", "error_category": c, "http_status": 502}),
    };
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
            "tenant": {"organization_id": org, "project_id": project, "api_key_id": key},
            "model": "chat",
            "deployment": {"id": last, "provider_family": "anthropic", "upstream_model": "m"},
            "dialect": "messages",
            "stream": false,
            "outcome": outcome,
            "attempts": list,
            "timing": {"duration_ms": 100}
        }
    })
}

#[tokio::test]
async fn health_comes_from_the_attempts_of_the_last_minutes() {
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
    let providers = format!("/admin/v1/organizations/{org}/providers");
    // Vendor families need no egress rule: Bifrost holds their endpoint.
    let mut ids = Vec::new();
    let mut deployments = Vec::new();
    for family in ["anthropic", "openai", "google"] {
        let r = h
            .call(
                "POST",
                &providers,
                &token,
                &[],
                Some(json!({"name": family, "family": family})),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["health"]["status"], "unknown");
        let prv = r.body["id"].as_str().unwrap().to_string();
        let r = h
            .call(
                "POST",
                &format!("{providers}/{prv}/deployments"),
                &token,
                &[],
                Some(json!({"name": family, "upstream_model": "m"})),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        deployments.push(r.body["id"].as_str().unwrap().to_string());
        ids.push(prv);
    }
    let (anthropic, openai) = (deployments[0].as_str(), deployments[1].as_str());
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
    let tenant = (org.as_str(), project.as_str(), "key_x");

    let batch = json!([
        // Anthropic times out, OpenAI answers in the same request (fallback).
        event(
            "h1",
            tenant,
            &ago(5),
            &[(anthropic, Some("timeout")), (openai, None)]
        ),
        event("h2", tenant, &ago(4), &[(anthropic, None)]),
        // The request was wrong: it says nothing about the provider.
        event(
            "h3",
            tenant,
            &ago(3),
            &[(anthropic, Some("invalid_request"))]
        ),
        // Out of the window.
        event("h4", tenant, &ago(20), &[(openai, Some("provider_error"))]),
        event("h5", tenant, &ago(20), &[(openai, Some("provider_error"))]),
        event("h6", tenant, &ago(20), &[(openai, Some("provider_error"))]),
    ]);
    let r = h
        .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
        .await;
    assert_eq!(
        r.body,
        json!({"accepted": 6, "duplicates": 0}),
        "{}",
        r.body
    );

    let r = h.call("GET", &providers, &token, &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let health = |id: &str| -> Value {
        r.body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()["health"]
            .clone()
    };
    let a = health(&ids[0]);
    assert_eq!(a["status"], "degraded", "{a}");
    assert_eq!(
        (
            a["attempts"].as_i64(),
            a["failures"].as_i64(),
            a["limited"].as_i64()
        ),
        (Some(2), Some(1), Some(0)),
        "{a}"
    );
    assert_eq!(a["last_failure_category"], "timeout");
    assert_eq!(a["window_seconds"], 900);
    assert!(
        a["last_success_at"].is_string() && a["checked_at"] == a["last_success_at"],
        "{a}"
    );
    let o = health(&ids[1]);
    assert_eq!(
        (o["status"].as_str(), o["attempts"].as_i64()),
        (Some("healthy"), Some(1)),
        "{o}"
    );
    // The failures of 20 minutes ago are out of the window but in the hourly history.
    let buckets = o["history"]["buckets"].as_array().unwrap();
    assert_eq!(
        (buckets.len(), o["history"]["bucket_seconds"].as_i64()),
        (24, Some(3600))
    );
    let sum = |field: &str| {
        buckets
            .iter()
            .map(|b| b[field].as_i64().unwrap())
            .sum::<i64>()
    };
    assert_eq!((sum("attempts"), sum("failures")), (4, 3), "{o}");
    assert!(
        buckets.iter().take(21).all(|b| b["status"] == "unknown"),
        "{o}"
    );
    let g = health(&ids[2]);
    assert_eq!(
        (g["status"].as_str(), g["checked_at"].clone()),
        (Some("unknown"), Value::Null),
        "{g}"
    );

    // One provider read alone says the same as the list.
    let r = h
        .call("GET", &format!("{providers}/{}", ids[0]), &token, &[], None)
        .await;
    assert_eq!(r.body["health"], a);

    // Three failures in a row put a provider down, whatever came before.
    let batch = json!([
        event(
            "h7",
            tenant,
            &ago(2),
            &[(anthropic, Some("provider_overloaded"))]
        ),
        event(
            "h8",
            tenant,
            &ago(1),
            &[(anthropic, Some("authentication"))]
        ),
    ]);
    let r = h
        .call("POST", "/distribution/v1/events", &node, &[], Some(batch))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = h
        .call("GET", &format!("{providers}/{}", ids[0]), &token, &[], None)
        .await;
    // Counted, oldest first: timeout, success, overloaded, authentication: not three in a row.
    assert_eq!(r.body["health"]["status"], "degraded", "{}", r.body);
    let r = h
        .call(
            "POST",
            "/distribution/v1/events",
            &node,
            &[],
            Some(json!([event(
                "h9",
                tenant,
                &ago(0),
                &[(anthropic, Some("timeout"))]
            )])),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = h
        .call("GET", &format!("{providers}/{}", ids[0]), &token, &[], None)
        .await;
    assert_eq!(r.body["health"]["status"], "down", "{}", r.body);
    assert_eq!(r.body["health"]["last_failure_category"], "timeout");
}
