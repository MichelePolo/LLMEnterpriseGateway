//! Capability tests on the control plane (ADR-0056): the estimate and the confirmation of
//! the cost, the launch, the node that takes a test on the long poll of the connection
//! tests and hands back its outcomes, the observed capabilities of the deployment and
//! «Applica»; then the tests nobody takes, or nobody answers, and the tests of one node
//! that wait their turn. The node here is played by the test, on the routes the gateway
//! uses; the times are seconds instead of minutes. Runs only with `LGW_TEST_DATABASE_URL`
//! (see `common`).

mod common;

use std::time::Duration;

use common::{Harness, harness_with_timing};
use lgw_capability_tests::{ProbeName, UnitPrice};
use lgw_config::money;
use lgw_control_plane::capability_tests::Timing;
use serde_json::{Value, json};

fn timing() -> Timing {
    Timing {
        pickup: Duration::from_secs(2),
        run: Duration::from_secs(3),
        late: Duration::from_secs(1),
        tick: Duration::from_millis(50),
    }
}

struct Setup {
    token: String,
    org: String,
    project: String,
    /// A vendor deployment with a price: not local.
    haiku: String,
    /// Two deployments of an Ollama in house: local, without a price.
    qwen: String,
    gemma: String,
    qwen_provider: String,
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
    let provider = |body: Value| {
        let (token, org) = (token.clone(), org.clone());
        async move {
            let r = h
                .call(
                    "POST",
                    &format!("/admin/v1/organizations/{org}/providers"),
                    &token,
                    &[],
                    Some(body),
                )
                .await;
            assert_eq!(r.status, 201, "{}", r.body);
            r.body["id"].as_str().unwrap().to_string()
        }
    };
    let deployment = |provider: String, name: &'static str, model: &'static str| {
        let (token, org) = (token.clone(), org.clone());
        async move {
            let r = h
                .call(
                    "POST",
                    &format!("/admin/v1/organizations/{org}/providers/{provider}/deployments"),
                    &token,
                    &[],
                    Some(json!({"name": name, "upstream_model": model})),
                )
                .await;
            assert_eq!(r.status, 201, "{}", r.body);
            r.body["id"].as_str().unwrap().to_string()
        }
    };
    let anthropic = provider(json!({"name": "anthropic", "family": "anthropic"})).await;
    let haiku = deployment(anthropic, "haiku", "claude-haiku-4-5").await;
    let ollama =
        provider(json!({"name": "Ollama", "family": "ollama", "base_url": "http://127.0.0.1:9"}))
            .await;
    let qwen = deployment(ollama.clone(), "qwen", "qwen4:35b").await;
    let gemma = deployment(ollama.clone(), "gemma", "gemma4:12b").await;
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/price-lists"),
            &token,
            &[],
            Some(
                json!({"name": "Listino 2026", "effective_from": "2026-01-01T00:00:00Z",
                "entries": [{"deployment_id": haiku, "currency": "USD",
                             "input_per_mtok": "0.8", "output_per_mtok": "4"}]}),
            ),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    h.settled().await;
    Setup {
        token,
        org,
        project,
        haiku,
        qwen,
        gemma,
        qwen_provider: ollama,
    }
}

async fn register_node(h: &Harness, token: &str, name: &str) -> (String, String) {
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            token,
            &[],
            Some(json!({"name": name})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    (
        r.body["token"].as_str().unwrap().to_string(),
        r.body["id"].as_str().unwrap().to_string(),
    )
}

/// One long poll of the node, with the suite or without: the job, or `None`.
async fn poll(h: &Harness, node_token: &str, wait: u64, suite: bool) -> Option<Value> {
    let suite = if suite { "&capability_suite=0.1" } else { "" };
    let path = format!("/distribution/v1/provider-tests?wait={wait}{suite}");
    let r = h.call("GET", &path, node_token, &[], None).await;
    match r.status.as_u16() {
        200 => Some(r.body),
        204 => None,
        s => panic!("{s}: {}", r.body),
    }
}

fn launch_body(deployments: &[&str], probes: Option<&[&str]>) -> Value {
    let mut b = json!({"deployment_ids": deployments});
    if let Some(p) = probes {
        b["probes"] = json!(p);
    }
    b
}

async fn launch(h: &Harness, s: &Setup, body: Value) -> common::Res {
    h.call(
        "POST",
        &format!("/admin/v1/organizations/{}/capability-tests", s.org),
        &s.token,
        &[],
        Some(body),
    )
    .await
}

async fn test(h: &Harness, s: &Setup, id: &str) -> Value {
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{}/capability-tests/{id}", s.org),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body
}

/// The test once it is in `state`, within a few seconds.
async fn until(h: &Harness, s: &Setup, id: &str, state: &str) -> Value {
    for _ in 0..100 {
        let t = test(h, s, id).await;
        if t["state"] == state {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id} never {state}: {}", test(h, s, id).await);
}

fn deployment_path(s: &Setup, provider: &str, id: &str) -> String {
    format!(
        "/admin/v1/organizations/{}/providers/{provider}/deployments/{id}",
        s.org
    )
}

fn result(probes: Value) -> Value {
    json!({"suite_version": "0.1", "gateway_version": "0.8.0", "snapshot_version": 1,
           "upstream_model": "qwen4:35b", "probes": probes})
}

#[tokio::test]
async fn a_node_runs_a_capability_test_and_its_outcomes_can_be_applied() {
    let Some(h) = harness_with_timing(timing()).await else {
        return;
    };
    let s = setup(&h).await;
    let base = format!("/admin/v1/organizations/{}/capability-tests", s.org);

    // The estimate: the vendor deployment has a ceiling and needs it confirmed; the local
    // one has no price and needs nothing.
    let r = h
        .call(
            "POST",
            &format!("{base}/estimate"),
            &s.token,
            &[],
            Some(launch_body(&[&s.haiku, &s.qwen], None)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let all = [
        ProbeName::Tools,
        ProbeName::StreamingTools,
        ProbeName::StructuredOutput,
        ProbeName::Vision,
        ProbeName::Reasoning,
    ];
    let price = UnitPrice::parse(Some("0.8"), Some("4"), None).unwrap();
    let ceiling = money::format(lgw_capability_tests::estimate(&all, Some(&price)).unwrap());
    assert_eq!(
        r.body,
        json!({"suite_version": "0.1",
        "probes": ["tools", "streaming_tools", "structured_output", "vision", "reasoning"],
        "deployments": [
            {"deployment_id": s.haiku, "local": false,
             "estimate": {"amount": ceiling, "currency": "USD"}, "confirmation": "max_cost"},
            {"deployment_id": s.qwen, "local": true, "estimate": null, "confirmation": "none"}
        ]})
    );
    let r = h
        .call(
            "POST",
            &format!("{base}/estimate"),
            &s.token,
            &[],
            Some(launch_body(&["dep_nonexistent"], None)),
        )
        .await;
    assert_eq!(r.body["code"], "unknown_deployment", "{}", r.body);

    // No node asks with the suite: nothing starts.
    let r = launch(&h, &s, launch_body(&[&s.qwen], None)).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (409, &json!("node_not_connected"))
    );
    let (node_token, node_id) = register_node(&h, &s.token, "rete-dei-nodi").await;
    // A node that asks without the suite is not enough.
    assert!(poll(&h, &node_token, 0, false).await.is_none());
    let r = launch(&h, &s, launch_body(&[&s.qwen], None)).await;
    assert_eq!(r.body["code"], "node_not_connected", "{}", r.body);
    assert!(poll(&h, &node_token, 0, true).await.is_none());

    // The vendor deployment needs its ceiling confirmed, in its currency.
    let r = launch(&h, &s, launch_body(&[&s.haiku], None)).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("cost_confirmation_required"))
    );
    assert_eq!(r.body["errors"][0]["pointer"], "/deployment_ids/0");
    for (amount, currency) in [("0.0001", "USD"), ("100", "EUR")] {
        let mut body = launch_body(&[&s.haiku], None);
        body["max_cost_per_deployment"] = json!({"amount": amount, "currency": currency});
        let r = launch(&h, &s, body).await;
        assert_eq!(r.body["code"], "cost_confirmation_required", "{}", r.body);
    }

    // A local deployment starts at once, queued.
    let r = launch(&h, &s, launch_body(&[&s.qwen], Some(&["tools", "vision"]))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let t = &r.body["data"][0];
    let id = t["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("ctest_"));
    assert_eq!(
        (
            &t["state"],
            &t["probes"],
            &t["estimate"],
            &t["deployment_id"]
        ),
        (
            &json!("queued"),
            &json!(["tools", "vision"]),
            &Value::Null,
            &json!(s.qwen)
        )
    );
    assert!(t.get("max_cost").is_none() && t.get("tested_on").is_none());
    let r = launch(&h, &s, launch_body(&[&s.qwen], None)).await;
    assert_eq!(r.body["code"], "capability_test_in_progress", "{}", r.body);

    // The node takes it: no text, only names and colors, and `running` before it has it.
    let job = poll(&h, &node_token, 5, true).await.expect("the test");
    assert_eq!(job["kind"], "capability");
    assert_eq!(job["id"], id.as_str());
    assert_eq!(
        (
            &job["organization_id"],
            &job["project_id"],
            &job["deployment_id"]
        ),
        (&json!(s.org), &json!(s.project), &json!(s.qwen))
    );
    assert_eq!(job["user_id"], t["created_by"]);
    assert_eq!(
        (&job["suite_version"], &job["probes"]),
        (&json!("0.1"), &json!(["tools", "vision"]))
    );
    assert_eq!(job["colors"].as_array().unwrap().len(), 2, "{job}");
    assert!(job["snapshot_version"].as_i64().unwrap() >= 1);
    assert!(job.get("max_cost").is_none());
    let running = test(&h, &s, &id).await;
    assert_eq!(running["state"], "running");
    assert_eq!(running["expires_at"], job["expires_at"]);
    assert_eq!(
        running["tested_on"],
        json!({"node_id": node_id, "node_name": "rete-dei-nodi"})
    );

    // The result: by its node, with every probe of the test once, in the contract.
    let path = format!("/distribution/v1/capability-tests/{id}/result");
    let tools = json!({"name": "tools", "outcome": "passed", "code": "ok", "requests": 1,
                       "duration_ms": 900, "usage": {"input_tokens": 120, "output_tokens": 9},
                       "request_ids": ["req_1"]});
    let vision = json!({"name": "vision", "outcome": "failed", "code": "wrong_color",
                        "requests": 1, "duration_ms": 700});
    let r = h
        .call(
            "POST",
            &path,
            &node_token,
            &[],
            Some(result(json!([tools.clone()]))),
        )
        .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("invalid_result"))
    );
    let (other_token, _) = register_node(&h, &s.token, "altro-nodo").await;
    let good = result(json!([tools.clone(), vision.clone()]));
    let r = h
        .call("POST", &path, &other_token, &[], Some(good.clone()))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    for _ in 0..2 {
        let r = h
            .call("POST", &path, &node_token, &[], Some(good.clone()))
            .await;
        assert_eq!(r.status, 204, "{}", r.body);
    }
    let done = test(&h, &s, &id).await;
    assert_eq!(done["state"], "completed");
    assert_eq!(done["results"], json!([tools, vision]));
    assert_eq!(
        (
            &done["gateway_version"],
            &done["snapshot_version"],
            &done["upstream_model"]
        ),
        (&json!("0.8.0"), &json!(1), &json!("qwen4:35b"))
    );
    assert!(done["completed_at"].is_string() && done.get("cost").is_none());

    // The outcomes are the observed capabilities of the deployment, next to the declared.
    let dep = deployment_path(&s, &s.qwen_provider, &s.qwen);
    let r = h.call("GET", &dep, &s.token, &[], None).await;
    let observed = &r.body["observed_capabilities"];
    assert_eq!(observed.as_object().unwrap().len(), 2, "{observed}");
    assert_eq!(
        (
            &observed["tools"]["outcome"],
            &observed["tools"]["code"],
            &observed["tools"]["stale"]
        ),
        (&json!("passed"), &json!("ok"), &json!(false))
    );
    assert_eq!(observed["tools"]["test_id"], id.as_str());
    assert_eq!(observed["tools"]["tested_at"], done["completed_at"]);
    assert_eq!(observed["vision"]["outcome"], "failed");

    // «Applica»: only outcomes that apply, with If-Match, as a change of the deployment.
    let apply = format!("{dep}/observed-capabilities/apply");
    let r = h.call("POST", &apply, &s.token, &[], None).await;
    assert_eq!(r.status, 428, "{}", r.body);
    let etag = h.etag(&dep, &s.token).await;
    let r = h
        .call(
            "POST",
            &apply,
            &s.token,
            &[("if-match", &etag)],
            Some(json!({"capabilities": ["reasoning"]})),
        )
        .await;
    assert_eq!(
        r.body["code"], "observed_capability_not_applicable",
        "{}",
        r.body
    );
    assert_eq!(r.body["errors"][0]["pointer"], "/capabilities/0");
    let r = h
        .call("POST", &apply, &s.token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (
            &r.body["capability_overrides"]["tools"],
            &r.body["capability_overrides"]["vision"]
        ),
        (&json!(true), &json!(false))
    );
    assert_eq!(r.body["capabilities"]["vision"], false);
    assert!(r.headers.contains_key("x-gateway-config-version"));
    let applied: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = 'deployment.capabilities_applied'
         AND resource_id = $1",
    )
    .bind(&s.qwen)
    .fetch_one(&h.state.pool)
    .await
    .unwrap();
    assert_eq!(applied, 1);
    let launched: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = 'capability_test.launched' AND resource_id = $1",
    )
    .bind(&id)
    .fetch_one(&h.state.pool)
    .await
    .unwrap();
    assert_eq!(launched, 1);

    // Another model on the deployment: the outcomes are stale and no longer apply.
    let etag = h.etag(&dep, &s.token).await;
    let r = h
        .call(
            "PATCH",
            &dep,
            &s.token,
            &[("if-match", &etag)],
            Some(json!({"upstream_model": "qwen4:72b"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["observed_capabilities"]["tools"]["stale"], true);
    let etag = h.etag(&dep, &s.token).await;
    let r = h
        .call("POST", &apply, &s.token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.body["code"], "nothing_to_apply", "{}", r.body);

    // The runs, the most recent first, with their filters.
    let r = h
        .call(
            "GET",
            &format!("{base}?deployment_id={}", s.qwen),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"][0]["id"], id.as_str(), "{}", r.body);
    let r = h
        .call(
            "GET",
            &format!("{base}?state=completed&provider_id={}", s.qwen_provider),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1, "{}", r.body);
    let r = h
        .call("GET", &format!("{base}?state=done"), &s.token, &[], None)
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
}

#[tokio::test]
async fn tests_wait_their_turn_and_expire_when_no_node_takes_or_answers_them() {
    let Some(h) = harness_with_timing(timing()).await else {
        return;
    };
    let s = setup(&h).await;
    let (node_token, _) = register_node(&h, &s.token, "rete-dei-nodi").await;
    assert!(poll(&h, &node_token, 0, true).await.is_none());

    // A node that asked a moment ago but does not take the test: it ends with
    // node_unavailable after the pickup time, and the deployment has no observed outcome.
    let r = launch(&h, &s, launch_body(&[&s.qwen], Some(&["tools"]))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let id = r.body["data"][0]["id"].as_str().unwrap().to_string();
    let t = until(&h, &s, &id, "expired").await;
    assert_eq!(
        t["results"],
        json!([{"name": "tools", "outcome": "inconclusive", "code": "node_unavailable",
                "requests": 0, "duration_ms": 0}])
    );
    let r = h
        .call(
            "GET",
            &deployment_path(&s, &s.qwen_provider, &s.qwen),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["observed_capabilities"], json!({}), "{}", r.body);

    // Two tests for one node: it takes the first; the second waits its turn, longer than
    // the pickup time, without expiring, while the busy node asks without the suite.
    let r = launch(&h, &s, launch_body(&[&s.qwen, &s.gemma], Some(&["tools"]))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let first = r.body["data"][0]["id"].as_str().unwrap().to_string();
    let second = r.body["data"][1]["id"].as_str().unwrap().to_string();
    let job = poll(&h, &node_token, 5, true)
        .await
        .expect("the first test");
    assert_eq!(job["id"], first.as_str());
    let deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    while tokio::time::Instant::now() < deadline {
        assert!(poll(&h, &node_token, 1, false).await.is_none());
    }
    assert_eq!(test(&h, &s, &second).await["state"], "queued");
    let r = h
        .call(
            "POST",
            &format!("/distribution/v1/capability-tests/{first}/result"),
            &node_token,
            &[],
            Some(result(json!([{"name": "tools", "outcome": "inconclusive",
                                "code": "budget_exceeded", "requests": 0, "duration_ms": 1}]))),
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    // A probe the node stopped says nothing about the deployment.
    let r = h
        .call(
            "GET",
            &deployment_path(&s, &s.qwen_provider, &s.qwen),
            &s.token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["observed_capabilities"], json!({}), "{}", r.body);

    // Free again, the node takes the second one, and never answers: it expires after
    // `expires_at` and the late time, and a result after that is refused.
    let job = poll(&h, &node_token, 5, true)
        .await
        .expect("the second test");
    assert_eq!(job["id"], second.as_str());
    let t = until(&h, &s, &second, "expired").await;
    assert_eq!(t["results"][0]["code"], "expired", "{t}");
    let r = h
        .call(
            "POST",
            &format!("/distribution/v1/capability-tests/{second}/result"),
            &node_token,
            &[],
            Some(result(
                json!([{"name": "tools", "outcome": "passed", "code": "ok",
                                "requests": 1, "duration_ms": 1}]),
            )),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // The installation admin may choose the node; one that does not ask is not connected.
    let r = h
        .call(
            "POST",
            &format!(
                "/admin/v1/organizations/{}/capability-tests?node_id=node_nonexistent",
                s.org
            ),
            &s.token,
            &[],
            Some(launch_body(&[&s.qwen], None)),
        )
        .await;
    assert_eq!(r.body["code"], "node_not_connected", "{}", r.body);
}

#[tokio::test]
async fn a_node_that_just_took_a_test_is_busy_before_the_test_is_running() {
    let Some(h) = harness_with_timing(timing()).await else {
        return;
    };
    let s = setup(&h).await;
    let (node_token, _) = register_node(&h, &s.token, "rete-dei-nodi").await;
    assert!(poll(&h, &node_token, 0, true).await.is_none());
    let r = launch(&h, &s, launch_body(&[&s.qwen, &s.gemma], Some(&["tools"]))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let first = r.body["data"][0]["id"].as_str().unwrap().to_string();
    let second = r.body["data"][1]["id"].as_str().unwrap().to_string();
    let job = poll(&h, &node_token, 5, true)
        .await
        .expect("the first test");
    assert_eq!(job["id"], first.as_str());
    // The rounds the poll woke see the test taken.
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The moment between a poll taking a test and writing it `running`, made long: the
    // database does not show the node busy yet, and the dispatcher looks several times.
    // Offered then, the second test would go to a node that asks only without the suite
    // from now on, and expire with node_unavailable.
    let set = |state: &'static str| {
        let (pool, first) = (h.state.pool.clone(), first.clone());
        async move {
            sqlx::query("UPDATE capability_tests SET state = $2 WHERE id = $1")
                .bind(&first)
                .bind(state)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    set("queued").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    set("running").await;

    let deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    while tokio::time::Instant::now() < deadline {
        assert!(poll(&h, &node_token, 1, false).await.is_none());
    }
    assert_eq!(test(&h, &s, &second).await["state"], "queued");
}

#[tokio::test]
async fn a_result_past_its_time_is_refused_before_the_dispatcher_ends_the_test() {
    // A dispatcher that wakes only when told: past its time, the test stays `running`
    // until the next round, and the result is refused by the time alone.
    let Some(h) = harness_with_timing(Timing {
        tick: Duration::from_secs(3600),
        ..timing()
    })
    .await
    else {
        return;
    };
    let s = setup(&h).await;
    let (node_token, _) = register_node(&h, &s.token, "rete-dei-nodi").await;
    assert!(poll(&h, &node_token, 0, true).await.is_none());
    let r = launch(&h, &s, launch_body(&[&s.qwen], Some(&["tools"]))).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let id = r.body["data"][0]["id"].as_str().unwrap().to_string();
    let job = poll(&h, &node_token, 5, true).await.expect("the test");
    assert_eq!(job["id"], id.as_str());
    // The rounds the launch and the poll woke are over before the clock moves.
    tokio::time::sleep(Duration::from_millis(300)).await;
    sqlx::query("UPDATE capability_tests SET expires_at = now() - interval '1 hour' WHERE id = $1")
        .bind(&id)
        .execute(&h.state.pool)
        .await
        .unwrap();

    let r = h
        .call(
            "POST",
            &format!("/distribution/v1/capability-tests/{id}/result"),
            &node_token,
            &[],
            Some(result(
                json!([{"name": "tools", "outcome": "passed", "code": "ok",
                                "requests": 1, "duration_ms": 1}]),
            )),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(test(&h, &s, &id).await["state"], "running");

    // The next round, woken by a poll, ends it.
    assert!(poll(&h, &node_token, 0, true).await.is_none());
    let t = until(&h, &s, &id, "expired").await;
    assert_eq!(t["results"][0]["code"], "expired", "{t}");
}
