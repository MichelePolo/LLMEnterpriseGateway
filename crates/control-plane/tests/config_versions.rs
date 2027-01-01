//! Content, comparison and rollback of the configuration versions (ADR-0066), against a real
//! PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::{Harness, Res, harness};
use lgw_control_plane::api::mcp_catalog::record_reading;
use lgw_control_plane::config_document;
use serde_json::{Value, json};
use time::OffsetDateTime;

const SCHEMA: &str =
    include_str!("../../../spec/schemas/configuration/0.1/configuration.schema.json");
const SECRET: &str = "sk-proof-0123456789";

struct Setup {
    token: String,
    org: String,
    project: String,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string()
}

/// The entry of a resource in a list of the plan or of a comparison.
fn entry<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|c| c["resource_id"] == id)
        .unwrap_or(&Value::Null)
}

/// The field of a resource in such a list, as (before, after).
fn field(list: &Value, id: &str, name: &str) -> Option<(Value, Value)> {
    entry(list, id)["fields"]
        .as_array()?
        .iter()
        .find(|f| f["field"] == name)
        .map(|f| (f["before"].clone(), f["after"].clone()))
}

fn ids(list: &Value) -> Vec<String> {
    let all = list.as_array().unwrap().iter();
    all.map(|c| text(&c["resource_id"])).collect()
}

impl Setup {
    /// An organization that may reach loopback.
    async fn new(h: &Harness) -> Self {
        let admin = json!({"administrator": {"email": "admin@example.com"}});
        let r = h
            .call("POST", "/admin/v1/setup", &h.setup_token, &[], Some(admin))
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let s = Self {
            token: text(&r.body["access_token"]["secret"]),
            org: text(&r.body["organization_id"]),
            project: text(&r.body["project_id"]),
        };
        s.allow(h, json!([{"cidr_or_host": "127.0.0.0/8"}])).await;
        s
    }

    async fn allow(&self, h: &Harness, list: Value) {
        let path = "/admin/v1/installation/settings";
        let mut settings = h.call("GET", path, &self.token, &[], None).await.body;
        settings["egress_allowlist"] = list;
        let etag = h.etag(path, &self.token).await;
        let headers = [("if-match", etag.as_str())];
        let r = h
            .call("PUT", path, &self.token, &headers, Some(settings))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }

    fn path(&self, rest: &str) -> String {
        format!("/admin/v1/organizations/{}{rest}", self.org)
    }

    async fn get(&self, h: &Harness, rest: &str) -> Res {
        h.call("GET", &self.path(rest), &self.token, &[], None)
            .await
    }

    async fn create(&self, h: &Harness, rest: &str, body: Value) -> Value {
        let r = h
            .call("POST", &self.path(rest), &self.token, &[], Some(body))
            .await;
        assert!(r.status.is_success(), "{rest}: {}", r.body);
        r.body
    }

    /// A write with the current ETag.
    async fn write(&self, h: &Harness, method: &str, rest: &str, body: Option<Value>) -> Value {
        let path = self.path(rest);
        let etag = h.etag(&path, &self.token).await;
        let headers = [("if-match", etag.as_str())];
        let r = h.call(method, &path, &self.token, &headers, body).await;
        assert!(r.status.is_success(), "{method} {rest}: {}", r.body);
        r.body
    }

    async fn patch(&self, h: &Harness, rest: &str, body: Value) -> Value {
        self.write(h, "PATCH", rest, Some(body)).await
    }

    async fn version(&self, h: &Harness) -> i64 {
        let r = self.get(h, "/config/versions?limit=1").await;
        r.body["data"][0]["version"].as_i64().unwrap()
    }

    async fn rollback(&self, h: &Harness, to: i64, dry_run: bool) -> Res {
        let etag = format!("\"{}\"", self.version(h).await);
        let path = self.path(&format!("/config/versions/{to}/rollback?dry_run={dry_run}"));
        let headers = [
            ("if-match", etag.as_str()),
            ("x-gateway-change-reason", "la rotta era già rotta"),
        ];
        h.call("POST", &path, &self.token, &headers, None).await
    }

    /// The plan, then the rollback, which must do what the plan said.
    async fn go_back(&self, h: &Harness, to: i64) -> Value {
        let current = self.version(h).await;
        let plan = self.rollback(h, to, true).await;
        assert_eq!(plan.status, 200, "{}", plan.body);
        assert_eq!(plan.body["valid"], true, "{}", plan.body);
        assert_eq!(self.version(h).await, current, "a plan changes nothing");
        let done = self.rollback(h, to, false).await;
        assert_eq!(done.status, 201, "{}", done.body);
        assert_eq!(done.body["new_version"], current + 1);
        assert_eq!(
            done.headers["x-gateway-config-version"],
            (current + 1).to_string().as_str()
        );
        let (mut a, mut b) = (plan.body, done.body.clone());
        for plan in [&mut a, &mut b] {
            let fields = plan.as_object_mut().unwrap();
            fields.remove("dry_run");
            fields.remove("new_version");
        }
        assert_eq!(a, b, "the plan and the rollback say the same");
        done.body
    }

    async fn export(&self, h: &Harness, version: i64) -> Value {
        let r = self
            .get(h, &format!("/config/export?version={version}"))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }

    async fn provider(
        &self,
        h: &Harness,
        name: &str,
        port: u16,
        credential: Option<&str>,
    ) -> String {
        let mut body = json!({"name": name, "family": "ollama",
            "base_url": format!("http://127.0.0.1:{port}")});
        if let Some(c) = credential {
            body["credential"] = json!(c);
        }
        text(&self.create(h, "/providers", body).await["id"])
    }

    async fn deployment(&self, h: &Harness, provider: &str, name: &str) -> String {
        let body = json!({"name": name, "upstream_model": name});
        let path = format!("/providers/{provider}/deployments");
        text(&self.create(h, &path, body).await["id"])
    }

    async fn model(&self, h: &Harness, name: &str, deployment: &str) -> String {
        text(&self.create(h, "/models", model(name, deployment)).await["id"])
    }
}

fn route(deployment: &str) -> Value {
    json!({"strategy": "priority", "targets": [{"deployment_id": deployment}]})
}

fn model(name: &str, deployment: &str) -> Value {
    json!({"name": name, "route": route(deployment)})
}

fn iban() -> Value {
    json!({"name": "iban", "check": {"type": "detectors", "detectors": ["iban"]},
           "on": ["request"], "action": "local"})
}

fn assert_valid(doc: &Value) {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let v = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = v
        .iter_errors(doc)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}\n{doc:#}");
}

/// An MCP server with one approved tool and approved instructions.
async fn mcp_server(h: &Harness, s: &Setup, name: &str) -> String {
    let body = json!({"name": name, "url": "http://127.0.0.1:9/mcp", "on_premises": true,
        "credential": SECRET, "project_ids": [s.project], "elicitation": true});
    let id = text(&s.create(h, "/mcp-servers", body).await["id"]);
    let outcome = json!({"ok": true, "protocol": "2025-11-25", "instructions": "Be brief.",
        "tools": [{"name": "search", "description": "d", "inputSchema": {"type": "object"}}]});
    let mut tx = h.state.pool.begin().await.unwrap();
    record_reading(&mut tx, &id, &outcome, "node", OffsetDateTime::now_utc())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let catalog = s.get(h, &format!("/mcp-servers/{id}/catalog")).await.body;
    let items: Vec<Value> = catalog["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!({"kind": e["kind"], "key": e["key"], "digest": e["digest"]}))
        .collect();
    assert_eq!(items.len(), 1, "{catalog}");
    let body = json!({"items": items,
        "instructions_digest": catalog["instructions"]["digest"]});
    s.create(h, &format!("/mcp-servers/{id}/catalog/approve"), body)
        .await;
    id
}

#[tokio::test]
async fn a_version_keeps_the_configuration_without_secrets_or_keys() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, Some(SECRET)).await;
    let deployment = s.deployment(&h, &provider, "qwen").await;
    let model = s.model(&h, "assistant", &deployment).await;
    mcp_server(&h, &s, "docs").await;
    s.create(
        &h,
        "/policies",
        json!({"name": "p", "language": "cedar", "enabled": false,
            "source": "forbid (principal, action, resource);"}),
    )
    .await;
    s.create(
        &h,
        "/price-lists",
        json!({"name": "2027", "effective_from": "2027-01-01T00:00:00+02:00",
            "entries": [{"deployment_id": deployment, "currency": "USD", "input_per_mtok": "1.5"}]}),
    )
    .await;
    sqlx::query(
        "INSERT INTO identity_providers (id, organization_id, kind, display_name, issuer, client_id,
            client_secret_enc, client_secret_last_four, scopes, allowed_email_domains)
         VALUES ('idp_1', $1, 'google', 'Google', 'https://accounts.google.com', 'c', $2, '6789',
            '[\"openid\"]', '[\"example.com\"]')",
    )
    .bind(&s.org)
    .bind(SECRET.as_bytes())
    .execute(&h.state.pool)
    .await
    .unwrap();
    let project = format!("/projects/{}", s.project);
    let limits = json!({"budget": {"amount": {"amount": "10", "currency": "USD"}, "period": "day"},
        "rate_limits": [{"metric": "requests", "limit": 5, "window_seconds": 60}]});
    s.write(&h, "PUT", "/limits", Some(limits)).await;
    let logging = json!({"mode": "sampled", "sample_percent": 2.5});
    s.write(&h, "PUT", "/logging-policy", Some(logging)).await;
    let rules = json!({"rules": [iban()]});
    s.write(&h, "PUT", &format!("{project}/guardrails"), Some(rules))
        .await;

    let version = s.version(&h).await;
    let doc = s.export(&h, version).await;
    assert_valid(&doc);
    assert_eq!(doc["source_version"], version);
    let all = doc.to_string();
    for hidden in [
        SECRET,
        "6789",
        "credential_enc",
        "last_four",
        "client_secret",
    ] {
        assert!(!all.contains(hidden), "{hidden} in {all}");
    }
    let r = &doc["resources"];
    assert_eq!(r["providers"][&provider]["has_credential"], true);
    assert_eq!(
        r["models"][&model]["route"]["targets"][0]["deployment_id"],
        deployment.as_str()
    );
    let server = r["mcp_servers"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert!(text(&server["approved"]["tool"]["search"]).starts_with("sha256:"));
    assert!(text(&server["approved"]["instructions"]).starts_with("sha256:"));
    let list = r["price_lists"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(list["effective_from"], "2026-12-31T22:00:00Z");

    // A change of a key is a version with the same content: the audit says what it was.
    let keys = format!("{project}/keys");
    let key = text(&s.create(&h, &keys, json!({"name": "app"})).await["id"]);
    let after = s.version(&h).await;
    assert_eq!(after, version + 1);
    assert_eq!(s.export(&h, after).await["resources"], *r);
    assert!(!s.export(&h, after).await.to_string().contains(&key));
    let digests: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT document_digest) FROM config_versions WHERE version IN ($1, $2)",
    )
    .bind(version)
    .bind(after)
    .fetch_one(&h.state.pool)
    .await
    .unwrap();
    assert_eq!(digests, 1);
}

#[tokio::test]
async fn two_versions_are_compared_and_old_ones_have_no_content() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let first = s.version(&h).await;
    let path = format!("/providers/{provider}");
    s.patch(
        &h,
        &path,
        json!({"name": "box 2", "timeouts": {"total_ms": 5000}}),
    )
    .await;
    let last = s.version(&h).await;
    let r = s
        .get(&h, &format!("/config/versions/{last}/diff?against={first}"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["from_version"], first);
    assert_eq!(r.body["to_version"], last);
    assert_eq!(
        r.body["patch"],
        json!([
            {"op": "replace", "path": format!("/resources/providers/{provider}/name"), "value": "box 2"},
            {"op": "replace", "path": format!("/resources/providers/{provider}/timeouts/total_ms"),
             "value": 5000},
        ])
    );
    let changes = &r.body["changes"];
    assert_eq!(ids(changes), [provider.as_str()]);
    assert_eq!(changes[0]["action"], "updated");
    assert_eq!(
        field(changes, &provider, "/timeouts/total_ms"),
        Some((json!(900_000), json!(5000)))
    );

    // A version from before the contents were kept.
    sqlx::query("UPDATE config_versions SET document_digest = NULL WHERE version <= $1")
        .bind(last)
        .execute(&h.state.pool)
        .await
        .unwrap();
    let r = s.get(&h, &format!("/config/versions/{first}")).await;
    assert_eq!(r.body["has_content"], false);
    for rest in [
        format!("/config/versions/{last}/diff?against={first}"),
        format!("/config/export?version={first}"),
    ] {
        let r = s.get(&h, &rest).await;
        assert_eq!(r.status, 409, "{rest}: {}", r.body);
        assert_eq!(r.body["code"], "version_without_content");
    }
    let r = s.rollback(&h, first, true).await;
    assert_eq!(r.body["code"], "version_without_content", "{}", r.body);
    let r = s.get(&h, "/config/export?version=9999").await;
    assert_eq!(r.status, 404);

    // At startup the current version gets its content, and only that one.
    config_document::ensure_current(&h.state.pool)
        .await
        .unwrap();
    let r = s.get(&h, "/config/versions").await;
    let kept: Vec<bool> = r.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["has_content"].as_bool().unwrap())
        .collect();
    assert!(kept[0] && !kept[1..].contains(&true), "{kept:?}");
    assert_eq!(s.get(&h, "/config/export").await.status, 200);
}

#[tokio::test]
async fn a_broken_route_goes_back_and_reaches_the_nodes() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let good = s.deployment(&h, &provider, "good").await;
    let bad = s.deployment(&h, &provider, "bad").await;
    let model = s.model(&h, "assistant", &good).await;
    let before = s.version(&h).await;
    s.patch(
        &h,
        &format!("/models/{model}"),
        json!({"route": route(&bad)}),
    )
    .await;
    let broken = s.version(&h).await;
    let targets = |snapshot: &lgw_config::Snapshot| {
        let m = &snapshot.document.models[0];
        m.route.targets[0].deployment_id.clone()
    };
    assert_eq!(targets(&h.settled().await), bad);

    let plan = s.go_back(&h, before).await;
    assert_eq!(ids(&plan["changes"]), [model.as_str()]);
    let (was, is) = field(&plan["changes"], &model, "/route/targets").unwrap();
    assert_eq!(was[0]["deployment_id"], bad.as_str());
    assert_eq!(is[0]["deployment_id"], good.as_str());
    for empty in [
        "protections",
        "disabled",
        "detached_credentials",
        "not_restored",
        "changed_keys",
    ] {
        assert_eq!(plan[empty], json!([]), "{empty}");
    }
    assert_eq!(targets(&h.settled().await), good);

    // One new version that says where it comes from, one audit event, the history intact.
    let now = s.version(&h).await;
    assert_eq!(now, broken + 1);
    let v = s.get(&h, &format!("/config/versions/{now}")).await.body;
    assert_eq!(v["rolled_back_from"], before);
    assert_eq!(v["reason"], "la rotta era già rotta");
    assert_eq!(
        v["changes"],
        json!([{"action": "updated", "resource_type": "logical_model", "resource_id": model}])
    );
    assert_eq!(
        s.export(&h, now).await["resources"],
        s.export(&h, before).await["resources"]
    );
    let r = h
        .call(
            "GET",
            "/admin/v1/audit-events?action=config.rolled_back",
            &s.token,
            &[],
            None,
        )
        .await;
    let events = r.body["data"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["details"]["from_version"], before);
    assert_eq!(events[0]["details"]["resources"], v["changes"]);

    // Nothing more to do: a plan says so, a rollback is refused.
    let r = s.rollback(&h, before, true).await;
    assert_eq!((r.status.as_u16(), &r.body["changes"]), (200, &json!([])));
    let r = s.rollback(&h, before, false).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.body["code"], "nothing_to_roll_back");

    // A rollback is undone by another one.
    s.go_back(&h, broken).await;
    assert_eq!(targets(&h.settled().await), bad);
}

#[tokio::test]
async fn a_credential_never_goes_to_another_destination() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let keyed = s.provider(&h, "keyed", 11434, Some(SECRET)).await;
    let open = s.provider(&h, "open", 11434, None).await;
    let same = s.provider(&h, "same", 11434, Some(SECRET)).await;
    let deployment = s.deployment(&h, &keyed, "qwen").await;
    let model = s.model(&h, "assistant", &deployment).await;
    let server = mcp_server(&h, &s, "docs").await;
    let before = s.version(&h).await;

    let moved = json!({"base_url": "http://127.0.0.1:11435", "credential": "sk-new-0000"});
    s.patch(&h, &format!("/providers/{keyed}"), moved).await;
    let moved = json!({"base_url": "http://127.0.0.1:11435", "credential": null});
    s.patch(&h, &format!("/providers/{open}"), moved).await;
    let rotated = json!({"name": "other name", "credential": "sk-new-0000"});
    s.patch(&h, &format!("/providers/{same}"), rotated).await;
    let moved = json!({"url": "http://127.0.0.1:10/mcp", "credential": "new"});
    s.patch(&h, &format!("/mcp-servers/{server}"), moved).await;

    let plan = s.go_back(&h, before).await;
    let mut detached = ids(&plan["detached_credentials"]);
    detached.sort();
    let mut expected = vec![keyed.clone(), server.clone()];
    expected.sort();
    assert_eq!(detached, expected);
    assert_eq!(
        entry(&plan["disabled"], &keyed)["reason"],
        "destination_changed"
    );
    assert_eq!(
        entry(&plan["disabled"], &server)["reason"],
        "destination_changed"
    );
    assert_eq!(ids(&plan["unroutable_models"]), [model.as_str()]);
    // What a credential was is not in a version: the plan says it did not come back.
    let lost = field(&plan["not_restored"], &keyed, "/has_credential");
    assert_eq!(lost, Some((json!(false), json!(true))));

    let p = s.get(&h, &format!("/providers/{keyed}")).await.body;
    assert_eq!(p["base_url"], "http://127.0.0.1:11434");
    assert_eq!(p["enabled"], false);
    assert_eq!(p["credential"]["configured"], false);
    assert_eq!(p["credential"]["last_four"], Value::Null);
    // Without a credential then and now, there is none to protect.
    let p = s.get(&h, &format!("/providers/{open}")).await.body;
    assert_eq!(p["base_url"], "http://127.0.0.1:11434");
    assert_eq!(p["enabled"], true);
    // The same destination keeps the credential it has now.
    let p = s.get(&h, &format!("/providers/{same}")).await.body;
    assert_eq!(p["name"], "same");
    assert_eq!(p["enabled"], true);
    assert_eq!(p["credential"]["last_four"], "0000");
    let m = s.get(&h, &format!("/mcp-servers/{server}")).await.body;
    assert_eq!(m["url"], "http://127.0.0.1:9/mcp");
    assert_eq!(m["enabled"], false);
    assert_eq!(m["credential"]["configured"], false);
    // The sealed bytes are gone, not only hidden.
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM providers WHERE id = $1 AND credential_enc IS NOT NULL)
              + (SELECT count(*) FROM mcp_servers WHERE id = $2 AND credential_enc IS NOT NULL)",
    )
    .bind(&keyed)
    .bind(&server)
    .fetch_one(&h.state.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn what_came_later_is_turned_off_or_deleted() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let box1 = s.provider(&h, "box", 11434, None).await;
    let qwen = s.deployment(&h, &box1, "qwen").await;
    let before = s.version(&h).await;

    let later = s.provider(&h, "later", 11435, Some(SECRET)).await;
    let gemma = s.deployment(&h, &box1, "gemma").await;
    let model = s.model(&h, "assistant", &qwen).await;
    let server = mcp_server(&h, &s, "docs").await;
    let policy = json!({"name": "p", "language": "cedar",
        "source": "forbid (principal, action, resource) when { context.stream };"});
    let policy = text(&s.create(&h, "/policies", policy).await["id"]);
    let limits = json!({"rate_limits": [{"metric": "requests", "limit": 5, "window_seconds": 60}]});
    s.write(&h, "PUT", "/limits", Some(limits)).await;
    let logging = json!({"mode": "metadata_only"});
    s.write(&h, "PUT", "/logging-policy", Some(logging)).await;
    s.write(&h, "PUT", "/guardrails", Some(json!({"rules": [iban()]})))
        .await;
    let latest = s.version(&h).await;

    let plan = s.go_back(&h, before).await;
    let mut off = ids(&plan["disabled"]);
    off.sort();
    let mut expected = vec![later.clone(), gemma.clone(), server.clone()];
    expected.sort();
    assert_eq!(off, expected);
    assert_eq!(entry(&plan["disabled"], &later)["reason"], "created_later");
    assert_eq!(plan["detached_credentials"], json!([]));
    assert_eq!(entry(&plan["changes"], &model)["action"], "deleted");
    // Every protection that goes away is told apart from the rest.
    let gone: Vec<(String, String)> = plan["protections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (text(&c["resource_type"]), text(&c["action"])))
        .collect();
    let deleted = |t: &str| (t.to_string(), "deleted".to_string());
    assert_eq!(
        gone,
        [
            deleted("access_policy"),
            deleted("limits"),
            deleted("logging_policy"),
            deleted("guardrails")
        ]
    );
    assert_eq!(s.get(&h, &format!("/models/{model}")).await.status, 404);
    assert_eq!(s.get(&h, &format!("/policies/{policy}")).await.status, 404);
    let p = s.get(&h, &format!("/providers/{later}")).await.body;
    assert_eq!(p["enabled"], false);
    assert_eq!(p["credential"]["configured"], true, "kept to go forward");
    assert_valid(&s.export(&h, s.version(&h).await).await);

    // Going forward again brings everything back, with the same ids and the credential.
    let plan = s.go_back(&h, latest).await;
    assert_eq!(plan["disabled"], json!([]));
    assert_eq!(plan["not_restored"], json!([]), "{plan:#}");
    assert_eq!(
        s.export(&h, s.version(&h).await).await["resources"],
        s.export(&h, latest).await["resources"]
    );
    assert_eq!(s.get(&h, &format!("/models/{model}")).await.status, 200);
}

#[tokio::test]
async fn a_deleted_resource_comes_back_with_its_id_and_without_accesses() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let keyed = s.provider(&h, "keyed", 11434, Some(SECRET)).await;
    let open = s.provider(&h, "open", 11434, None).await;
    let d1 = s.deployment(&h, &keyed, "qwen").await;
    let d2 = s.deployment(&h, &open, "gemma").await;
    let m1 = s.model(&h, "one", &d1).await;
    let m2 = s.model(&h, "two", &d2).await;
    let server = mcp_server(&h, &s, "docs").await;
    let before = s.version(&h).await;
    for rest in [
        format!("/models/{m1}"),
        format!("/models/{m2}"),
        format!("/providers/{keyed}"),
        format!("/providers/{open}"),
        format!("/mcp-servers/{server}"),
    ] {
        s.write(&h, "DELETE", &rest, None).await;
    }

    let plan = s.go_back(&h, before).await;
    let mut off = ids(&plan["disabled"]);
    off.sort();
    let mut expected = vec![keyed.clone(), server.clone()];
    expected.sort();
    assert_eq!(off, expected, "the open provider needs nothing more");
    assert_eq!(entry(&plan["disabled"], &keyed)["reason"], "recreated");
    assert_eq!(ids(&plan["unroutable_models"]), [m1.as_str()]);
    let m = s.get(&h, &format!("/models/{m2}")).await.body;
    assert_eq!(m["route"]["targets"][0]["deployment_id"], d2.as_str());
    let m = s.get(&h, &format!("/mcp-servers/{server}")).await.body;
    assert_eq!(m["enabled"], false);
    assert_eq!(m["project_ids"], json!([]));
    assert_eq!(m["all_projects"], false);
    assert_eq!(m["elicitation"], false);
    assert_eq!(m["elements"]["approved"], 0);
    assert!(field(&plan["not_restored"], &server, "/project_ids").is_some());
    assert!(field(&plan["not_restored"], &server, "/approved/tool").is_some());
}

#[tokio::test]
async fn closed_accesses_stay_closed_and_the_plan_lists_them() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    sqlx::query(
        "INSERT INTO identity_providers (id, organization_id, kind, display_name, issuer, client_id,
            client_secret_enc, client_secret_last_four, scopes, allowed_email_domains)
         VALUES ('idp_1', $1, 'google', 'Google', 'https://accounts.google.com', 'c', '\\x00', '0000',
            '[\"openid\"]', '[\"example.com\"]')",
    )
    .bind(&s.org)
    .execute(&h.state.pool)
    .await
    .unwrap();
    let server = mcp_server(&h, &s, "docs").await;
    let keys = format!("/projects/{}/keys", s.project);
    let key = text(&s.create(&h, &keys, json!({"name": "leaked"})).await["id"]);
    let quiet = text(&s.create(&h, &keys, json!({"name": "quiet"})).await["id"]);
    let box1 = s.provider(&h, "box", 11434, None).await;
    let before = s.version(&h).await;

    let etag = h.etag(&s.path(&format!("{keys}/{key}")), &s.token).await;
    let path = s.path(&format!("{keys}/{key}/revoke"));
    let r = h
        .call("POST", &path, &s.token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let catalog = s
        .get(&h, &format!("/mcp-servers/{server}/catalog"))
        .await
        .body;
    let item = &catalog["elements"][0];
    let withdrawn = json!({"items": [{"kind": item["kind"], "key": item["key"]}]});
    s.create(
        &h,
        &format!("/mcp-servers/{server}/catalog/revoke"),
        withdrawn,
    )
    .await;
    let fewer = json!({"project_ids": [], "elicitation": false, "timeout_ms": 5000});
    s.patch(&h, &format!("/mcp-servers/{server}"), fewer).await;
    sqlx::query("UPDATE identity_providers SET enabled = false WHERE id = 'idp_1'")
        .execute(&h.state.pool)
        .await
        .unwrap();
    s.patch(
        &h,
        "",
        json!({"settings": {"members_can_create_keys": false}}),
    )
    .await;
    s.patch(
        &h,
        &format!("/providers/{box1}"),
        json!({"name": "renamed"}),
    )
    .await;

    let plan = s.go_back(&h, before).await;
    let kept = &plan["not_restored"];
    assert_eq!(
        field(kept, "idp_1", "/enabled"),
        Some((json!(false), json!(true)))
    );
    assert_eq!(
        field(kept, &s.org, "/settings/members_can_create_keys"),
        Some((json!(false), json!(true)))
    );
    assert!(field(kept, &server, "/project_ids").is_some());
    assert!(field(kept, &server, "/approved/tool").is_some());
    assert_eq!(field(kept, &server, "/timeout_ms"), None, "restored");
    let changed = plan["changed_keys"].as_array().unwrap();
    assert_eq!(plan["changed_keys_total"], 1);
    assert_eq!(changed[0]["id"], key.as_str());
    assert_eq!(changed[0]["status"], "revoked");
    assert_ne!(changed[0]["id"], quiet.as_str());

    let k = s.get(&h, &format!("{keys}/{key}")).await.body;
    assert_eq!(k["status"], "revoked");
    let m = s.get(&h, &format!("/mcp-servers/{server}")).await.body;
    assert_eq!(m["timeout_ms"], 60_000);
    assert_eq!(
        (&m["elicitation"], &m["project_ids"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(m["elements"]["approved"], 0);
}

#[tokio::test]
async fn one_problem_and_nothing_changes() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let qwen = s.deployment(&h, &provider, "qwen").await;
    let model = s.model(&h, "assistant", &qwen).await;
    let server = mcp_server(&h, &s, "docs").await;
    let before = s.version(&h).await;
    s.write(&h, "DELETE", &format!("/models/{model}"), None)
        .await;
    s.write(&h, "DELETE", &format!("/providers/{provider}"), None)
        .await;
    s.write(&h, "DELETE", &format!("/mcp-servers/{server}"), None)
        .await;
    mcp_server(&h, &s, "docs").await;
    // Loopback is no longer allowed: the provider cannot come back, nor what stands on it.
    s.allow(&h, json!([])).await;

    let current = s.version(&h).await;
    let plan = s.rollback(&h, before, true).await;
    assert_eq!(plan.status, 200, "{}", plan.body);
    assert_eq!(plan.body["valid"], false);
    let codes: Vec<(String, String)> = plan.body["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (text(&p["resource_id"]), text(&p["code"])))
        .collect();
    let expected = [
        (provider.clone(), "egress_denied".to_string()),
        (qwen.clone(), "unknown_provider".into()),
        (model.clone(), "unknown_deployment".into()),
        (server.clone(), "egress_denied".into()),
    ];
    assert_eq!(codes, expected);
    let r = s.rollback(&h, before, false).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.body["code"], "rollback_refused");
    assert_eq!(r.body["plan"]["problems"], plan.body["problems"]);
    assert_eq!(s.version(&h).await, current);
    assert_eq!(s.get(&h, &format!("/models/{model}")).await.status, 404);

    // With the address allowed again, the name of the MCP server is still taken.
    s.allow(&h, json!([{"cidr_or_host": "127.0.0.0/8"}])).await;
    let plan = s.rollback(&h, before, true).await.body;
    assert_eq!(plan["problems"].as_array().unwrap().len(), 1, "{plan}");
    assert_eq!(plan["problems"][0]["code"], "mcp_server_name_taken");
}

#[tokio::test]
async fn names_can_be_exchanged_and_limits_of_a_later_state_do_not_matter() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let qwen = s.deployment(&h, &provider, "qwen").await;
    let (a, b) = (s.model(&h, "a", &qwen).await, s.model(&h, "b", &qwen).await);
    // The organization was tightened under its project: a state that a single save of the
    // project would refuse.
    let limit = |n: u32| json!({"budget": {"amount": {"amount": n.to_string(), "currency": "USD"}, "period": "day"}});
    let project = format!("/projects/{}/limits", s.project);
    s.write(&h, "PUT", &project, Some(limit(100))).await;
    s.write(&h, "PUT", "/limits", Some(limit(10))).await;
    let before = s.version(&h).await;
    for (id, name) in [(&a, "c"), (&b, "a"), (&a, "b")] {
        s.patch(&h, &format!("/models/{id}"), json!({"name": name}))
            .await;
    }
    s.patch(
        &h,
        &format!("/models/{a}"),
        json!({"project_ids": [s.project]}),
    )
    .await;
    s.write(&h, "PUT", &project, Some(json!({}))).await;

    let plan = s.go_back(&h, before).await;
    assert_eq!(s.get(&h, &format!("/models/{a}")).await.body["name"], "a");
    assert_eq!(s.get(&h, &format!("/models/{b}")).await.body["name"], "b");
    let r = s.get(&h, &project).await.body;
    assert_eq!(r["budget"]["amount"]["amount"], "100");
    // Who may use a model is a protection; the rest of the model is not.
    assert!(field(&plan["protections"], &a, "/project_ids").is_some());
    assert!(field(&plan["changes"], &a, "/name").is_some());
    assert!(field(&plan["changes"], &a, "/project_ids").is_none());
}

#[tokio::test]
async fn a_rollback_needs_the_current_version_and_an_administrator() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let before = s.version(&h).await;
    s.patch(&h, &format!("/providers/{provider}"), json!({"name": "x"}))
        .await;
    let path = s.path(&format!("/config/versions/{before}/rollback?dry_run=false"));
    let r = h.call("POST", &path, &s.token, &[], None).await;
    assert_eq!(r.status, 428);
    let stale = format!("\"{before}\"");
    let headers = [("if-match", stale.as_str())];
    let r = h.call("POST", &path, &s.token, &headers, None).await;
    assert_eq!(r.status, 412);

    // Without `dry_run` nothing is applied.
    let current = s.version(&h).await;
    let etag = format!("\"{current}\"");
    let bare = s.path(&format!("/config/versions/{before}/rollback"));
    let headers = [("if-match", etag.as_str())];
    let r = h.call("POST", &bare, &s.token, &headers, None).await;
    assert_eq!((r.status.as_u16(), &r.body["dry_run"]), (200, &json!(true)));
    assert_eq!(s.version(&h).await, current);

    sqlx::query("UPDATE memberships SET role = 'auditor' WHERE organization_id = $1")
        .bind(&s.org)
        .execute(&h.state.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET installation_admin = false")
        .execute(&h.state.pool)
        .await
        .unwrap();
    let r = h.call("POST", &path, &s.token, &headers, None).await;
    assert_eq!(r.status, 403, "{}", r.body);
    for rest in [
        format!("/config/versions/{current}/diff?against={before}"),
        "/config/export".to_string(),
    ] {
        assert_eq!(s.get(&h, &rest).await.status, 403, "{rest}");
    }
}

#[tokio::test]
async fn a_rollback_and_the_other_writes_wait_for_each_other() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let provider = s.provider(&h, "box", 11434, None).await;
    let qwen = s.deployment(&h, &provider, "qwen").await;
    let model = s.model(&h, "assistant", &qwen).await;
    let before = s.version(&h).await;
    for round in 0..8 {
        let name = json!({"name": format!("name-{round}")});
        let model = format!("/models/{model}");
        let provider = format!("/providers/{provider}");
        let (a, b) = (s.path(&model), s.path(&provider));
        let any = [("if-match", "*")];
        let back = s.path(&format!("/config/versions/{before}/rollback?dry_run=false"));
        let (x, y, z) = tokio::join!(
            h.call("PATCH", &a, &s.token, &any, Some(name.clone())),
            h.call("PATCH", &b, &s.token, &any, Some(name.clone())),
            h.call("POST", &back, &s.token, &any, None),
        );
        assert_eq!(
            (x.status.as_u16(), y.status.as_u16()),
            (200, 200),
            "{} {}",
            x.body,
            y.body
        );
        assert!(matches!(z.status.as_u16(), 201 | 409), "{}", z.body);
        assert!(
            z.status == 201 || z.body["code"] == "nothing_to_roll_back",
            "{}",
            z.body
        );
    }
    let current = s.version(&h).await;
    let mut conn = h.state.pool.acquire().await.unwrap();
    let kept = config_document::load(&mut conn, &s.org, current)
        .await
        .unwrap();
    let now = config_document::build(&mut conn, &s.org).await.unwrap();
    assert_eq!(kept, now, "the last version is what the tables have");
}

#[tokio::test]
async fn the_audit_of_a_key_says_before_and_after() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let keys = format!("/projects/{}/keys", s.project);
    let created = s.create(&h, &keys, json!({"name": "app"})).await;
    let key = text(&created["id"]);
    s.patch(&h, &format!("{keys}/{key}"), json!({"name": "app 2"}))
        .await;
    let limits = json!({"rate_limits": [{"metric": "requests", "limit": 5, "window_seconds": 60}]});
    s.write(
        &h,
        "PUT",
        &format!("{keys}/{key}/limits"),
        Some(limits.clone()),
    )
    .await;
    s.write(
        &h,
        "PUT",
        &format!("{keys}/{key}/logging-policy"),
        Some(json!({"retention_days": 7})),
    )
    .await;
    s.write(
        &h,
        "PUT",
        &format!("{keys}/{key}/guardrails"),
        Some(json!({"rules": [iban()]})),
    )
    .await;
    s.write(&h, "PUT", "/limits", Some(limits.clone())).await;
    let path = s.path(&format!("{keys}/{key}/rotate"));
    let etag = h.etag(&s.path(&format!("{keys}/{key}")), &s.token).await;
    let r = h
        .call(
            "POST",
            &path,
            &s.token,
            &[("if-match", &etag)],
            Some(json!({})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let (new, secret) = (text(&r.body["id"]), text(&r.body["secret"]));
    let path = s.path(&format!("{keys}/{new}/revoke"));
    let etag = h.etag(&s.path(&format!("{keys}/{new}")), &s.token).await;
    let r = h
        .call("POST", &path, &s.token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let r = h
        .call(
            "GET",
            "/admin/v1/audit-events?limit=100",
            &s.token,
            &[],
            None,
        )
        .await;
    let events = r.body["data"].as_array().unwrap();
    let details = |action: &str, id: &str| {
        let e = events
            .iter()
            .find(|e| e["action"] == action && e["resource"]["id"] == id);
        e.unwrap_or_else(|| panic!("{action} {id}"))["details"].clone()
    };
    let change = |f: &str, before: Value, after: Value| json!({"field": f, "before": before, "after": after});
    let has = |d: &Value, c: Value| d["changes"].as_array().unwrap().contains(&c);
    assert!(has(
        &details("key.created", &key),
        change("/name", Value::Null, json!("app"))
    ));
    assert_eq!(
        details("key.updated", &key)["changes"],
        json!([change("/name", json!("app"), json!("app 2"))])
    );
    assert!(has(
        &details("limits.updated", &key),
        change("/rate_limits", json!([]), limits["rate_limits"].clone())
    ));
    assert!(has(
        &details("logging_policy.updated", &key),
        change("/retention_days", Value::Null, json!(7))
    ));
    assert!(has(
        &details("guardrails.updated", &key),
        change("/rules", json!([]), json!([iban()]))
    ));
    // The settings of the other levels are in the content of the version.
    assert_eq!(details("limits.updated", &s.org), Value::Null);
    let rotated = details("key.rotated", &new);
    assert!(has(
        &rotated,
        change("/rotated_from", Value::Null, json!(key))
    ));
    assert_eq!(rotated["replaced_key"]["id"], key.as_str());
    assert!(has(
        &rotated["replaced_key"],
        change("/status", json!("active"), json!("expiring"))
    ));
    assert_eq!(
        details("key.revoked", &new)["changes"],
        json!([change("/status", json!("active"), json!("revoked"))])
    );
    let all = r.body.to_string();
    for hidden in [
        text(&created["secret"]),
        secret,
        "key_hash".into(),
        "last_four".into(),
    ] {
        assert!(!all.contains(&hidden));
    }
}

/// The configuration tables with their columns: `+` in the document, `-` left out on purpose.
/// A new table or column fails this test until someone decides: then it goes in
/// `config_document`, in the JSON Schema and, if a version brings it back, in the rollback.
const CONFIGURATION: [(&str, &str); 12] = [
    (
        "organizations",
        "+id +name +slug +status +allowed_email_domains +settings -is_default -config_version",
    ),
    (
        "projects",
        "+id +name +slug +description +status -is_default",
    ),
    (
        "providers",
        "+id +name +family +base_url +on_premises +credential_enc +extra_headers +default_context_window +timeouts +enabled -credential_last_four -credential_updated_at",
    ),
    (
        "deployments",
        "+id +provider_id +name +upstream_model +capability_overrides +remote_execution +enabled",
    ),
    ("logical_models", "+id +name +body"),
    (
        "access_policies",
        "+id +name +description +language +source +enabled",
    ),
    (
        "limit_sets",
        "+level +target_id +budget +rate_limits -project_id -api_key_id",
    ),
    (
        "logging_policies",
        "+level +target_id +policy -project_id -api_key_id",
    ),
    (
        "guardrail_sets",
        "+level +target_id +rules -project_id -api_key_id",
    ),
    (
        "price_lists",
        "+id +name +effective_from +currency +entries",
    ),
    (
        "identity_providers",
        "+id +kind +display_name +issuer +client_id +client_secret_enc +scopes +allowed_email_domains +group_role_mappings +enabled -client_secret_last_four -client_secret_updated_at -created_by_installation_admin",
    ),
    (
        "mcp_servers",
        "+id +name +url +credential_header +credential_enc +on_premises +all_projects +project_ids +elicitation +timeout_ms +enabled +instructions_approved -credential_last_four -credential_updated_at -last_read -protocol -instructions_declared -read_due_at",
    ),
];

/// Tables that are not configuration, or that a version leaves out (ADR-0066).
const OUTSIDE: &str = "_sqlx_migrations access_tokens api_keys audit_events capability_tests
    config_documents config_versions directories directory_group_members directory_groups
    directory_tokens directory_users idempotency_keys installation invitations login_requests
    mcp_calls mcp_daily mcp_elements mcp_hourly memberships node_applications nodes
    observed_capabilities organization_data_keys organization_members payloads project_members
    receipt_keys sessions snapshots usage_daily usage_event_ids usage_events usage_hourly
    user_identities users";

#[tokio::test]
async fn every_configuration_column_is_in_the_document_or_left_out_on_purpose() {
    let Some(h) = harness().await else { return };
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text FROM pg_attribute a
         JOIN pg_class c ON c.oid = a.attrelid
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND NOT c.relispartition AND a.attnum > 0 AND NOT a.attisdropped",
    )
    .fetch_all(&h.state.pool)
    .await
    .unwrap();
    assert!(!columns.is_empty());
    for (table, column) in &columns {
        if OUTSIDE.split_whitespace().any(|t| t == table) {
            continue;
        }
        let Some((_, known)) = CONFIGURATION.iter().find(|(t, _)| t == table) else {
            panic!("{table}: is it configuration? See ADR-0066");
        };
        // The same in every table: not configuration.
        let common = ["organization_id", "revision", "created_at", "updated_at"];
        let listed = known.split(' ').any(|c| &c[1..] == column);
        assert!(
            listed || common.contains(&column.as_str()),
            "{table}.{column}: in the document or left out? See ADR-0066"
        );
    }
    for (table, known) in CONFIGURATION {
        for column in known.split(' ') {
            let found = columns.iter().any(|(t, c)| t == table && *c == column[1..]);
            assert!(found, "{table}.{column} is gone");
        }
    }
}
