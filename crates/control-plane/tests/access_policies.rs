//! Access policies in Cedar: validation before saving, the validate and evaluate endpoints
//! of the console editor, the snapshot and the audit of the refusals reported by the nodes,
//! against a real PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::{empty_database, harness};
use lgw_control_plane::MIGRATOR;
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
    assert_eq!(r.body["applies_to"], json!([]));
    // What the rules can forbid: only the models have a provider.
    for (when, applies_to) in [
        ("!resource.local", json!(["models", "mcp"])),
        ("resource.provider == \"openai\"", json!(["models"])),
    ] {
        let source = format!("forbid (principal, action, resource) when {{ {when} }};");
        let r = post(
            format!("{base}/policies/validate"),
            json!({"source": source}),
        )
        .await;
        assert_eq!(r.body["applies_to"], applies_to, "{}", r.body);
    }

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
    // The forwarded fields of the simulated request (docs/spec/inference-api.md#campi-inoltrati):
    // the logprobs only toward local models.
    let logprobs = r#"forbid (principal, action == Lgw::Action::"infer", resource)
        when { context.extra_fields.contains("logprobs") && !resource.local };"#;
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "chat", "extra_fields": ["top_logprobs", "logprobs"],
               "draft": {"policy_id": pol, "source": logprobs}}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["decision"], "allow", "{}", r.body);
    assert_eq!(
        r.body["context"]["extra_fields"],
        json!(["logprobs", "top_logprobs"])
    );
    assert_eq!(r.body["targets"][0]["allowed"], true);
    assert_eq!(r.body["targets"][1]["allowed"], false);
    let r = post(
        format!("{base}/policies/evaluate"),
        json!({"api_key_id": key, "model": "claude", "draft": {"policy_id": pol, "source": logprobs}}),
    )
    .await;
    assert_eq!(r.body["decision"], "allow", "{}", r.body);
    assert_eq!(r.body["context"]["extra_fields"], json!([]));
    for (bad, dialect) in [
        (json!(["logit_bias"]), "chat_completions"),
        (json!(["logprobs"]), "messages"),
    ] {
        let r = post(
            format!("{base}/policies/evaluate"),
            json!({"api_key_id": key, "model": "chat", "dialect": dialect, "extra_fields": bad}),
        )
        .await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert_eq!(r.body["code"], "validation_failed");
    }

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

/// ADR-0039: `on_premises` of the provider and `remote_execution` of the deployment, from
/// the Admin API to the snapshot and to `resource.local` in the simulator.
#[tokio::test]
async fn local_follows_the_provider_in_house_and_the_deployment_that_runs_there() {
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
    let call = |method: &'static str, path: String, body: Value| {
        let h = &h;
        let token = token.clone();
        async move {
            let etag = if method == "PATCH" {
                Some(h.etag(&path, &token).await)
            } else {
                None
            };
            let headers: Vec<(&str, &str)> =
                etag.iter().map(|e| ("if-match", e.as_str())).collect();
            h.call(method, &path, &token, &headers, Some(body)).await
        }
    };
    let etag = h.etag("/admin/v1/installation/settings", &token).await;
    let r = h
        .call(
            "PUT",
            "/admin/v1/installation/settings",
            &token,
            &[("if-match", &etag)],
            Some(json!({"egress_allowlist": [{"cidr_or_host": "127.0.0.1/32"}]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // The vendor families are never in house; openai_compatible must say it.
    let r = call(
        "POST",
        format!("{base}/providers"),
        json!({"name": "a", "family": "anthropic", "on_premises": true}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("on_premises_not_allowed"))
    );
    let r = call(
        "POST",
        format!("{base}/providers"),
        json!({"name": "c", "family": "openai_compatible", "base_url": "http://127.0.0.1:8000"}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("on_premises_required"))
    );

    let mut providers = Vec::new();
    for (body, on_premises) in [
        (json!({"name": "anthropic", "family": "anthropic"}), false),
        (
            json!({"name": "ollama", "family": "ollama", "base_url": "http://127.0.0.1:11434"}),
            true,
        ),
        (
            json!({"name": "terzi", "family": "openai_compatible", "base_url": "http://127.0.0.1:8000", "on_premises": false}),
            false,
        ),
    ] {
        let r = call("POST", format!("{base}/providers"), body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["on_premises"], on_premises, "{}", r.body);
        providers.push(r.body["id"].as_str().unwrap().to_string());
    }
    let r = call(
        "PATCH",
        format!("{base}/providers/{}", providers[0]),
        json!({"on_premises": true}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("on_premises_not_allowed"))
    );

    // Deployments: a model of the Ollama in house, a cloud model behind the same Ollama, a
    // model of the third-party server.
    let mut deps = Vec::new();
    for (prv, name, remote) in [
        (&providers[1], "nimble", false),
        (&providers[1], "cloud", true),
        (&providers[2], "terzi", false),
    ] {
        let r = call(
            "POST",
            format!("{base}/providers/{prv}/deployments"),
            json!({"name": name, "upstream_model": name, "remote_execution": remote}),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["remote_execution"], remote);
        deps.push(r.body["id"].as_str().unwrap().to_string());
        let r = call("POST", format!("{base}/models"), json!({"name": name, "route": {"strategy": "priority", "targets": [{"deployment_id": deps.last().unwrap()}]}})).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let r = call(
        "POST",
        format!("{base}/projects/{project}/keys"),
        json!({"name": "app"}),
    )
    .await;
    let key = r.body["id"].as_str().unwrap().to_string();
    let r = call(
        "POST",
        format!("{base}/policies"),
        json!({"name": "Solo locali", "language": "cedar", "source": ONLY_LOCAL.replace("PRJ", &project)}),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // The snapshot carries both fields.
    let snap = h.settled().await;
    let on_premises: Vec<_> = providers
        .iter()
        .map(|id| snap.provider(id).unwrap().on_premises)
        .collect();
    assert_eq!(on_premises, [Some(false), Some(true), Some(false)]);
    let remote: Vec<_> = deps
        .iter()
        .map(|id| snap.deployment(id).unwrap().remote_execution)
        .collect();
    assert_eq!(remote, [false, true, false]);

    // The simulator: only the Ollama model that runs in house is local.
    let evaluate = |model: &'static str| {
        let call = &call;
        let path = format!("{base}/policies/evaluate");
        let key = key.clone();
        async move {
            let r = call("POST", path, json!({"api_key_id": key, "model": model})).await;
            assert_eq!(r.status, 200, "{}", r.body);
            (
                r.body["decision"].clone(),
                r.body["targets"][0]["local"].clone(),
            )
        }
    };
    assert_eq!(evaluate("nimble").await, (json!("allow"), json!(true)));
    assert_eq!(evaluate("cloud").await, (json!("deny"), json!(false)));
    assert_eq!(evaluate("terzi").await, (json!("deny"), json!(false)));

    // The admin corrects both: the cloud flag goes, the third-party server turns out to be
    // in house after all.
    let r = call(
        "PATCH",
        format!("{base}/providers/{}/deployments/{}", providers[1], deps[1]),
        json!({"remote_execution": false}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["remote_execution"]),
        (200, &json!(false)),
        "{}",
        r.body
    );
    let r = call(
        "PATCH",
        format!("{base}/providers/{}", providers[2]),
        json!({"on_premises": true}),
    )
    .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["on_premises"]),
        (200, &json!(true)),
        "{}",
        r.body
    );
    assert_eq!(evaluate("cloud").await, (json!("allow"), json!(true)));
    assert_eq!(evaluate("terzi").await, (json!("allow"), json!(true)));
    let snap = h.settled().await;
    assert_eq!(
        snap.provider(&providers[2]).unwrap().on_premises,
        Some(true)
    );
    assert!(!snap.deployment(&deps[1]).unwrap().remote_execution);
}

/// The migration gives existing providers the family rule of before, openai_compatible
/// included, and existing deployments `remote_execution` false: no policy changes
/// behaviour (ADR-0039).
#[tokio::test]
async fn the_migration_keeps_the_family_rule_for_existing_providers() {
    let Some(pool) = empty_database().await else {
        return;
    };
    MIGRATOR.run_to(12, &pool).await.unwrap();
    sqlx::query("INSERT INTO organizations (id, name, slug) VALUES ('org_1', 'o', 'o')")
        .execute(&pool)
        .await
        .unwrap();
    let families = [
        "anthropic",
        "openai",
        "xai",
        "google",
        "openai_compatible",
        "ollama",
        "vllm",
        "lmstudio",
    ];
    for f in families {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO providers (id, organization_id, name, family, timeouts)
             VALUES ('prv_{f}', 'org_1', '{f}', '{f}', '{{}}')"
        )))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO deployments (id, organization_id, provider_id, name, upstream_model)
         VALUES ('dep_1', 'org_1', 'prv_ollama', 'd', 'm')",
    )
    .execute(&pool)
    .await
    .unwrap();

    MIGRATOR.run(&pool).await.unwrap();
    let rows: Vec<(String, bool)> =
        sqlx::query_as("SELECT family, on_premises FROM providers ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (family, on_premises) in rows {
        let in_house = matches!(
            family.as_str(),
            "openai_compatible" | "ollama" | "vllm" | "lmstudio"
        );
        assert_eq!(on_premises, in_house, "{family}");
    }
    let remote: bool = sqlx::query_scalar("SELECT remote_execution FROM deployments")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!remote);
    // The database refuses a vendor family in house even without the Admin API.
    let err = sqlx::query("UPDATE providers SET on_premises = true WHERE id = 'prv_anthropic'")
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("providers_vendor_not_on_premises"),
        "{err}"
    );
}
