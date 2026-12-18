//! Connection tests run by a node (ADR-0035): without a node the control plane runs them;
//! a node that waits for tests takes one, opens the request encrypted for it, runs it and
//! hands back the result; a node that does not take it in time leaves it to the control
//! plane. The node here is played by the test, with the same functions the gateway uses.
//! Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::routing::{get, post};
use axum::{Json, Router};
use common::{Harness, harness};
use lgw_config::secrets::{Jwe, NodeKey};
use lgw_provider_probe::{ProviderTestRequest, Runner};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

/// An Ollama with one chat model.
async fn fake_ollama() -> String {
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async {
                Json(
                    json!({"models": [{"name": "qwen4:35b", "model": "qwen4:35b",
                    "details": {"context_length": 1048576}, "capabilities": ["completion"]}]}),
                )
            }),
        )
        .route(
            "/api/show",
            post(|| async { Json(json!({"capabilities": ["completion"]})) }),
        )
        .route("/api/ps", get(|| async { Json(json!({"models": []})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// One long poll of the node: the job, or `None` after the wait.
async fn take(h: &Harness, node_token: &str, wait: u64) -> Option<Value> {
    let path = format!("/distribution/v1/provider-tests?wait={wait}");
    let r = h.call("GET", &path, node_token, &[], None).await;
    match r.status.as_u16() {
        200 => Some(r.body),
        204 => None,
        s => panic!("{s}: {}", r.body),
    }
}

/// A node that waits for one test, runs it and hands back the result, as the gateway
/// does. It adds a `tested_from` of its own, which the control plane must drop. Returns
/// the job and the request it opened.
fn node_runs_one_test(
    h: &Arc<Harness>,
    node_token: &str,
) -> JoinHandle<(Value, ProviderTestRequest)> {
    let (h, token) = (h.clone(), node_token.to_string());
    tokio::spawn(async move {
        let job = take(&h, &token, 30).await.expect("a test for this node");
        let jwe: Jwe = serde_json::from_value(job["request"].clone()).unwrap();
        let request = ProviderTestRequest::open(&jwe, &NodeKey::from_token(&token)).unwrap();
        let mut outcome = request.run(Runner::Node, None).await;
        outcome["tested_from"] = json!({"kind": "node", "node_id": "node_forged000"});
        let id = job["id"].as_str().unwrap();
        let path = format!("/distribution/v1/provider-tests/{id}/result");
        let r = h.call("POST", &path, &token, &[], Some(outcome)).await;
        assert_eq!(r.status, 204, "{}", r.body);
        (job, request)
    })
}

/// The installation, set up with an admin token and loopback in the egress allowlist:
/// the token and the organization.
async fn installation(h: &Harness) -> (String, String) {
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
    (token, org)
}

/// A node that reads credentials: its token and id.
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

/// Gives a spawned node the time to open its long poll.
async fn until_waiting() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn a_connected_node_runs_the_test_and_the_control_plane_steps_in_when_it_cannot() {
    let ollama = fake_ollama().await;
    let Some(h) = harness().await else { return };
    let h = Arc::new(h);
    let (token, org) = installation(&h).await;
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers"),
            &token,
            &[],
            Some(json!({"name": "Ollama", "family": "ollama", "base_url": ollama})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let test = format!(
        "/admin/v1/organizations/{org}/providers/{}/test",
        r.body["id"].as_str().unwrap()
    );

    // No node yet: the control plane runs the test.
    let r = h.call("POST", &test, &token, &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["models"], json!(["qwen4:35b"]), "{}", r.body);
    assert_eq!(r.body["tested_from"], json!({"kind": "control_plane"}));

    let (node_token, node_id) = register_node(&h, &token, "rete-dei-nodi").await;
    let r = h
        .call(
            "GET",
            "/distribution/v1/provider-tests?wait=0",
            "lgw_node_unknown",
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 401);

    // A node waits for tests: it runs this one, and the installation admin sees which.
    let node = node_runs_one_test(&h, &node_token);
    until_waiting().await;
    let r = h.call("POST", &test, &token, &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["ok"], json!(true), "{}", r.body);
    assert_eq!(r.body["models"], json!(["qwen4:35b"]));
    assert_eq!(
        r.body["tested_from"],
        json!({"kind": "node", "node_id": node_id, "node_name": "rete-dei-nodi"})
    );
    let (job, request) = node.await.unwrap();
    assert!(request.provider_id.is_some() && request.credential.is_none());
    let jwe: Jwe = serde_json::from_value(job["request"].clone()).unwrap();
    assert_eq!(jwe.kids().collect::<Vec<_>>(), [node_id.as_str()]);
    assert!(job["expires_at"].is_string());

    // A result is handed back once, by its node, in the shape of the contract.
    let id = job["id"].as_str().unwrap();
    let result = format!("/distribution/v1/provider-tests/{id}/result");
    let r = h
        .call("POST", &result, &node_token, &[], Some(json!({"ok": true})))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = h
        .call(
            "POST",
            &result,
            &node_token,
            &[],
            Some(json!({"ok": "yes"})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // The node asked recently but does not wait now: after 5 seconds the control plane
    // runs the test itself.
    let started = Instant::now();
    let r = h.call("POST", &test, &token, &[], None).await;
    assert_eq!(
        r.body["tested_from"],
        json!({"kind": "control_plane"}),
        "{}",
        r.body
    );
    assert!(started.elapsed() >= Duration::from_secs(5));

    // A precise node: only one that is connected, and an unknown id gets the same answer.
    let node = node_runs_one_test(&h, &node_token);
    until_waiting().await;
    let r = h
        .call(
            "POST",
            &format!("{test}?node_id={node_id}"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(
        r.body["tested_from"]["node_id"],
        json!(node_id),
        "{}",
        r.body
    );
    node.await.unwrap();
    for other in ["node_0000000000000000", "prv_0000000000000000"] {
        let r = h
            .call(
                "POST",
                &format!("{test}?node_id={other}"),
                &token,
                &[],
                None,
            )
            .await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert_eq!(r.body["code"], "node_not_connected");
    }
}

#[tokio::test]
async fn the_test_before_saving_runs_on_a_node_with_the_checks_of_a_save() {
    let ollama = fake_ollama().await;
    let Some(h) = harness().await else { return };
    let h = Arc::new(h);
    let (token, org) = installation(&h).await;
    let drafts = format!("/admin/v1/organizations/{org}/provider-tests");
    let draft = json!({"name": "vLLM", "family": "vllm", "base_url": "http://10.9.9.9:8000",
        "credential": "draft-token-not-a-secret"});

    // The egress rules apply before any node or connection.
    let r = h.call("POST", &drafts, &token, &[], Some(draft)).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.body["code"], "egress_denied");

    // Nothing is saved; the credential reaches the node, encrypted for it only.
    let (node_token, node_id) = register_node(&h, &token, "nodo").await;
    let node = node_runs_one_test(&h, &node_token);
    until_waiting().await;
    let draft = json!({"name": "Ollama", "family": "ollama", "base_url": ollama,
        "credential": "draft-token-not-a-secret"});
    let r = h.call("POST", &drafts, &token, &[], Some(draft)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["models"], json!(["qwen4:35b"]), "{}", r.body);
    assert_eq!(r.body["tested_from"]["node_id"], json!(node_id));
    let (_, request) = node.await.unwrap();
    assert_eq!(request.provider_id, None);
    assert_eq!(
        request.credential.as_deref(),
        Some("draft-token-not-a-secret")
    );
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/providers"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"], json!([]), "{}", r.body);
}
