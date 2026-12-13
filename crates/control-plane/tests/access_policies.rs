//! Access policies in Cedar: validation before saving, the validate and evaluate endpoints
//! of the console editor, the snapshot and the audit of the refusals reported by the nodes,
//! against a real PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::harness;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const ONLY_LOCAL: &str = "// Solo modelli locali per il progetto\nforbid (principal in Lgw::Project::\"PRJ\", action == Lgw::Action::\"infer\", resource)\n  unless { resource.local };";

#[tokio::test]
async fn access_policies_validate_evaluate_and_reach_the_snapshot() {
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
    let post = |path: String, body: Value| {
        let h = &h;
        let token = token.clone();
        async move { h.call("POST", &path, &token, &[], Some(body)).await }
    };

    // A local and a remote deployment behind one model, local first.
    let etag = h.etag("/admin/v1/installation/settings", &token).await;
    let r = h
        .call(
            "PUT",
            "/admin/v1/installation/settings",
            &token,
            &[("if-match", &etag)],
            Some(json!({"egress_allowlist": [{"cidr_or_host": "127.0.0.1/32", "ports": [11434]}]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut deps = Vec::new();
    for (name, provider) in [
        (
            "ollama",
            json!({"name": "ollama", "family": "ollama", "base_url": "http://127.0.0.1:11434"}),
        ),
        (
            "anthropic",
            json!({"name": "anthropic", "family": "anthropic"}),
        ),
    ] {
        let r = post(format!("{base}/providers"), provider).await;
        assert_eq!(r.status, 201, "{name}: {}", r.body);
        let prv = r.body["id"].as_str().unwrap().to_string();
        let r = post(
            format!("{base}/providers/{prv}/deployments"),
            json!({"name": name, "upstream_model": format!("{name}-model")}),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        deps.push(r.body["id"].as_str().unwrap().to_string());
    }
    let r = post(
        format!("{base}/models"),
        json!({"name": "chat", "route": {"strategy": "priority", "targets": [
            {"deployment_id": deps[0], "priority": 0},
            {"deployment_id": deps[1], "priority": 1}
        ]}}),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = post(format!("{base}/models"), json!({"name": "claude", "route": {"strategy": "priority", "targets": [{"deployment_id": deps[1]}]}})).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = post(
        format!("{base}/projects/{project}/keys"),
        json!({"name": "app"}),
    )
    .await;
    let key = r.body["id"].as_str().unwrap().to_string();

    // Validation while typing: never an error status.
    let r = post(
        format!("{base}/policies/validate"),
        json!({"source": "forbid (principal, action, resource);"}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["valid"], &r.body["rules"]),
        (200, &json!(true), &json!(1))
    );
    let r = post(
        format!("{base}/policies/validate"),
        json!({"source": "forbid (principal, action, resource)\n  when { resource.lokal };"}),
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.body["valid"], false);
    assert_eq!(r.body["diagnostics"][0]["line"], 2, "{}", r.body);

    // Saving checks the source too: a permit, then a schema error, then a valid policy.
    let r = post(
        format!("{base}/policies"),
        json!({"name": "p", "language": "cedar", "source": "permit (principal, action, resource);"}),
    )
    .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.body["code"], "policy_invalid");
    assert!(
        r.body["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("forbid")
    );
    let source = ONLY_LOCAL.replace("PRJ", &project);
    let r = post(
        format!("{base}/policies"),
        json!({"name": "Solo locali", "language": "cedar", "source": source}),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["rules"], 1);
    assert_eq!(r.body["enabled"], true);
    let pol = r.body["id"].as_str().unwrap().to_string();
    let r = post(
        format!("{base}/policies"),
        json!({"name": "Solo locali", "language": "cedar", "source": "forbid (principal, action, resource);"}),
    )
    .await;
    assert_eq!(r.status, 409);

    // Test: the remote model is refused, the mixed one keeps its local target.
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "claude"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["decision"], "deny");
    assert_eq!(r.body["policy_ids"], json!([pol]));
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "chat", "dialect": "messages"}),
    )
    .await;
    assert_eq!(r.body["decision"], "allow", "{}", r.body);
    assert_eq!(r.body["targets"][0]["allowed"], true);
    assert_eq!(r.body["targets"][0]["local"], true);
    assert_eq!(r.body["targets"][1]["allowed"], false);
    assert_eq!(r.body["targets"][1]["policy_ids"], json!([pol]));
    // A draft in place of the saved policy, evaluated at a given time.
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "claude", "stream": true, "at": "2026-12-13T21:30:00Z",
               "draft": {"policy_id": pol, "source": "forbid (principal, action, resource) when { context.stream && context.hour >= 21 };"}}),
    )
    .await;
    assert_eq!(r.body["decision"], "deny", "{}", r.body);
    assert_eq!(r.body["context"]["hour"], 21);
    assert_eq!(r.body["context"]["weekday"], 7);
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "claude", "draft": {"policy_id": pol, "source": source, "enabled": false}}),
    )
    .await;
    assert_eq!(r.body["decision"], "allow");
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "nope"}),
    )
    .await;
    assert_eq!(r.status, 422);

    // The snapshot carries the enabled policy; disabling it takes it out.
    let snap = h.settled().await;
    assert_eq!(snap.document.policies.len(), 1);
    assert_eq!(snap.document.policies[0].id, pol);
    let path = format!("{base}/policies/{pol}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"source": "permit (principal, action, resource);"})),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let snap = h.settled().await;
    assert!(snap.document.policies.is_empty());
    let r = h
        .call("GET", &format!("{base}/policies"), &token, &[], None)
        .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1);

    // A refusal reported by a node becomes an audit event, once.
    let r = post("/admin/v1/installation/nodes".into(), json!({"name": "n1"})).await;
    let node = r.body["token"].as_str().unwrap().to_string();
    let event = json!({
        "specversion": "1.0",
        "id": "evt_denied01",
        "source": "/gateway/n1",
        "type": "lgw.usage.recorded",
        "time": OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
        "datacontenttype": "application/json",
        "dataschema": "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/usage.schema.json",
        "subject": "req_denied01",
        "data": {
            "request_id": "req_denied01",
            "config_version": 1,
            "tenant": {"organization_id": org, "project_id": project, "api_key_id": key},
            "model": "claude",
            "dialect": "messages",
            "stream": false,
            "outcome": {"status": "error", "error_category": "permission", "http_status": 403, "policy_ids": [pol]},
            "attempts": [],
            "timing": {"duration_ms": 1}
        }
    });
    for _ in 0..2 {
        let r = h
            .call(
                "POST",
                "/distribution/v1/events",
                &node,
                &[],
                Some(json!([event])),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&action=inference.denied"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let events = r.body["data"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{}", r.body);
    assert_eq!(events[0]["outcome"], "denied");
    assert_eq!(events[0]["actor"]["type"], "api_key");
    assert_eq!(events[0]["resource"]["id"], pol);

    // Delete.
    let etag = h.etag(&path, &token).await;
    let r = h
        .call("DELETE", &path, &token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 204);
}
