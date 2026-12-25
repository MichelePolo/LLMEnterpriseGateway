//! Admin API and distribution against a real PostgreSQL. Each test gets a fresh database.
//! Runs only when `LGW_TEST_DATABASE_URL` points at a server where the user may create
//! databases (CI and `deploy/dev/compose.yaml` provide one).

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{Harness, harness};
use serde_json::json;
use tower::ServiceExt;

/// Setup, then the configuration of a local model, as an administrator would do it.
async fn configured(h: &Harness) -> (String, String, String, String) {
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "Admin@Example.com"}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let token = r.body["access_token"]["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let org = r.body["organization_id"].as_str().unwrap().to_string();
    let project = r.body["project_id"].as_str().unwrap().to_string();
    // The setup token is single use.
    let again = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "x@example.com"}})),
        )
        .await;
    assert_eq!(again.status, 409);

    // Loopback needs an egress allowlist entry first.
    let provider =
        json!({"name": "ollama", "family": "ollama", "base_url": "http://127.0.0.1:11434"});
    let denied = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers"),
            &token,
            &[],
            Some(provider.clone()),
        )
        .await;
    assert_eq!(
        (denied.status, denied.body["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("egress_denied"))
    );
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
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers"),
            &token,
            &[],
            Some(provider),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["credential"]["configured"], false);
    let prv = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/providers/{prv}/deployments"),
            &token,
            &[],
            Some(json!({"name": "nimble", "upstream_model": "nimble:latest", "capabilities": {"tools": true}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let dep = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/models"),
            &token,
            &[],
            Some(json!({"name": "local-chat", "route": {"strategy": "priority", "targets": [{"deployment_id": dep}]}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    (token, org, project, prv)
}

#[tokio::test]
async fn configuration_reaches_a_signed_snapshot() {
    let Some(h) = harness().await else { return };
    let (token, org, project, prv) = configured(&h).await;

    let keys = format!("/admin/v1/organizations/{org}/projects/{project}/keys");
    let r = h
        .call(
            "POST",
            &keys,
            &token,
            &[("idempotency-key", "k-1")],
            Some(json!({"name": "app"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let secret = r.body["secret"].as_str().unwrap().to_string();
    let key_id = r.body["id"].as_str().unwrap().to_string();
    let v_created: i64 = r.headers["x-gateway-config-version"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    // Same Idempotency-Key, same request: the first result, secret included.
    let again = h
        .call(
            "POST",
            &keys,
            &token,
            &[("idempotency-key", "k-1")],
            Some(json!({"name": "app"})),
        )
        .await;
    assert_eq!(
        (again.status, again.body["secret"].as_str()),
        (StatusCode::CREATED, Some(secret.as_str()))
    );
    let other = h
        .call(
            "POST",
            &keys,
            &token,
            &[("idempotency-key", "k-1")],
            Some(json!({"name": "other"})),
        )
        .await;
    assert_eq!(other.body["code"], "idempotency_key_reused");
    // Another token of the same user never gets the stored result (and its secret):
    // the key is scoped to the access token, so the same request creates a new key.
    let r = h
        .call(
            "POST",
            "/admin/v1/me/access-tokens",
            &token,
            &[],
            Some(json!({"name": "second"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = r.body["secret"].as_str().unwrap().to_string();
    let replay = h
        .call(
            "POST",
            &keys,
            &second,
            &[("idempotency-key", "k-1")],
            Some(json!({"name": "app"})),
        )
        .await;
    assert_eq!(replay.status, 201, "{}", replay.body);
    assert_ne!(replay.body["secret"].as_str(), Some(secret.as_str()));

    let snap = h.settled().await;
    let key = snap.key(&secret).expect("the new key is in the snapshot");
    assert_eq!(key.organization_id, org);
    assert_eq!(snap.models_for(key).len(), 1);
    assert_eq!(
        snap.document.providers[0].base_url.as_deref(),
        Some("http://127.0.0.1:11434")
    );
    assert!(snap.document.sidecars.bifrost.is_none());
    // No secret of any kind is in the snapshot.
    let raw =
        String::from_utf8(h.state.published.borrow().as_ref().unwrap().body.to_vec()).unwrap();
    assert!(!raw.contains(&secret));

    // The organization settings that the nodes apply travel in the snapshot as well.
    assert!(!snap.discloses_deployment(&org));
    let org_path = format!("/admin/v1/organizations/{org}");
    let etag = h.etag(&org_path, &token).await;
    let r = h
        .call(
            "PATCH",
            &org_path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"settings": {"disclose_deployment_header": true}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(h.settled().await.discloses_deployment(&org));

    // The signature verifies with the published public key.
    let pk = h
        .call(
            "GET",
            "/admin/v1/installation/snapshot-signing-key",
            &token,
            &[],
            None,
        )
        .await;
    let public =
        lgw_config::signing::parse_public_key(pk.body["public_key"].as_str().unwrap()).unwrap();
    let published = h.state.published.borrow().clone().unwrap();
    lgw_config::signing::verify(&public, &published.body, &published.signature).unwrap();

    // Writes need If-Match.
    let key_path = format!("{keys}/{key_id}");
    let r = h
        .call("POST", &format!("{key_path}/revoke"), &token, &[], None)
        .await;
    assert_eq!(r.status, 428);
    let r = h
        .call(
            "POST",
            &format!("{key_path}/revoke"),
            &token,
            &[("if-match", "\"99\"")],
            None,
        )
        .await;
    assert_eq!(r.status, 412);
    let before = h.version();
    let etag = h.etag(&key_path, &token).await;
    let r = h
        .call(
            "POST",
            &format!("{key_path}/revoke"),
            &token,
            &[("if-match", &etag)],
            None,
        )
        .await;
    assert_eq!(
        (r.status, r.body["status"].as_str()),
        (StatusCode::OK, Some("revoked"))
    );
    let snap = h.settled().await;
    assert!(i64::try_from(snap.version()).unwrap() > before);
    assert!(
        snap.key(&secret).is_none(),
        "a revoked key leaves the snapshot"
    );

    // Versions and audit recorded every change.
    let versions = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/config/versions"),
            &token,
            &[],
            None,
        )
        .await;
    let latest = versions.body["data"][0]["version"].as_i64().unwrap();
    assert!(latest > v_created);
    let audit = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&action=key.revoked&limit=10"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(audit.body["data"].as_array().unwrap().len(), 1);
    // Filters with a page size, as the console sends them.
    let revoked = h
        .call(
            "GET",
            &format!("{keys}?limit=10&status=revoked"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::OK);
    assert_eq!(revoked.body["data"].as_array().unwrap().len(), 1);

    // A provider still used by a route cannot be deleted.
    let etag = h
        .etag(
            &format!("/admin/v1/organizations/{org}/providers/{prv}"),
            &token,
        )
        .await;
    let r = h
        .call(
            "DELETE",
            &format!("/admin/v1/organizations/{org}/providers/{prv}"),
            &token,
            &[("if-match", &etag)],
            None,
        )
        .await;
    assert_eq!(r.body["code"], "provider_in_use");

    // A destination change needs the credential in the same request.
    let r = h
        .call(
            "PATCH",
            &format!("/admin/v1/organizations/{org}/providers/{prv}"),
            &token,
            &[("if-match", &etag)],
            Some(json!({"base_url": "http://127.0.0.1:11434/v1"})),
        )
        .await;
    assert_eq!(r.body["code"], "credential_destination_changed");
}

#[tokio::test]
async fn nodes_pull_and_propagation_counts_them() {
    let Some(h) = harness().await else { return };
    let (token, org, project, _) = configured(&h).await;
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &token,
            &[],
            Some(json!({"name": "node-1"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let node_token = r.body["token"].as_str().unwrap().to_string();
    let node_id = r.body["id"].as_str().unwrap().to_string();
    let snap = h.settled().await;
    // Registered but never seen: not an active node yet.
    assert_eq!(propagation(&h, &token, &org).await, (0, 0));

    let r = h
        .call(
            "GET",
            "/distribution/v1/snapshot?wait=0",
            &node_token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    let etag = r.headers["etag"].to_str().unwrap().to_string();
    assert_eq!(etag, lgw_config::signing::etag(&r.raw));
    assert!(
        r.headers["x-gateway-snapshot-signature"]
            .to_str()
            .unwrap()
            .starts_with("ed25519=")
    );
    let version = r.headers["x-gateway-snapshot-version"]
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(version, snap.version().to_string());

    // Up to date: 304 after the wait, and the node reports what it applied.
    let r = h
        .call(
            "GET",
            "/distribution/v1/snapshot?wait=1",
            &node_token,
            &[
                ("if-none-match", &etag),
                ("x-gateway-applied-version", &version),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 304);
    let p = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/config/propagation"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(
        (
            p.body["nodes_total"].as_i64(),
            p.body["nodes_applied"].as_i64()
        ),
        (Some(1), Some(1)),
        "{}",
        p.body
    );
    assert!(p.body["last_applied_at"].is_string(), "{}", p.body);

    // A second node that has polled counts until it stops: after 90 seconds without a
    // poll (the idle slot of an lgw installation) it leaves the count.
    let (idle_id, idle_token) = new_node(&h, &token, "node-2").await;
    let r = h
        .call(
            "GET",
            "/distribution/v1/snapshot?wait=0",
            &idle_token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(propagation(&h, &token, &org).await, (2, 1));
    sqlx::query("UPDATE nodes SET last_seen_at = now() - interval '91 seconds' WHERE id = $1")
        .bind(&idle_id)
        .execute(&h.state.pool)
        .await
        .unwrap();
    assert_eq!(propagation(&h, &token, &org).await, (1, 1));

    // A long poll returns as soon as a change is published.
    let waiting = {
        let app = h.app.clone();
        let (t, e) = (node_token.clone(), etag.clone());
        tokio::spawn(async move {
            let req = Request::get("/distribution/v1/snapshot?wait=30")
                .header("authorization", format!("Bearer {t}"))
                .header("if-none-match", e)
                .body(Body::empty())
                .unwrap();
            let started = std::time::Instant::now();
            let res = app.oneshot(req).await.unwrap();
            (res.status(), started.elapsed())
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/projects/{project}/keys"),
            &token,
            &[],
            Some(json!({"name": "late"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let (status, elapsed) = waiting.await.unwrap();
    assert_eq!(status, 200);
    assert!(
        elapsed < Duration::from_secs(5),
        "long poll took {elapsed:?}"
    );

    // A revoked node is refused.
    let r = h
        .call(
            "DELETE",
            &format!("/admin/v1/installation/nodes/{node_id}"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 204);
    let r = h
        .call(
            "GET",
            "/distribution/v1/snapshot?wait=0",
            &node_token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 401);
}

/// `(nodes_total, nodes_applied)` of the current version of `org`.
async fn propagation(h: &Harness, token: &str, org: &str) -> (i64, i64) {
    let p = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/config/propagation"),
            token,
            &[],
            None,
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    (
        p.body["nodes_total"].as_i64().unwrap(),
        p.body["nodes_applied"].as_i64().unwrap(),
    )
}

/// The snapshot published after `before`, once the compiler has run.
async fn published_after(h: &Harness, before: i64) -> lgw_config::Snapshot {
    for _ in 0..100 {
        if h.version() > before {
            return h.settled().await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no snapshot after version {before}");
}

async fn new_node(h: &Harness, token: &str, name: &str) -> (String, String) {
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
    assert_eq!(r.body["reads_credentials"], true);
    (
        r.body["id"].as_str().unwrap().to_string(),
        r.body["token"].as_str().unwrap().to_string(),
    )
}

/// Provider credentials travel in the snapshot sealed for the active nodes (ADR-0032).
#[tokio::test]
async fn provider_credentials_reach_only_the_active_nodes() {
    use lgw_config::secrets::{NodeKey, SecretsError};
    let Some(h) = harness().await else { return };
    let (token, org, _, prv) = configured(&h).await;
    let snap = h.settled().await;
    let (node1, token1) = new_node(&h, &token, "node-1").await;
    // Without credentials there is nothing to seal: the recompiled snapshot is the same.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.version(), snap.version() as i64);
    assert!(snap.document.secrets.is_none());

    let path = format!("/admin/v1/organizations/{org}/providers/{prv}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"credential": "vllm-token", "extra_headers": {"x-tenant": "acme"}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let snap = published_after(&h, snap.version() as i64).await;
    let provider = &snap.document.providers[0];
    assert!(provider.has_credential);
    assert_eq!(provider.extra_headers["x-tenant"], "acme");
    let jwe = snap.document.secrets.clone().unwrap();
    assert_eq!(jwe.kids().collect::<Vec<_>>(), [node1.as_str()]);
    let opened = jwe.open(&NodeKey::from_token(&token1)).unwrap();
    assert_eq!(
        (opened.kid.as_str(), opened.content.credential(&prv)),
        (node1.as_str(), Some("vllm-token"))
    );
    assert!(
        !String::from_utf8_lossy(&h.state.published.borrow().clone().unwrap().body)
            .contains("vllm-token")
    );

    // Compiling again without changes publishes nothing new.
    let version = h.version();
    h.state.config_changed();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.version(), version);

    // A second node is a recipient too; a revoked node no longer is.
    let (node2, token2) = new_node(&h, &token, "node-2").await;
    let snap = published_after(&h, version).await;
    let jwe = snap.document.secrets.clone().unwrap();
    let mut kids = vec![node1.clone(), node2.clone()];
    kids.sort();
    assert_eq!(jwe.kids().collect::<Vec<_>>(), kids);
    assert_eq!(jwe.open(&NodeKey::from_token(&token2)).unwrap().kid, node2);
    let r = h
        .call(
            "DELETE",
            &format!("/admin/v1/installation/nodes/{node1}"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 204);
    let snap = published_after(&h, snap.version() as i64).await;
    let jwe = snap.document.secrets.clone().unwrap();
    assert_eq!(jwe.kids().collect::<Vec<_>>(), [node2.as_str()]);
    assert!(matches!(
        jwe.open(&NodeKey::from_token(&token1)),
        Err(SecretsError::NotRecipient)
    ));
}

#[tokio::test]
async fn a_stopping_control_plane_ends_the_long_polls() {
    let Some(h) = harness().await else { return };
    let (token, _, _, _) = configured(&h).await;
    let r = h
        .call(
            "POST",
            "/admin/v1/installation/nodes",
            &token,
            &[],
            Some(json!({"name": "node-1"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let node_token = r.body["token"].as_str().unwrap().to_string();
    h.settled().await;
    let etag = h
        .etag("/distribution/v1/snapshot?wait=0", &node_token)
        .await;
    let poll = |h: &Harness| {
        let app = h.app.clone();
        let (t, e) = (node_token.clone(), etag.clone());
        async move {
            let req = Request::get("/distribution/v1/snapshot?wait=30")
                .header("authorization", format!("Bearer {t}"))
                .header("if-none-match", e)
                .body(Body::empty())
                .unwrap();
            let started = std::time::Instant::now();
            let res = app.oneshot(req).await.unwrap();
            (res.status(), started.elapsed())
        }
    };

    // A node waiting on an unchanged snapshot gets its 304 as soon as the stop begins,
    // not at the 30 s deadline that would hold the graceful shutdown.
    let waiting = tokio::spawn(poll(&h));
    tokio::time::sleep(Duration::from_millis(200)).await;
    h.stop.send_replace(true);
    let (status, elapsed) = waiting.await.unwrap();
    assert_eq!(status, 304);
    assert!(
        elapsed < Duration::from_secs(5),
        "long poll took {elapsed:?}"
    );

    // One that arrives during the shutdown does not wait at all.
    let (status, elapsed) = poll(&h).await;
    assert_eq!(status, 304);
    assert!(
        elapsed < Duration::from_secs(5),
        "long poll took {elapsed:?}"
    );
}

#[tokio::test]
async fn tenants_and_tokens_are_isolated() {
    let Some(h) = harness().await else { return };
    let (token, org, _, _) = configured(&h).await;
    // A second user with an access token but no membership (members arrive in 6.3).
    sqlx::query("INSERT INTO users (id, email, display_name) VALUES ('usr_outsider01', 'out@example.com', 'out')")
        .execute(&h.state.pool)
        .await
        .unwrap();
    let t = lgw_control_plane::crypto::new_token("lgw_adm_");
    sqlx::query("INSERT INTO access_tokens (id, user_id, name, token_hash, prefix, last_four, expires_at) VALUES ('tok_outsider01', 'usr_outsider01', 't', $1, $2, $3, now() + interval '1 day')")
        .bind(&t.hash)
        .bind(&t.prefix)
        .bind(&t.last_four)
        .execute(&h.state.pool)
        .await
        .unwrap();
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/models"),
            &t.secret,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 404, "another tenant's data is not even visible");
    let r = h
        .call("GET", "/admin/v1/organizations", &t.secret, &[], None)
        .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 0);
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &t.secret,
            &[],
            Some(json!({"name": "mine"})),
        )
        .await;
    assert_eq!(r.status, 403);

    // A token made with a token never outlives it (ADR-0019).
    let r = h
        .call(
            "POST",
            "/admin/v1/me/access-tokens",
            &t.secret,
            &[],
            Some(json!({"name": "child", "expires_in_days": 365})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let child = time::OffsetDateTime::parse(
        r.body["expires_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert!(child < time::OffsetDateTime::now_utc() + time::Duration::days(2));
    // Revoke-all ends every token at once, the calling one included.
    let r = h
        .call("DELETE", "/admin/v1/me/access-tokens", &t.secret, &[], None)
        .await;
    assert_eq!(r.status, 204);
    let r = h.call("GET", "/admin/v1/me", &t.secret, &[], None).await;
    assert_eq!(r.status, 401);

    // Same model name in another organization: allowed, and kept apart in the snapshot.
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &token,
            &[],
            Some(json!({"name": "Second Org"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let org2 = r.body["id"].as_str().unwrap().to_string();
    assert_eq!(r.body["slug"], "second-org");
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org2}/providers"),
            &token,
            &[],
            Some(json!({"name": "a", "family": "anthropic", "credential": "sk-test-not-real"})),
        )
        .await;
    assert_eq!(
        (r.status, r.body["credential"]["last_four"].as_str()),
        (StatusCode::CREATED, Some("real"))
    );
    let prv2 = r.body["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org2}/providers/{prv2}/deployments"),
            &token,
            &[],
            Some(json!({"name": "h", "upstream_model": "claude-haiku-4-5"})),
        )
        .await;
    let dep2 = r.body["id"].as_str().unwrap().to_string();
    // A route cannot target another organization's deployment.
    let foreign: String =
        sqlx::query_scalar("SELECT id FROM deployments WHERE organization_id = $1")
            .bind(&org)
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
    let r = h
        .call("POST", &format!("/admin/v1/organizations/{org2}/models"), &token, &[], Some(json!({"name": "local-chat", "route": {"strategy": "priority", "targets": [{"deployment_id": foreign}]}})))
        .await;
    assert_eq!(r.body["code"], "unknown_deployment");
    let before = h.version();
    let r = h
        .call("POST", &format!("/admin/v1/organizations/{org2}/models"), &token, &[], Some(json!({"name": "local-chat", "route": {"strategy": "priority", "targets": [{"deployment_id": dep2}]}})))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let snap = h.settled().await;
    assert!(i64::try_from(snap.version()).unwrap() > before);
    assert!(snap.model(&org, "local-chat").is_some() && snap.model(&org2, "local-chat").is_some());
    assert!(snap.document.sidecars.bifrost.is_some());
    let raw =
        String::from_utf8(h.state.published.borrow().as_ref().unwrap().body.to_vec()).unwrap();
    assert!(
        !raw.contains("sk-test-not-real"),
        "credentials never enter the snapshot"
    );
}

/// ADR-0031: the limit without contact is an installation setting that reaches the nodes
/// in the snapshot as soon as it is saved, with no organization change.
#[tokio::test]
async fn the_limit_without_contact_reaches_the_nodes() {
    let Some(h) = harness().await else { return };
    let (token, ..) = configured(&h).await;
    assert_eq!(
        h.settled().await.max_disconnected(),
        None,
        "no limit by default"
    );
    let before = h.version();

    let settings = "/admin/v1/installation/settings";
    let etag = h.etag(settings, &token).await;
    let allow = json!([{"cidr_or_host": "127.0.0.1/32", "ports": [11434]}]);
    let short = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            Some(json!({"egress_allowlist": allow, "node_max_disconnected_seconds": 120})),
        )
        .await;
    assert_eq!(
        (short.status, short.body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("validation_failed")),
        "{}",
        short.body
    );
    let r = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            Some(json!({"egress_allowlist": allow, "node_max_disconnected_seconds": 3600})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let mut limit = None;
    for _ in 0..100 {
        if h.version() > before {
            let p = h.state.published.borrow().clone().unwrap();
            limit = lgw_config::Snapshot::from_json(&p.body)
                .unwrap()
                .max_disconnected();
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(limit, Some(Duration::from_secs(3600)));
    let snap = h.settled().await;
    assert_eq!(
        snap.document.providers.len(),
        1,
        "the provider stays allowed"
    );
}

#[tokio::test]
async fn every_signed_in_user_reads_the_gateway_url() {
    let Some(h) = harness().await else { return };
    let (token, ..) = configured(&h).await;
    let access = "/admin/v1/installation/client-access";
    let r = h.call("GET", access, &token, &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({"gateway_url": null}));
    h.settled().await;
    let before = h.version();

    // The PUT replaces the whole document: keep the egress rule `configured` saved.
    let settings = "/admin/v1/installation/settings";
    let current = h.call("GET", settings, &token, &[], None).await;
    let etag = current.headers["etag"].to_str().unwrap().to_string();
    let with = |url: &str| {
        let mut body = current.body.clone();
        body["gateway_url"] = json!(url);
        Some(body)
    };
    let bad = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            with("https://user:pw@llm.example.com"),
        )
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.body);
    let r = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            with("https://LLM.example.com/gw/"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["gateway_url"], "https://llm.example.com/gw");
    assert_eq!(r.body["egress_allowlist"], current.body["egress_allowlist"]);

    // A user without any membership reads it, and still cannot read the settings.
    sqlx::query("INSERT INTO users (id, email, display_name) VALUES ('usr_client0001', 'dev@example.com', 'dev')")
        .execute(&h.state.pool)
        .await
        .unwrap();
    let t = lgw_control_plane::crypto::new_token("lgw_adm_");
    sqlx::query("INSERT INTO access_tokens (id, user_id, name, token_hash, prefix, last_four, expires_at) VALUES ('tok_client0001', 'usr_client0001', 't', $1, $2, $3, now() + interval '1 day')")
        .bind(&t.hash)
        .bind(&t.prefix)
        .bind(&t.last_four)
        .execute(&h.state.pool)
        .await
        .unwrap();
    let r = h.call("GET", access, &t.secret, &[], None).await;
    assert_eq!(r.body, json!({"gateway_url": "https://llm.example.com/gw"}));
    let r = h.call("GET", settings, &t.secret, &[], None).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = h.call("GET", access, "", &[], None).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // The address is not for the nodes: no new snapshot.
    h.settled().await;
    assert_eq!(h.version(), before);
}

/// Names shown in the console, in receipts and in the output of `lgw` refuse control
/// characters and bidirectional controls, which could fake or hide text around them.
#[tokio::test]
async fn names_refuse_control_characters() {
    let Some(h) = harness().await else { return };
    let refused = |r: &common::Res, pointer: &str| {
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
        assert_eq!(r.body["code"], "validation_failed", "{}", r.body);
        assert_eq!(r.body["errors"][0]["pointer"], pointer, "{}", r.body);
    };
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "admin@example.com", "display_name": "Ada\u{202E}nimda"}})),
        )
        .await;
    refused(&r, "/administrator/display_name");
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "admin@example.com"}, "organization_name": "Acme\nInc"})),
        )
        .await;
    refused(&r, "/organization_name");

    let (token, org, _, prv) = configured(&h).await;
    let projects = format!("/admin/v1/organizations/{org}/projects");
    for name in ["Ricerca\u{1b}[2J", "Ricerca\u{2066}", "Ricerca\u{85}"] {
        let r = h
            .call("POST", &projects, &token, &[], Some(json!({"name": name})))
            .await;
        refused(&r, "/name");
    }
    let r = h
        .call(
            "POST",
            &projects,
            &token,
            &[],
            Some(json!({"name": "Café — ufficio 日本"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    let deployments = format!("/admin/v1/organizations/{org}/providers/{prv}/deployments");
    let r = h
        .call(
            "POST",
            &deployments,
            &token,
            &[],
            Some(json!({"name": "nimble\u{7}", "upstream_model": "nimble:latest"})),
        )
        .await;
    refused(&r, "/name");
    let r = h.call("GET", &deployments, &token, &[], None).await;
    let dep = r.body["data"][0]["id"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/models"),
            &token,
            &[],
            Some(
                json!({"name": "other-chat", "display_name": "Other\u{200F}",
                "route": {"strategy": "priority", "targets": [{"deployment_id": dep}]}}),
            ),
        )
        .await;
    refused(&r, "/display_name");
}
