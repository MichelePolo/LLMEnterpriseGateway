//! Shared harness of the database tests: a fresh database per test, the control plane
//! app and helpers to call it. Tests run only when `LGW_TEST_DATABASE_URL` points at a
//! server where the user may create databases (CI and `deploy/dev/compose.yaml`).
#![allow(dead_code)]

pub mod oidc;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lgw_config::{Secret, Snapshot};
use lgw_control_plane::crypto::Vault;
use lgw_control_plane::{AppState, MIGRATOR, app, compiler};
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::{Notify, watch};
use tower::ServiceExt;

pub struct Harness {
    pub app: Router,
    pub state: Arc<AppState>,
    pub setup_token: String,
    /// What the binary sends on SIGINT or SIGTERM.
    pub stop: watch::Sender<bool>,
}

pub async fn harness() -> Option<Harness> {
    harness_with_bifrost("http://127.0.0.1:8090").await
}

/// A new, empty database without migrations, or `None` without `LGW_TEST_DATABASE_URL`.
pub async fn empty_database() -> Option<sqlx::PgPool> {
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
    Some(pool)
}

/// A harness whose `GATEWAY_BIFROST_URL` is `bifrost_url` (a fake Bifrost of the test).
pub async fn harness_with_bifrost(bifrost_url: &str) -> Option<Harness> {
    harness_at(bifrost_url, "http://localhost:5173").await
}

/// A harness whose `GATEWAY_PUBLIC_URL` is `public_url`.
pub async fn harness_with_public_url(public_url: &str) -> Option<Harness> {
    harness_at("http://127.0.0.1:8090", public_url).await
}

/// A harness whose capability tests run on `timing` instead of minutes.
pub async fn harness_with_timing(
    timing: lgw_control_plane::capability_tests::Timing,
) -> Option<Harness> {
    harness_full("http://127.0.0.1:8090", "http://localhost:5173", timing).await
}

async fn harness_at(bifrost_url: &str, public_url: &str) -> Option<Harness> {
    harness_full(bifrost_url, public_url, Default::default()).await
}

async fn harness_full(
    bifrost_url: &str,
    public_url: &str,
    timing: lgw_control_plane::capability_tests::Timing,
) -> Option<Harness> {
    let pool = empty_database().await?;
    MIGRATOR.run(&pool).await.unwrap();
    let vault = Vault::new(&Secret::new("integration-test-master-key-000000"));
    let setup_token = compiler::ensure_installation(&pool, &vault)
        .await
        .unwrap()
        .unwrap();
    let (publish, published) = watch::channel(None);
    let (stop, shutdown) = watch::channel(false);
    let state = Arc::new(AppState {
        pool,
        vault,
        compile: Arc::new(Notify::new()),
        published,
        bifrost_url: bifrost_url.into(),
        public_url: public_url.into(),
        oidc: Default::default(),
        shutdown,
        tests: lgw_control_plane::provider_tests::TestHub::with_timing(timing),
        access: Default::default(),
        console: Default::default(),
        retention: Default::default(),
    });
    tokio::spawn(compiler::run(state.clone(), publish));
    tokio::spawn(lgw_control_plane::capability_tests::run(state.clone()));
    Some(Harness {
        app: app(state.clone()),
        state,
        setup_token,
        stop,
    })
}

pub struct Res {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Value,
    pub raw: bytes::Bytes,
}

impl Harness {
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Res {
        self.call_from(None, method, path, token, headers, body)
            .await
    }

    /// A call that arrives on a socket from `peer`, as the binary sees it
    /// (`ConnectInfo`); [`Harness::call`] has no socket address, so no access limit.
    pub async fn call_from(
        &self,
        peer: Option<&str>,
        method: &str,
        path: &str,
        token: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Res {
        let mut req = Request::builder().method(method).uri(path);
        if let Some(peer) = peer {
            let addr: std::net::SocketAddr = peer.parse().unwrap();
            req = req.extension(axum::extract::ConnectInfo(addr));
        }
        if !token.is_empty() {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        for (k, v) in headers {
            req = req.header(*k, v.as_bytes());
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

    pub async fn etag(&self, path: &str, token: &str) -> String {
        let r = self.call("GET", path, token, &[], None).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.headers["etag"].to_str().unwrap().to_string()
    }

    /// Waits until every committed change is in the published snapshot.
    pub async fn settled(&self) -> Snapshot {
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

    pub fn version(&self) -> i64 {
        self.state
            .published
            .borrow()
            .as_ref()
            .map_or(0, |p| p.version)
    }
}
