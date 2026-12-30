//! Receipt keys of the nodes (ADR-0061) against a real PostgreSQL: registration with a
//! proof of possession, state at each snapshot request, rotation, revocation and the public
//! key set.

mod common;

use std::sync::OnceLock;
use std::time::Duration;

use common::{Harness, Res, harness};
use ed25519_dalek::SigningKey;
use lgw_config::signed_receipt::{RECEIPT_SCHEMA, encode_key, registration_proof, thumbprint};
use lgw_control_plane::crypto::random_bytes;
use serde_json::{Value, json};

const REGISTER: &str = "/distribution/v1/receipt-key";
const KEYS: &str = "/admin/v1/installation/receipt-keys";
const PUBLIC: &str = "/admin/v1/receipt-keys";
const NODES: &str = "/admin/v1/installation/nodes";

/// The first administrator's token.
async fn admin(h: &Harness) -> String {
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
    h.settled().await;
    r.body["access_token"]["secret"].as_str().unwrap().into()
}

/// `(id, token)` of a new node.
async fn node(h: &Harness, admin: &str, name: &str) -> (String, String) {
    let r = h
        .call("POST", NODES, admin, &[], Some(json!({"name": name})))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["receipt_key"], Value::Null);
    assert_eq!(r.body["receipt_key_rotation_requested"], false);
    h.settled().await;
    (
        r.body["id"].as_str().unwrap().into(),
        r.body["token"].as_str().unwrap().into(),
    )
}

fn new_key() -> (SigningKey, String) {
    let key = SigningKey::from_bytes(&random_bytes::<32>());
    let kid = thumbprint(&key.verifying_key());
    (key, kid)
}

async fn register(h: &Harness, token: &str, key: &SigningKey) -> Res {
    let proof = registration_proof(key, token);
    h.call("PUT", REGISTER, token, &[], Some(json!({"proof": proof})))
        .await
}

/// What the node reads about `kid` with its next snapshot.
async fn status(h: &Harness, token: &str, kid: &str) -> Option<String> {
    let r = h
        .call(
            "GET",
            "/distribution/v1/snapshot?wait=0",
            token,
            &[("x-gateway-receipt-key", kid)],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.headers
        .get("x-gateway-receipt-key-status")
        .map(|v| v.to_str().unwrap().to_string())
}

/// The public key set, checked against its schema, without login.
async fn key_set(h: &Harness) -> Vec<Value> {
    static V: OnceLock<jsonschema::Validator> = OnceLock::new();
    let r = h.call("GET", PUBLIC, "", &[], None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.headers["content-type"], "application/jwk-set+json");
    assert_eq!(r.headers["cache-control"], "public, max-age=60");
    let v = V.get_or_init(|| {
        let schema: Value = serde_json::from_str(RECEIPT_SCHEMA).unwrap();
        jsonschema::validator_for(&json!({"$defs": schema["$defs"], "$ref": "#/$defs/KeySet"}))
            .unwrap()
    });
    assert!(v.is_valid(&r.body), "{}", r.body);
    r.body["keys"].as_array().unwrap().clone()
}

fn find<'a>(keys: &'a [Value], kid: &str) -> &'a Value {
    keys.iter()
        .find(|k| k["kid"] == kid)
        .unwrap_or_else(|| panic!("{kid} not in {keys:?}"))
}

/// Actions, actors and reasons of the audit events about receipt keys, oldest first.
async fn audit(h: &Harness) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT action, actor->>'type', reason FROM audit_events
         WHERE action LIKE 'receipt_key.%' ORDER BY id",
    )
    .fetch_all(&h.state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_node_registers_its_key_only_with_proof_of_possession() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (id, token) = node(&h, &admin, "alpha").await;
    let (_, other) = node(&h, &admin, "beta").await;
    let (key, kid) = new_key();
    assert!(key_set(&h).await.is_empty());

    let proof = |t: &str| Some(json!({"proof": registration_proof(&key, t)}));
    let r = h.call("PUT", REGISTER, "", &[], proof(&token)).await;
    assert_eq!(r.status, 401);
    let r = h.call("PUT", REGISTER, &admin, &[], proof(&admin)).await;
    assert_eq!(r.status, 401, "an administrator is not a node");
    for body in [
        json!({}),
        json!([]),
        json!({"proof": "a.b.c", "node_id": id}),
    ] {
        let r = h.call("PUT", REGISTER, &token, &[], Some(body)).await;
        assert_eq!(r.body["code"], "validation_failed", "{}", r.body);
    }
    // A proof stolen from another node, or no proof at all. The answer never says why.
    for proof in [
        registration_proof(&key, &other),
        "a.b.c".into(),
        "A".repeat(3000),
    ] {
        let r = h
            .call("PUT", REGISTER, &token, &[], Some(json!({"proof": proof})))
            .await;
        assert_eq!(r.status, 422, "{}", r.body);
        assert_eq!(r.body["code"], "receipt_key_proof_invalid");
        assert!(!r.raw.windows(9).any(|w| w == b"malformed"), "{}", r.body);
    }
    assert!(key_set(&h).await.is_empty());

    assert_eq!(register(&h, &token, &key).await.status, 204);
    // Again: nothing changes, in the audit log either.
    assert_eq!(register(&h, &token, &key).await.status, 204);
    assert_eq!(
        audit(&h).await,
        [("receipt_key.registered".into(), "node".into(), None)]
    );
    let r = h.call("GET", NODES, &admin, &[], None).await;
    assert_eq!(r.body["data"][0]["id"], id.as_str());
    assert_eq!(r.body["data"][0]["receipt_key"]["kid"], kid.as_str());
    assert!(r.body["data"][0]["receipt_key"]["registered_at"].is_string());
    assert_eq!(r.body["data"][1]["receipt_key"], Value::Null);

    let keys = key_set(&h).await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0]["x"], encode_key(&key.verifying_key()));
    assert_eq!(keys[0]["kid"], kid.as_str());
    let public = keys[0].to_string();
    assert!(
        !public.contains(&id) && !public.contains("alpha"),
        "the public set does not name the nodes: {public}"
    );
}

#[tokio::test]
async fn a_rotation_retires_the_old_key_when_the_new_one_is_registered() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (id, token) = node(&h, &admin, "alpha").await;
    let (_, other) = node(&h, &admin, "beta").await;
    let (old, old_kid) = new_key();
    let (new, new_kid) = new_key();

    // Without a key named there is no state; a key never seen is to be registered.
    let r = h
        .call("GET", "/distribution/v1/snapshot?wait=0", &token, &[], None)
        .await;
    assert!(!r.headers.contains_key("x-gateway-receipt-key-status"));
    assert_eq!(status(&h, &token, "not a kid").await, None);
    assert_eq!(
        status(&h, &token, &old_kid).await.as_deref(),
        Some("unknown")
    );
    assert_eq!(register(&h, &token, &old).await.status, 204);
    assert_eq!(
        status(&h, &token, &old_kid).await.as_deref(),
        Some("active")
    );

    let rotate = format!("{NODES}/{id}/receipt-key/rotate");
    let reason = [("x-gateway-change-reason", "yearly")];
    for _ in 0..2 {
        let r = h.call("POST", &rotate, &admin, &reason, None).await;
        assert_eq!(r.status, 202, "{}", r.body);
        assert_eq!(r.body["id"], id.as_str());
        assert_eq!(r.body["receipt_key_rotation_requested"], true);
        assert_eq!(r.body["receipt_key"]["kid"], old_kid.as_str());
    }
    assert_eq!(
        status(&h, &token, &old_kid).await.as_deref(),
        Some("rotate")
    );
    // The old key is active until the node registers another.
    assert!(find(&key_set(&h).await, &old_kid).get("exp").is_none());
    // Repeating the old registration does not end the rotation.
    assert_eq!(register(&h, &token, &old).await.status, 204);
    assert_eq!(
        status(&h, &token, &old_kid).await.as_deref(),
        Some("rotate")
    );

    assert_eq!(register(&h, &token, &new).await.status, 204);
    assert_eq!(
        status(&h, &token, &new_kid).await.as_deref(),
        Some("active")
    );
    assert_eq!(
        status(&h, &token, &old_kid).await.as_deref(),
        Some("retired")
    );
    // Another node that names this key has a copied data directory.
    assert_eq!(
        status(&h, &other, &new_kid).await.as_deref(),
        Some("retired")
    );
    let keys = key_set(&h).await;
    assert_eq!(keys[0]["kid"], new_kid.as_str(), "newest first");
    assert!(keys[0].get("exp").is_none());
    let retired = find(&keys, &old_kid);
    assert!(retired["exp"].as_i64() >= retired["iat"].as_i64());
    assert!(retired.get("revoked").is_none());

    // Neither a retired key nor another node's comes back.
    for (t, key) in [(&token, &old), (&other, &old), (&other, &new)] {
        let r = register(&h, t, key).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert_eq!(r.body["code"], "receipt_key_refused");
    }
    assert_eq!(
        audit(&h).await,
        [
            ("receipt_key.registered".into(), "node".into(), None),
            (
                "receipt_key.rotation_requested".into(),
                "user".into(),
                Some("yearly".into())
            ),
            (
                "receipt_key.registered".into(),
                "node".into(),
                Some(format!("replaces {old_kid}"))
            ),
        ]
    );
}

#[tokio::test]
async fn a_revoked_key_never_comes_back() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (id, token) = node(&h, &admin, "alpha").await;
    let (key, kid) = new_key();
    assert_eq!(register(&h, &token, &key).await.status, 204);

    let revoke = |kid: &str| format!("{KEYS}/{kid}/revoke");
    let body = |reason: &str| Some(json!({ "reason": reason }));
    for bad in [
        body("superseded"),
        Some(json!({})),
        Some(json!({"reason": "compromised", "note": "x"})),
    ] {
        let r = h.call("POST", &revoke(&kid), &admin, &[], bad).await;
        assert_eq!(r.body["code"], "validation_failed", "{}", r.body);
    }
    for unknown in ["short", new_key().1.as_str()] {
        let r = h
            .call("POST", &revoke(unknown), &admin, &[], body("compromised"))
            .await;
        assert_eq!(r.status, 404, "{}", r.body);
    }

    // A rotation asked before the theft was known does not count after the revocation.
    let rotate = format!("{NODES}/{id}/receipt-key/rotate");
    let r = h.call("POST", &rotate, &admin, &[], None).await;
    assert_eq!(r.status, 202, "{}", r.body);
    let why = [("x-gateway-change-reason", "laptop stolen")];
    let r = h
        .call("POST", &revoke(&kid), &admin, &why, body("compromised"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["status"], "revoked");
    assert_eq!(r.body["revocation_reason"], "compromised");
    assert!(r.body["retired_at"].is_string(), "{}", r.body);
    // Again, with another reason: nothing changes.
    let again = h
        .call("POST", &revoke(&kid), &admin, &[], body("unspecified"))
        .await;
    assert_eq!((again.status.as_u16(), again.body), (200, r.body));

    let keys = key_set(&h).await;
    assert_eq!(find(&keys, &kid)["revoked"]["reason"], "compromised");
    assert!(
        !keys[0].to_string().contains("laptop"),
        "the free text stays in the audit log"
    );
    assert_eq!(status(&h, &token, &kid).await.as_deref(), Some("retired"));
    assert_eq!(register(&h, &token, &key).await.status, 409);
    // Nor does a fresh one take its place: whoever copied the key may hold the token too.
    let r = register(&h, &token, &new_key().0).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.body["code"], "receipt_key_refused");
    assert_eq!(key_set(&h).await.len(), 1);

    // The way back is a rotation. The key it replaces can still be revoked after.
    let r = h.call("POST", &rotate, &admin, &[], None).await;
    assert_eq!(r.body["receipt_key"], Value::Null, "{}", r.body);
    assert_eq!(status(&h, &token, &kid).await.as_deref(), Some("rotate"));
    let (second, second_kid) = new_key();
    assert_eq!(register(&h, &token, &second).await.status, 204);
    let (third, _) = new_key();
    assert_eq!(register(&h, &token, &third).await.status, 204);
    // Retired yesterday: the revocation does not move that date.
    sqlx::query(
        "UPDATE receipt_keys SET registered_at = registered_at - interval '2 days',
            retired_at = retired_at - interval '1 day' WHERE kid = $1",
    )
    .bind(&second_kid)
    .execute(&h.state.pool)
    .await
    .unwrap();
    let retired_at = find(&key_set(&h).await, &second_kid)["exp"].clone();
    let r = h
        .call(
            "POST",
            &revoke(&second_kid),
            &admin,
            &[],
            body("unspecified"),
        )
        .await;
    assert_eq!(r.body["status"], "revoked", "{}", r.body);
    assert_eq!(find(&key_set(&h).await, &second_kid)["exp"], retired_at);
    // An old key revoked late does not stop a node whose last one is good.
    assert_eq!(register(&h, &token, &new_key().0).await.status, 204);
    let revoked: Vec<_> = audit(&h)
        .await
        .into_iter()
        .filter(|a| a.0 == "receipt_key.revoked")
        .collect();
    assert_eq!(
        revoked,
        [
            (
                "receipt_key.revoked".into(),
                "user".into(),
                Some("laptop stolen".into())
            ),
            ("receipt_key.revoked".into(), "user".into(), None),
        ]
    );
}

#[tokio::test]
async fn revoking_a_node_retires_its_key() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (id, token) = node(&h, &admin, "alpha").await;
    let (key, kid) = new_key();
    assert_eq!(register(&h, &token, &key).await.status, 204);
    let r = h
        .call("DELETE", &format!("{NODES}/{id}"), &admin, &[], None)
        .await;
    assert_eq!(r.status, 204);
    let keys = key_set(&h).await;
    assert!(find(&keys, &kid)["exp"].is_i64(), "{keys:?}");
    assert!(find(&keys, &kid).get("revoked").is_none());
    assert_eq!(register(&h, &token, &new_key().0).await.status, 401);
    let rotate = format!("{NODES}/{id}/receipt-key/rotate");
    let r = h.call("POST", &rotate, &admin, &[], None).await;
    assert_eq!(r.status, 409);
    assert_eq!(r.body["code"], "node_revoked");
    let unknown = format!("{NODES}/node_unknown0001/receipt-key/rotate");
    let r = h.call("POST", &unknown, &admin, &[], None).await;
    assert_eq!(r.status, 404);
}

/// The state is read when the answer leaves: a node that is waiting does not sign for
/// another poll with a key revoked meanwhile.
#[tokio::test]
async fn a_change_during_the_long_poll_is_in_its_answer() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (_, token) = node(&h, &admin, "alpha").await;
    let (key, kid) = new_key();
    assert_eq!(register(&h, &token, &key).await.status, 204);
    let etag = h
        .state
        .published
        .borrow()
        .as_ref()
        .unwrap()
        .etag
        .to_string();
    let headers = [
        ("if-none-match", etag.as_str()),
        ("x-gateway-receipt-key", kid.as_str()),
    ];
    let poll = h.call(
        "GET",
        "/distribution/v1/snapshot?wait=1",
        &token,
        &headers,
        None,
    );
    let revoke = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let r = h
            .call(
                "POST",
                &format!("{KEYS}/{kid}/revoke"),
                &admin,
                &[],
                Some(json!({"reason": "compromised"})),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    };
    let (r, ()) = tokio::join!(poll, revoke);
    assert_eq!(r.status, 304);
    assert_eq!(r.headers["x-gateway-receipt-key-status"], "retired");
}

/// One key per node and one node per key, whatever arrives at the same time.
#[tokio::test]
async fn concurrent_registrations_leave_one_active_key() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (_, a) = node(&h, &admin, "alpha").await;
    let (_, b) = node(&h, &admin, "beta").await;
    // Two nodes, one copied key.
    let (shared, _) = new_key();
    let (r1, r2) = tokio::join!(register(&h, &a, &shared), register(&h, &b, &shared));
    let mut got = [r1.status.as_u16(), r2.status.as_u16()];
    got.sort_unstable();
    assert_eq!(got, [204, 409]);
    // One token, four keys: two processes started with it.
    let keys: Vec<_> = (0..4).map(|_| new_key().0).collect();
    let all = tokio::join!(
        register(&h, &a, &keys[0]),
        register(&h, &a, &keys[1]),
        register(&h, &a, &keys[2]),
        register(&h, &a, &keys[3]),
    );
    for r in [all.0, all.1, all.2, all.3] {
        assert_eq!(r.status, 204, "{}", r.body);
    }
    let active: Vec<i64> = sqlx::query_scalar(
        "SELECT count(*) FILTER (WHERE retired_at IS NULL) FROM receipt_keys GROUP BY node_id",
    )
    .fetch_all(&h.state.pool)
    .await
    .unwrap();
    assert!(active.iter().all(|n| *n <= 1), "{active:?}");
    let backwards: i64 =
        sqlx::query_scalar("SELECT count(*) FROM receipt_keys WHERE retired_at < registered_at")
            .fetch_one(&h.state.pool)
            .await
            .unwrap();
    assert_eq!(backwards, 0, "no key is retired before it was registered");
}

#[tokio::test]
async fn only_an_installation_administrator_sees_and_changes_the_keys() {
    let Some(h) = harness().await else { return };
    let admin = admin(&h).await;
    let (id, token) = node(&h, &admin, "alpha").await;
    let (other_id, other) = node(&h, &admin, "beta").await;
    let mut kids = Vec::new();
    for t in [&token, &token, &other] {
        let (key, kid) = new_key();
        assert_eq!(register(&h, t, &key).await.status, 204);
        kids.push(kid);
    }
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
    let rotate = format!("{NODES}/{id}/receipt-key/rotate");
    let revoke = format!("{KEYS}/{}/revoke", kids[1]);
    let reason = Some(json!({"reason": "compromised"}));
    for (caller, expected) in [("", 401), (token.as_str(), 401), (t.secret.as_str(), 403)] {
        let r = h.call("GET", KEYS, caller, &[], None).await;
        assert_eq!(r.status, expected, "list: {}", r.body);
        let r = h.call("POST", &rotate, caller, &[], None).await;
        assert_eq!(r.status, expected, "rotate: {}", r.body);
        let r = h.call("POST", &revoke, caller, &[], reason.clone()).await;
        assert_eq!(r.status, expected, "revoke: {}", r.body);
    }

    // Newest first, one page at a time, and the keys of one node.
    let mut seen = Vec::new();
    let mut cursor = String::new();
    loop {
        let r = h
            .call("GET", &format!("{KEYS}?limit=1{cursor}"), &admin, &[], None)
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        for k in r.body["data"].as_array().unwrap() {
            seen.push((
                k["kid"].as_str().unwrap().to_string(),
                k["node_name"].as_str().unwrap().to_string(),
                k["status"].as_str().unwrap().to_string(),
            ));
        }
        match r.body["next_cursor"].as_str() {
            Some(c) => cursor = format!("&cursor={c}"),
            None => break,
        }
    }
    let row = |i: usize, n: &str, s: &str| (kids[i].clone(), n.to_string(), s.to_string());
    assert_eq!(
        seen,
        [
            row(2, "beta", "active"),
            row(1, "alpha", "active"),
            row(0, "alpha", "retired"),
        ]
    );
    let r = h
        .call(
            "GET",
            &format!("{KEYS}?node_id={other_id}"),
            &admin,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1, "{}", r.body);
    assert_eq!(r.body["data"][0]["node_id"], other_id.as_str());
}
