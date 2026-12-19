//! The client address behind trusted proxies (ADR-0040, ADR-0041) and the access limits of
//! login and setup, through the router as the binary serves it, against a real
//! PostgreSQL. Runs only with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use common::harness;
use serde_json::json;

const PROXY: &str = "127.0.0.1:50000";

#[tokio::test]
async fn proxies_decide_the_client_address_for_limits_and_audit() {
    let Some(h) = harness().await else { return };

    // Setup: 10 attempts a minute per address, counted before the token is checked.
    let attacker = Some("203.0.113.50:40000");
    let body = json!({"administrator": {"email": "admin@example.com"}});
    for _ in 0..10 {
        let r = h
            .call_from(
                attacker,
                "POST",
                "/admin/v1/setup",
                "lgw_setup_wrong",
                &[],
                Some(body.clone()),
            )
            .await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
    let r = h
        .call_from(
            attacker,
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(body.clone()),
        )
        .await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(r.body["code"], "rate_limited");
    assert_eq!(r.headers["retry-after"], "6");
    // Another address still can, with the right token.
    let r = h
        .call_from(
            Some("198.51.100.1:40000"),
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(body),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let token = r.body["access_token"]["secret"]
        .as_str()
        .unwrap()
        .to_string();

    // The settings refuse a proxy network that covers everything, and what is not a network.
    let settings = "/admin/v1/installation/settings";
    let put = |value: serde_json::Value| {
        let h = &h;
        let token = token.clone();
        async move {
            let etag = h.etag(settings, &token).await;
            h.call_from(
                Some(PROXY),
                "PUT",
                settings,
                &token,
                &[("if-match", &etag), ("forwarded", "for=192.0.2.44")],
                Some(value),
            )
            .await
        }
    };
    let r = put(json!({"trusted_proxies": ["::/0"]})).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["code"]),
        (422, &json!("trusted_proxy_too_wide")),
        "{}",
        r.body
    );
    let r = put(json!({"trusted_proxies": ["proxy.example.com"]})).await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(r.body["errors"][0]["pointer"], "/trusted_proxies/0");
    let r = put(json!({"client_address_header": "x-real-ip"})).await;
    assert_eq!(r.status, 400, "{}", r.body);

    // The loopback proxy writes Forwarded.
    let r = put(json!({"trusted_proxies": ["127.0.0.1/32"], "client_address_header": "forwarded"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["client_address_header"], "forwarded");

    // The audit records the client behind the proxy, not the proxy. The change above was
    // made before the proxy was trusted, so its source is the proxy itself.
    let r = h
        .call(
            "GET",
            "/admin/v1/audit-events?action=installation.settings_updated",
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["data"][0]["source_ip"], "127.0.0.1", "{}", r.body);
    let r = put(json!({"trusted_proxies": ["127.0.0.1/32"], "client_address_header": "forwarded", "gateway_url": "https://gw.example.com"})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = h
        .call(
            "GET",
            "/admin/v1/audit-events?action=installation.settings_updated",
            &token,
            &[],
            None,
        )
        .await;
    let sources: Vec<_> = r.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["source_ip"].as_str().unwrap().to_string())
        .collect();
    assert!(sources.contains(&"192.0.2.44".to_string()), "{sources:?}");

    // Login: 10 a minute per client. Behind the proxy each client has its own count.
    let login = |forwarded: &'static str| {
        let h = &h;
        async move {
            h.call_from(
                Some(PROXY),
                "POST",
                "/admin/v1/auth/login",
                "",
                &[("forwarded", forwarded)],
                Some(json!({"email": "nobody@example.com"})),
            )
            .await
        }
    };
    for _ in 0..10 {
        let r = login("for=198.51.100.7").await;
        assert_ne!(r.status, 429, "{}", r.body);
    }
    let r = login("for=198.51.100.7").await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert!(r.headers.contains_key("retry-after"));
    // A fake address prepended by the client changes nothing: the proxy's entry is last.
    let r = login("for=1.1.1.1, for=198.51.100.7").await;
    assert_eq!(r.status, 429);
    let r = login("for=198.51.100.8").await;
    assert_ne!(r.status, 429, "{}", r.body);
    // X-Forwarded-For is not the chosen header: ignored, the request counts as the proxy's.
    let r = h
        .call_from(
            Some(PROXY),
            "POST",
            "/admin/v1/auth/login",
            "",
            &[("x-forwarded-for", "198.51.100.7")],
            Some(json!({"email": "nobody@example.com"})),
        )
        .await;
    assert_ne!(r.status, 429, "{}", r.body);
    // An untrusted connection is its own client, whatever it writes.
    for _ in 0..10 {
        h.call_from(
            Some("203.0.113.60:40000"),
            "POST",
            "/admin/v1/auth/login",
            "",
            &[("forwarded", "for=198.51.100.99")],
            Some(json!({"email": "nobody@example.com"})),
        )
        .await;
    }
    let r = login("for=198.51.100.99").await;
    assert_ne!(
        r.status, 429,
        "the spoofed address has not been counted: {}",
        r.body
    );

    // The callback: 30 a minute.
    for _ in 0..30 {
        let r = h
            .call_from(
                Some("203.0.113.70:40000"),
                "GET",
                "/admin/v1/auth/callback?state=x&code=y",
                "",
                &[],
                None,
            )
            .await;
        assert_eq!(r.status, 303);
    }
    let r = h
        .call_from(
            Some("203.0.113.70:40000"),
            "GET",
            "/admin/v1/auth/callback?state=x&code=y",
            "",
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 429);
}
