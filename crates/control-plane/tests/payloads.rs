//! Payload logging policy on the three levels, its place in the snapshot and in the
//! effective settings, and the payload store: intake from a node, encryption, listing,
//! audited reading and expiry, against a real PostgreSQL. Runs only with
//! `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::harness;
use lgw_config::LoggingMode;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

fn payload(id: &str, tenant: (&str, &str, &str), retention: u32, text: &str) -> Value {
    json!({
        "specversion": "1.0",
        "id": format!("evt_{id}"),
        "source": "/gateway/test",
        "type": "lgw.payload.captured",
        "time": OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
        "datacontenttype": "application/json",
        "dataschema": "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/payload.schema.json",
        "subject": format!("req_{id}"),
        "data": {
            "request_id": format!("req_{id}"),
            "tenant": {"organization_id": tenant.0, "project_id": tenant.1, "api_key_id": tenant.2},
            "model": "chat",
            "dialect": "chat_completions",
            "stream": false,
            "status": "success",
            "http_status": 200,
            "retention_days": retention,
            "redacted": true,
            "redactions": {"email": 1},
            "request": {"encoding": "json", "content": {"messages": [{"role": "user", "content": text}]}, "size_bytes": 40, "truncated": false},
            "response": {"encoding": "text", "content": "ok", "size_bytes": 2, "truncated": false}
        }
    })
}

#[tokio::test]
async fn logging_policy_and_payload_store() {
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
    let admin = r.body["administrator_id"].as_str().unwrap().to_string();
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
    let put = |path: String, body: Value| {
        let h = &h;
        let token = token.clone();
        async move {
            let etag = h.etag(&path, &token).await;
            h.call("PUT", &path, &token, &[("if-match", &etag)], Some(body))
                .await
        }
    };

    // Defaults: nothing set, metadata only in the snapshot.
    let r = h
        .call("GET", &format!("{base}/logging-policy"), &token, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({}));
    let snap = h.settled().await;
    let k = snap.document.keys.iter().find(|k| k.id == key).unwrap();
    assert_eq!(k.logging.as_ref().unwrap().mode, LoggingMode::MetadataOnly);

    // The organization opens to sampling and locks the redaction; levels below restrict.
    let r = put(
        format!("{base}/logging-policy"),
        json!({"mode": "sampled", "sample_percent": 20, "retention_days": 30, "locked": ["redaction"]}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = put(format!("{prj}/logging-policy"), json!({"mode": "full"})).await;
    assert_eq!(r.body["code"], "policy_widens_parent", "{}", r.body);
    let r = put(format!("{prj}/logging-policy"), json!({"redaction": false})).await;
    assert_eq!(r.body["code"], "parameter_locked", "{}", r.body);
    let r = put(format!("{prj}/logging-policy"), json!({"locked": ["mode"]})).await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = put(
        format!("{prj}/logging-policy"),
        json!({"sample_percent": 10, "retention_days": 7}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.headers.contains_key("x-gateway-config-version"));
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
    let l = &r.body["logging"];
    assert_eq!(l["mode"], "sampled");
    assert_eq!(l["sample_percent"], 10.0);
    assert_eq!(l["retention_days"], 7);
    assert_eq!(l["redaction"], true);
    assert_eq!(l["locked"], json!(["redaction"]));
    assert_eq!(l["sources"]["mode"]["level"], "organization");
    assert_eq!(
        l["sources"]["retention_days"],
        json!({"level": "project", "id": project})
    );
    assert_eq!(l["sources"]["redaction"]["level"], "default");

    // Preview of a key policy, then the snapshot.
    let r = h
        .call(
            "POST",
            &format!("{base}/settings-previews"),
            &token,
            &[],
            Some(json!({"level": "key", "id": key, "logging_policy": {"mode": "metadata_only"}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["valid"], true);
    assert_eq!(
        r.body["affected"][0]["after"]["logging"]["mode"],
        "metadata_only"
    );
    assert_eq!(
        r.body["affected"][0]["before"]["logging"]["mode"],
        "sampled"
    );
    let r = h
        .call(
            "POST",
            &format!("{base}/settings-previews"),
            &token,
            &[],
            Some(json!({"level": "key", "id": key, "logging_policy": {"retention_days": 8}})),
        )
        .await;
    assert_eq!(r.body["valid"], false, "{}", r.body);
    let snap = h.settled().await;
    let k = snap.document.keys.iter().find(|k| k.id == key).unwrap();
    let p = k.logging.as_ref().unwrap();
    assert_eq!(
        (p.mode, p.sample_percent, p.retention_days, p.redaction),
        (LoggingMode::Sampled, 10.0, 7, true)
    );

    // Payloads from a node: stored encrypted, duplicates ignored, unknown tenants dropped.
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
    let tenant = (org.as_str(), project.as_str(), key.as_str());
    let batch = json!([
        payload("p1", tenant, 7, "Scrivi a [REDACTED:email]"),
        payload("p2", tenant, 7, "secondo"),
        payload(
            "p3",
            (org.as_str(), project.as_str(), "key_unknown0001"),
            7,
            "x"
        ),
    ]);
    let r = h
        .call(
            "POST",
            "/distribution/v1/payloads",
            "",
            &[],
            Some(batch.clone()),
        )
        .await;
    assert_eq!(r.status, 401);
    let r = h
        .call(
            "POST",
            "/distribution/v1/payloads",
            &node,
            &[],
            Some(batch.clone()),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.body,
        json!({"accepted": 2, "duplicates": 0, "dropped": 1})
    );
    let r = h
        .call("POST", "/distribution/v1/payloads", &node, &[], Some(batch))
        .await;
    assert_eq!(
        r.body,
        json!({"accepted": 0, "duplicates": 2, "dropped": 1})
    );
    let mut bad = payload("p4", tenant, 7, "x");
    bad["data"]["redactions"] = json!({"name": 1});
    let r = h
        .call(
            "POST",
            "/distribution/v1/payloads",
            &node,
            &[],
            Some(json!([bad])),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT sealed FROM payloads WHERE request_id = 'req_p1'")
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
    assert!(
        !String::from_utf8_lossy(&sealed).contains("Scrivi"),
        "content is encrypted at rest"
    );

    // Reading needs the payload reader permission, even for an organization admin.
    let r = h
        .call("GET", &format!("{base}/payloads"), &token, &[], None)
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = h
        .call("GET", "/admin/v1/payloads/req_p1", &token, &[], None)
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let member = format!("{base}/members/{admin}");
    let r = put_patch(&h, &member, &token, json!({"payload_reader": true})).await;
    assert_eq!(r, 200);
    // Granting it has its own audit action; setting it again to the same value does not.
    let r = put_patch(&h, &member, &token, json!({"payload_reader": true})).await;
    assert_eq!(r, 200);
    let granted = audit_events(&h, &token, &org, "member.payload_reader_granted").await;
    assert_eq!(granted.len(), 1, "{granted:?}");
    assert_eq!(granted[0]["resource"]["id"], admin.as_str());
    let r = h
        .call(
            "GET",
            &format!("{base}/payloads?limit=1"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1);
    assert_eq!(r.body["data"][0]["request_id"], "req_p2");
    let cursor = r.body["next_cursor"].as_str().unwrap().to_string();
    let r = h
        .call(
            "GET",
            &format!("{base}/payloads?limit=1&cursor={cursor}&key_id={key}"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"][0]["request_id"], "req_p1", "{}", r.body);
    assert!(r.body["next_cursor"].is_null());
    let r = h
        .call("GET", "/admin/v1/payloads/req_p1", &token, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.body["request"]["content"]["messages"][0]["content"],
        "Scrivi a [REDACTED:email]"
    );
    assert_eq!(r.body["redactions"], json!({"email": 1}));
    assert_eq!(r.body["key_id"], key);
    assert_eq!(r.headers["cache-control"], "no-store");

    // Every read is audited, the refused ones too.
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&action=payload.read"),
            &token,
            &[],
            None,
        )
        .await;
    let outcomes: Vec<&str> = r.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes, vec!["success", "denied"], "{}", r.body);

    // Expiry deletes what is past its retention.
    sqlx::query(
        "UPDATE payloads SET expires_at = now() - interval '1 second' WHERE request_id = 'req_p2'",
    )
    .execute(&h.state.pool)
    .await
    .unwrap();
    let deleted = lgw_control_plane::payload_store::purge(&h.state.pool)
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    let r = h
        .call("GET", "/admin/v1/payloads/req_p2", &token, &[], None)
        .await;
    assert_eq!(r.status, 404);

    // Revoking it closes the payloads again and is audited on its own too.
    let r = put_patch(&h, &member, &token, json!({"payload_reader": false})).await;
    assert_eq!(r, 200);
    let revoked = audit_events(&h, &token, &org, "member.payload_reader_revoked").await;
    assert_eq!(revoked.len(), 1, "{revoked:?}");
    let r = h
        .call("GET", &format!("{base}/payloads"), &token, &[], None)
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
}

async fn audit_events(h: &common::Harness, token: &str, org: &str, action: &str) -> Vec<Value> {
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&action={action}"),
            token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body["data"].as_array().unwrap().clone()
}

async fn put_patch(h: &common::Harness, path: &str, token: &str, body: Value) -> u16 {
    let etag = h.etag(path, token).await;
    h.call("PATCH", path, token, &[("if-match", &etag)], Some(body))
        .await
        .status
        .as_u16()
}
