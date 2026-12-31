//! Content rules on the three levels (ADR-0063): what is refused, what each level sees of
//! the levels above, and their place in the snapshot and in the effective settings, against
//! a real PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::{Harness, Res, harness};
use lgw_config::Snapshot;
use lgw_spi::FindingSide;
use serde_json::{Value, json};

struct Setup {
    token: String,
    org: String,
    project: String,
    key: String,
}

impl Setup {
    async fn new(h: &Harness) -> Self {
        let admin = json!({"administrator": {"email": "admin@example.com"}});
        let r = h
            .call("POST", "/admin/v1/setup", &h.setup_token, &[], Some(admin))
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let text = |v: &Value| v.as_str().unwrap().to_string();
        let mut s = Self {
            token: text(&r.body["access_token"]["secret"]),
            org: text(&r.body["organization_id"]),
            project: text(&r.body["project_id"]),
            key: String::new(),
        };
        let keys = format!("{}/keys", s.project_path());
        let r = h
            .call("POST", &keys, &s.token, &[], Some(json!({"name": "app"})))
            .await;
        s.key = text(&r.body["id"]);
        s
    }

    fn org_path(&self) -> String {
        format!("/admin/v1/organizations/{}", self.org)
    }

    fn project_path(&self) -> String {
        format!("{}/projects/{}", self.org_path(), self.project)
    }

    fn key_path(&self) -> String {
        format!("{}/keys/{}", self.project_path(), self.key)
    }

    async fn put(&self, h: &Harness, level: &str, rules: Value) -> Res {
        let path = format!("{level}/guardrails");
        let etag = h.etag(&path, &self.token).await;
        let body = Some(json!({"rules": rules}));
        h.call("PUT", &path, &self.token, &[("if-match", &etag)], body)
            .await
    }

    /// The levels with rules in the snapshot, and how many.
    fn levels(&self, snapshot: &Snapshot) -> Vec<(String, usize)> {
        let sets = snapshot.document.guardrails.iter();
        sets.map(|g| (g.id.clone(), g.rules.len())).collect()
    }
}

fn iban() -> Value {
    json!({"name": "iban", "check": {"type": "detectors", "detectors": ["iban"]},
           "on": ["request"], "action": "local"})
}

fn pattern(p: &str) -> Value {
    json!({"name": "aurora", "check": {"type": "pattern", "pattern": p},
           "on": ["request", "response"], "action": "block"})
}

#[tokio::test]
async fn rules_add_up_along_the_chain_and_reach_the_snapshot() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let (org, project, key) = (s.org_path(), s.project_path(), s.key_path());

    // Nothing set: no rules, and no `guardrails` in the snapshot.
    let r = h
        .call("GET", &format!("{key}/guardrails"), &s.token, &[], None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({"rules": [], "inherited": []}));
    assert!(h.settled().await.document.guardrails.is_empty());

    let r = s.put(&h, &org, json!([iban()])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body, json!({"rules": [iban()], "inherited": []}));
    assert!(r.headers.contains_key("x-gateway-config-version"));
    // The same name on another level is another rule.
    let mut same_name = pattern(r"(?i)\baurora\b");
    same_name["name"] = "iban".into();
    let r = s.put(&h, &project, json!([same_name])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let from_org = json!({"source": {"level": "organization", "id": s.org}, "rule": iban()});
    assert_eq!(
        r.body,
        json!({"rules": [same_name], "inherited": [from_org]})
    );
    let tools = json!({"name": "rm", "check": {"type": "tools", "deny": ["rm"]},
                       "on": ["response"], "action": "flag"});
    let r = s.put(&h, &key, json!([tools])).await;
    let from_project = json!({"source": {"level": "project", "id": s.project}, "rule": same_name});
    assert_eq!(r.body["inherited"], json!([from_org, from_project]));

    let r = h
        .call(
            "GET",
            &format!("{key}/effective-settings"),
            &s.token,
            &[],
            None,
        )
        .await;
    let from_key = json!({"source": {"level": "key", "id": s.key}, "rule": tools});
    assert_eq!(
        r.body["guardrails"],
        json!([from_org, from_project, from_key])
    );

    // The node finds them in the snapshot: the chat of the console has no key.
    let snapshot = h.settled().await;
    let sets = s.levels(&snapshot);
    assert_eq!(sets.len(), 3, "{sets:?}");
    let rules = snapshot.guardrails(&s.org, &s.project, None);
    assert!(rules.looks_at(FindingSide::Request) && rules.looks_at(FindingSide::Response));

    // An empty list clears its level only, and the audit log names the level.
    let r = s.put(&h, &project, json!([])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let sets = s.levels(&h.settled().await);
    assert_eq!(sets, [(s.key.clone(), 1), (s.org.clone(), 1)]);
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_events WHERE action = 'guardrails.updated'")
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
    assert_eq!(events, 4);
}

#[tokio::test]
async fn a_rule_a_node_cannot_run_is_refused() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let org = s.org_path();
    let with = |field: &str, value: Value| {
        let mut rule = iban();
        rule[field] = value;
        json!([rule])
    };
    let cases = [
        (json!([iban(), pattern("(")]), 422, "/rules/1/check/pattern"),
        (json!([pattern("a*")]), 422, "/rules/0/check/pattern"),
        (
            json!([pattern(r"(?:\w{1000}){100}")]),
            422,
            "/rules/0/check/pattern",
        ),
        (json!([iban(), iban()]), 422, "/rules/1/name"),
        (
            json!([pattern(&"a".repeat(513))]),
            400,
            "/rules/0/check/pattern",
        ),
        (with("name", json!("Con Spazi")), 400, "/rules/0/name"),
        (
            with("on", json!(["request", "response"])),
            400,
            "/rules/0/on",
        ),
        (with("on", json!([])), 400, "/rules/0/on"),
        (with("action", json!("redact")), 400, ""),
        (
            with("check", json!({"type": "tools"})),
            400,
            "/rules/0/check",
        ),
        (with("other", json!(1)), 400, ""),
    ];
    for (rules, status, pointer) in cases {
        let r = s.put(&h, &org, rules.clone()).await;
        assert_eq!(r.status, status, "{rules}: {}", r.body);
        let code = if status == 422 {
            "guardrail_invalid"
        } else {
            "validation_failed"
        };
        assert_eq!(r.body["code"], code, "{rules}");
        assert_eq!(r.body["errors"][0]["pointer"], pointer, "{rules}");
    }
    assert!(h.settled().await.document.guardrails.is_empty());

    // Every node compiles the patterns of every level: an organization has a total.
    let patterns = |word: &str, n: usize| -> Value {
        let named = |i| {
            let mut rule = pattern(&format!("{word}{i}"));
            rule["name"] = format!("p{i}").into();
            rule
        };
        (0..n).map(named).collect()
    };
    for (level, (word, n), status) in [
        (&org, ("a", 32), 200),
        (&s.project_path(), ("b", 32), 200),
        (&s.key_path(), ("c", 1), 422),
        // The same patterns again take no more memory.
        (&s.key_path(), ("a", 32), 200),
        (&s.key_path(), ("c", 0), 200),
        (&org, ("a", 31), 200),
        (&s.key_path(), ("c", 1), 200),
        (&org, ("a", 0), 200),
        (&s.project_path(), ("b", 0), 200),
        (&s.key_path(), ("c", 0), 200),
    ] {
        let r = s.put(&h, level, patterns(word, n)).await;
        assert_eq!(r.status, status, "{level} {word} {n}: {}", r.body);
    }

    // Without the current ETag nothing is overwritten.
    let path = format!("{org}/guardrails");
    let body = json!({"rules": [iban()]});
    let r = h
        .call("PUT", &path, &s.token, &[], Some(body.clone()))
        .await;
    assert_eq!(r.body["code"], "if_match_required", "{}", r.body);
    let etag = h.etag(&path, &s.token).await;
    assert_eq!(s.put(&h, &org, json!([iban()])).await.status, 200);
    let r = h
        .call("PUT", &path, &s.token, &[("if-match", &etag)], Some(body))
        .await;
    assert_eq!(r.body["code"], "stale_etag", "{}", r.body);
}

/// Rotating a key must not be a way to lose its rules; a revoked key takes its own away.
#[tokio::test]
async fn a_rotated_key_keeps_its_rules() {
    let Some(h) = harness().await else { return };
    let s = Setup::new(&h).await;
    let key = s.key_path();
    assert_eq!(s.put(&h, &key, json!([iban()])).await.status, 200);
    let etag = h.etag(&key, &s.token).await;
    let headers = [("if-match", etag.as_str())];
    let r = h
        .call("POST", &format!("{key}/rotate"), &s.token, &headers, None)
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let new = r.body["id"].as_str().unwrap().to_string();
    let path = format!("{}/keys/{new}/guardrails", s.project_path());
    let r = h.call("GET", &path, &s.token, &[], None).await;
    assert_eq!(r.body["rules"], json!([iban()]), "{}", r.body);
    let mut both = vec![(s.key.clone(), 1), (new.clone(), 1)];
    both.sort();
    assert_eq!(s.levels(&h.settled().await), both);

    let etag = h.etag(&key, &s.token).await;
    let headers = [("if-match", etag.as_str())];
    let r = h
        .call("POST", &format!("{key}/revoke"), &s.token, &headers, None)
        .await;
    assert!(r.status.is_success(), "{}", r.body);
    assert_eq!(s.levels(&h.settled().await), [(new, 1)]);
}
