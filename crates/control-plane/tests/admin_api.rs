//! Admin API and distribution against a real PostgreSQL. Each test gets a fresh database.
//! Runs only when `LGW_TEST_DATABASE_URL` points at a server where the user may create
//! databases (CI and `deploy/dev/compose.yaml` provide one).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lgw_config::{Secret, Snapshot};
use lgw_control_plane::crypto::Vault;
use lgw_control_plane::{AppState, MIGRATOR, app, compiler};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tokio::sync::{Notify, watch};
use tower::ServiceExt;

struct Harness {
    app: Router,
    state: Arc<AppState>,
    setup_token: String,
}

async fn harness() -> Option<Harness> {
    let Ok(url) = std::env::var("LGW_TEST_DATABASE_URL") else {
        eprintln!("LGW_TEST_DATABASE_URL not set: skipping database test");
        return None;
    };
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    let db = format!("lgw_test_{}", uuid::Uuid::new_v4().simple());
    // The name is generated here from a UUID: no input reaches this statement.
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {db}")))
        .execute(&admin)
        .await
        .unwrap();
    let base = url.rsplit_once('/').unwrap().0;
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&format!("{base}/{db}"))
        .await
        .unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    let vault = Vault::new(&Secret::new("integration-test-master-key-000000"));
    let setup_token = compiler::ensure_installation(&pool, &vault)
        .await
        .unwrap()
        .unwrap();
    let (publish, published) = watch::channel(None);
    let state = Arc::new(AppState {
        pool,
        vault,
        compile: Arc::new(Notify::new()),
        published,
        bifrost_url: "http://127.0.0.1:8090".into(),
    });
    tokio::spawn(compiler::run(state.clone(), publish));
    Some(Harness {
        app: app(state.clone()),
        state,
        setup_token,
    })
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    raw: bytes::Bytes,
}

impl Harness {
    async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Res {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {token}"));
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let raw = res.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        Res {
            status,
            headers,
            body,
            raw,
        }
    }

    async fn etag(&self, path: &str, token: &str) -> String {
        let r = self.call("GET", path, token, &[], None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.headers["etag"].to_str().unwrap().to_string()
    }

    /// Waits until every committed change is in the published snapshot.
    async fn settled(&self) -> Snapshot {
        for _ in 0..100 {
            let (pending, stored): (bool, i64) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM config_versions WHERE snapshot_version IS NULL), snapshot_version FROM installation",
            )
            .fetch_one(&self.state.pool)
            .await
            .unwrap();
            if !pending && stored > 0 && self.version() == stored {
                let p = self.state.published.borrow().clone().unwrap();
                return Snapshot::from_json(&p.body).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("snapshot did not settle");
    }

    fn version(&self) -> i64 {
        self.state
            .published
            .borrow()
            .as_ref()
            .map_or(0, |p| p.version)
    }
}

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
