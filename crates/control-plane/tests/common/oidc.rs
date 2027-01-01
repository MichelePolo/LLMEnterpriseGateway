//! What the tests that log people in share: the development OpenID provider, an organization
//! ready for it, and the calls of a browser.

use std::net::SocketAddr;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use lgw_dev_oidc::{Config, DevOidc, User};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{Harness, Res};

pub const CLIENT_ID: &str = "lgw-test";
pub const CLIENT_SECRET: &str = "lgw-test-secret";

pub fn user(sub: &str, email: &str, groups: &[&str]) -> User {
    User {
        sub: sub.into(),
        email: email.into(),
        email_verified: true,
        name: Some(sub.into()),
        groups: groups.iter().map(|g| g.to_string()).collect(),
    }
}

pub async fn dev_oidc(users: Vec<User>) -> DevOidc {
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    DevOidc::start(
        addr,
        Config {
            client_id: CLIENT_ID.into(),
            client_secret: CLIENT_SECRET.into(),
            users,
        },
    )
    .await
    .unwrap()
}

/// A request with optional cookies and headers, no bearer token.
pub async fn raw(
    h: &Harness,
    method: &str,
    path: &str,
    cookies: &[&str],
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Res {
    let mut req = Request::builder().method(method).uri(path);
    if !cookies.is_empty() {
        req = req.header("cookie", cookies.join("; "));
    }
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
    let res = h.app.clone().oneshot(req).await.unwrap();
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

/// `name=value` of a Set-Cookie header of the response.
pub fn set_cookie(r: &Res, name: &str) -> Option<String> {
    r.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap().to_string())
}

/// What the browser would do: start, follow the provider, come back to the callback.
/// Returns the session cookie or the error code of the login page.
pub async fn login(h: &Harness, start: Value) -> Result<String, String> {
    let r = raw(h, "POST", "/admin/v1/auth/login", &[], &[], Some(start)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let url = r.body["authorization_url"]
        .as_str()
        .unwrap_or_else(|| panic!("no authorization_url: {}", r.body))
        .to_string();
    let login_cookie = set_cookie(&r, "lgw_login").expect("login cookie");
    let set = r.headers["set-cookie"].to_str().unwrap();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax"),
        "{set}"
    );
    let callback = callback_location(&url).await;
    finish(h, &callback, &[&login_cookie]).await
}

/// Lets the provider redirect, and returns the callback path with its query.
pub async fn callback_location(authorization_url: &str) -> String {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let res = client.get(authorization_url).send().await.unwrap();
    assert!(res.status().is_redirection(), "{}", res.status());
    let location = res.headers()["location"].to_str().unwrap().to_string();
    let url = url::Url::parse(&location).unwrap();
    assert_eq!(url.path(), "/admin/v1/auth/callback");
    format!("{}?{}", url.path(), url.query().unwrap())
}

pub async fn finish(h: &Harness, callback: &str, cookies: &[&str]) -> Result<String, String> {
    let r = raw(h, "GET", callback, cookies, &[], None).await;
    assert_eq!(r.status, 303, "{}", r.body);
    let location = r.headers["location"].to_str().unwrap().to_string();
    if let Some(code) = location.strip_prefix("/login?error=") {
        return Err(code.to_string());
    }
    let session = set_cookie(&r, "lgw_session").expect("session cookie");
    let attrs = r
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .find(|v| v.starts_with("lgw_session="))
        .unwrap();
    assert!(
        attrs.contains("HttpOnly")
            && attrs.contains("SameSite=Strict")
            && attrs.contains("Secure")
            && attrs.contains("Path=/admin/v1"),
        "{attrs}"
    );
    Ok(session)
}

/// Setup with an access token, then what an administrator does before the first login:
/// egress for the loopback provider, the organization's domain, the identity provider.
pub async fn prepared(h: &Harness, idp: &DevOidc) -> (String, String, String, String) {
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

    // A domain the organization does not own is refused.
    let draft = json!({
        "kind": "oidc", "display_name": "Dev", "issuer": idp.issuer,
        "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET,
        "allowed_email_domains": ["example.com"],
    });
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/identity-providers"),
            &token,
            &[],
            Some(draft.clone()),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.body["code"], "domain_not_allowed");

    let etag = h
        .etag(&format!("/admin/v1/organizations/{org}"), &token)
        .await;
    let r = h
        .call(
            "PUT",
            &format!("/admin/v1/organizations/{org}/email-domains"),
            &token,
            &[("if-match", &etag)],
            Some(json!({"allowed_email_domains": ["example.com"]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["allowed_email_domains"], json!(["example.com"]));

    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/identity-providers"),
            &token,
            &[],
            Some(draft),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(
        r.body["redirect_uri"],
        "http://localhost:5173/admin/v1/auth/callback"
    );
    assert_eq!(r.body["client_secret"]["configured"], true);
    assert_eq!(r.body["client_secret"]["last_four"], "cret");
    assert!(
        !r.raw
            .windows(CLIENT_SECRET.len())
            .any(|w| w == CLIENT_SECRET.as_bytes())
    );
    assert_eq!(r.body["scopes"], json!(["openid", "email", "profile"]));
    let idp_id = r.body["id"].as_str().unwrap().to_string();
    (token, org, project, idp_id)
}

pub async fn me_id(h: &Harness, session: &str) -> String {
    raw(h, "GET", "/admin/v1/me", &[session], &[], None)
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Reads `path` with a session cookie.
pub async fn read(h: &Harness, session: &str, path: &str) -> Res {
    raw(h, "GET", path, &[session], &[], None).await
}

/// A write with a session cookie, as the console sends it.
pub async fn write(
    h: &Harness,
    session: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Res {
    raw(
        h,
        method,
        path,
        &[session],
        &[("x-gateway-csrf", "1")],
        body,
    )
    .await
}

/// Changes a resource that wants `If-Match`.
pub async fn patch(h: &Harness, token: &str, path: &str, body: Value) -> Res {
    let etag = h.etag(path, token).await;
    h.call("PATCH", path, token, &[("if-match", &etag)], Some(body))
        .await
}
