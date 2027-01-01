//! Phase 6.3 against a real PostgreSQL and the development OpenID provider: OIDC login,
//! console sessions, invitations, group mappings and project roles.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::http::Request;
use common::{Harness, Res, harness};
use http_body_util::BodyExt;
use lgw_dev_oidc::{Config, DevOidc, User};
use serde_json::{Value, json};
use tower::ServiceExt;

const CLIENT_ID: &str = "lgw-test";
const CLIENT_SECRET: &str = "lgw-test-secret";

fn user(sub: &str, email: &str, groups: &[&str]) -> User {
    User {
        sub: sub.into(),
        email: email.into(),
        email_verified: true,
        name: Some(sub.into()),
        groups: groups.iter().map(|g| g.to_string()).collect(),
    }
}

async fn dev_oidc(users: Vec<User>) -> DevOidc {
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
async fn raw(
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
fn set_cookie(r: &Res, name: &str) -> Option<String> {
    r.headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap().to_string())
}

/// What the browser would do: start, follow the provider, come back to the callback.
/// Returns the session cookie or the error code of the login page.
async fn login(h: &Harness, start: Value) -> Result<String, String> {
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
async fn callback_location(authorization_url: &str) -> String {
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

async fn finish(h: &Harness, callback: &str, cookies: &[&str]) -> Result<String, String> {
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
async fn prepared(h: &Harness, idp: &DevOidc) -> (String, String, String, String) {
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

#[tokio::test]
async fn oidc_login_opens_a_scoped_session() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-dev", "dev@example.com", &[]),
        user("sub-stranger", "stranger@example.com", &[]),
        User {
            email_verified: false,
            ..user("sub-unverified", "unverified@example.com", &[])
        },
    ])
    .await;
    let (token, org, project, idp_id) = prepared(&h, &idp).await;

    // The login page lists the enabled providers, one button each, without a session.
    let r = raw(
        &h,
        "GET",
        "/admin/v1/auth/identity-providers",
        &[],
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["data"][0]["id"], idp_id);
    assert_eq!(r.body["data"][0]["organization_name"], "default");
    assert!(r.body["data"][0].get("client_id").is_none());
    // A button starts the login without an email: the provider asks who you are.
    let r = raw(
        &h,
        "POST",
        "/admin/v1/auth/login",
        &[],
        &[],
        Some(json!({"identity_provider_id": idp_id})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let url = r.body["authorization_url"].as_str().unwrap();
    assert!(!url.contains("login_hint"), "{url}");
    let login_cookie = set_cookie(&r, "lgw_login").unwrap();
    let page = reqwest::get(url).await.unwrap().text().await.unwrap();
    let approve = page
        .split("href=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .replace("&amp;", "&");
    let origin = url::Url::parse(url).unwrap();
    let callback = callback_location(origin.join(&approve).unwrap().as_str()).await;
    let by_button = finish(&h, &callback, &[&login_cookie]).await.unwrap();
    let me = raw(&h, "GET", "/admin/v1/me", &[&by_button], &[], None).await;
    assert_eq!(me.body["email"], "admin@example.com");

    // The first administrator was created by email: the first OIDC login links the
    // identity (issuer, sub) to them.
    let admin = login(
        &h,
        json!({"email": "admin@example.com", "return_to": "/keys"}),
    )
    .await
    .unwrap();
    let me = raw(&h, "GET", "/admin/v1/me", &[&admin], &[], None).await;
    assert_eq!(me.status, 200, "{}", me.body);
    assert_eq!(me.body["email"], "admin@example.com");
    assert_eq!(me.body["installation_admin"], true);
    assert_eq!(me.body["authentication"]["type"], "session");
    assert_eq!(me.body["authentication"]["organization_id"], org);
    assert_eq!(me.body["organizations"][0]["roles"], json!(["org_admin"]));

    // Not invited, not verified, outside the domains: refused, and audited.
    assert_eq!(
        login(&h, json!({"email": "stranger@example.com"})).await,
        Err("not_a_member".into())
    );
    assert_eq!(
        login(&h, json!({"email": "unverified@example.com"})).await,
        Err("email_not_verified".into())
    );
    let r = raw(
        &h,
        "POST",
        "/admin/v1/auth/login",
        &[],
        &[],
        Some(json!({"email": "someone@other.org"})),
    )
    .await;
    assert_eq!(r.status, 422);
    assert_eq!(r.body["code"], "no_identity_provider");

    // Writes with the cookie need the CSRF header.
    let r = raw(
        &h,
        "POST",
        &format!("/admin/v1/organizations/{org}/invitations"),
        &[&admin],
        &[],
        Some(json!({"email": "dev@example.com"})),
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.body["code"], "csrf_header_missing");
    let csrf = [("x-gateway-csrf", "1")];
    let r = raw(
        &h,
        "POST",
        &format!("/admin/v1/organizations/{org}/invitations"),
        &[&admin],
        &csrf,
        Some(json!({"email": "Dev@Example.com",
            "projects": [{"project_id": project, "role": "project_member"}]})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["email"], "dev@example.com");
    assert_eq!(r.body["status"], "pending");
    let r = raw(
        &h,
        "POST",
        &format!("/admin/v1/organizations/{org}/invitations"),
        &[&admin],
        &csrf,
        Some(json!({"email": "x@other.org"})),
    )
    .await;
    assert_eq!(r.body["code"], "domain_not_allowed", "{}", r.body);

    // The invited person enters with their project role, and nothing more.
    let dev = login(&h, json!({"email": "dev@example.com"}))
        .await
        .unwrap();
    let me = raw(&h, "GET", "/admin/v1/me", &[&dev], &[], None).await;
    assert_eq!(me.body["organizations"][0]["roles"], json!([]));
    assert_eq!(
        me.body["organizations"][0]["projects"],
        json!([{"project_id": project, "name": "default", "role": "project_member"}])
    );
    let keys = format!("/admin/v1/organizations/{org}/projects/{project}/keys");
    let r = raw(
        &h,
        "POST",
        &keys,
        &[&dev],
        &csrf,
        Some(json!({"name": "ci"})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    for forbidden in [
        format!("/admin/v1/organizations/{org}/providers"),
        format!("/admin/v1/organizations/{org}/members"),
        format!("/admin/v1/organizations/{org}/identity-providers"),
        "/admin/v1/installation/settings".to_string(),
    ] {
        let r = raw(&h, "GET", &forbidden, &[&dev], &[], None).await;
        assert_eq!(r.status, 403, "{forbidden}: {}", r.body);
    }
    let r = raw(
        &h,
        "GET",
        &format!("/admin/v1/organizations/{org}/models"),
        &[&dev],
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // The organization can reserve keys to project administrators.
    let etag = h
        .etag(&format!("/admin/v1/organizations/{org}"), &token)
        .await;
    let r = h
        .call(
            "PATCH",
            &format!("/admin/v1/organizations/{org}"),
            &token,
            &[("if-match", &etag)],
            Some(json!({"settings": {"members_can_create_keys": false}})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = raw(
        &h,
        "POST",
        &keys,
        &[&dev],
        &csrf,
        Some(json!({"name": "ci2"})),
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);

    // Members: the last administrator stays.
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/organizations/{org}/members"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 2, "{}", r.body);
    let admin_id = me_id(&h, &admin).await;
    let path = format!("/admin/v1/organizations/{org}/members/{admin_id}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"roles": []})),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.body["code"], "last_org_admin");

    // The administrators log in through this provider: it cannot go.
    let path = format!("/admin/v1/organizations/{org}/identity-providers/{idp_id}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call("DELETE", &path, &token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.body["code"], "last_identity_provider");

    // A session acts only in the organization of its identity provider.
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &token,
            &[],
            Some(json!({"name": "Other"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let other = r.body["id"].as_str().unwrap();
    let projects = format!("/admin/v1/organizations/{other}/projects");
    assert_eq!(
        h.call("GET", &projects, &token, &[], None).await.status,
        200
    );
    assert_eq!(
        raw(&h, "GET", &projects, &[&admin], &[], None).await.status,
        404
    );

    // Removing a member ends their sessions.
    let dev_id = me_id(&h, &dev).await;
    let path = format!("/admin/v1/organizations/{org}/members/{dev_id}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call("DELETE", &path, &token, &[("if-match", &etag)], None)
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(
        raw(&h, "GET", "/admin/v1/me", &[&dev], &[], None)
            .await
            .status,
        401
    );

    // Tokens created from a session follow the maximum lifetime, not the session's.
    let r = raw(
        &h,
        "POST",
        "/admin/v1/me/access-tokens",
        &[&admin],
        &csrf,
        Some(json!({"name": "ci", "expires_in_days": 30})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Logout ends the session and clears the cookie.
    let r = raw(&h, "POST", "/admin/v1/auth/logout", &[&admin], &csrf, None).await;
    assert_eq!(r.status, 204);
    assert!(set_cookie(&r, "lgw_session").is_some_and(|c| c == "lgw_session="));
    assert_eq!(
        raw(&h, "GET", "/admin/v1/me", &[&admin], &[], None)
            .await
            .status,
        401
    );

    // Everything is in the audit.
    let r = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&limit=200"),
            &token,
            &[],
            None,
        )
        .await;
    let actions: Vec<&str> = r.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    for a in [
        "identity_provider.created",
        "identity.linked",
        "login.succeeded",
        "login.failed",
        "invitation.created",
        "invitation.accepted",
        "member.removed",
        "logout",
    ] {
        assert!(actions.contains(&a), "{a} missing in {actions:?}");
    }
}

async fn me_id(h: &Harness, session: &str) -> String {
    raw(h, "GET", "/admin/v1/me", &[session], &[], None)
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn logins_are_single_use_and_bound_to_the_browser() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![user("sub-admin", "admin@example.com", &[])]).await;
    prepared(&h, &idp).await;

    let r = raw(
        &h,
        "POST",
        "/admin/v1/auth/login",
        &[],
        &[],
        Some(json!({"email": "admin@example.com"})),
    )
    .await;
    let url = r.body["authorization_url"].as_str().unwrap().to_string();
    assert!(
        url.contains("code_challenge_method=S256") && url.contains("nonce="),
        "{url}"
    );
    assert!(url.contains("login_hint=admin%40example.com"), "{url}");
    let cookie = set_cookie(&r, "lgw_login").unwrap();
    let callback = callback_location(&url).await;
    // Another browser (no login cookie) cannot complete it.
    assert_eq!(
        finish(&h, &callback, &[]).await,
        Err("login_expired".into())
    );
    // And the attempt consumed it.
    assert_eq!(
        finish(&h, &callback, &[&cookie]).await,
        Err("login_expired".into())
    );

    let r = raw(
        &h,
        "POST",
        "/admin/v1/auth/login",
        &[],
        &[],
        Some(json!({"email": "admin@example.com"})),
    )
    .await;
    let cookie = set_cookie(&r, "lgw_login").unwrap();
    let callback = callback_location(r.body["authorization_url"].as_str().unwrap()).await;
    assert!(finish(&h, &callback, &[&cookie]).await.is_ok());
    // A replayed callback is refused.
    assert_eq!(
        finish(&h, &callback, &[&cookie]).await,
        Err("login_expired".into())
    );
}

#[tokio::test]
async fn identities_are_never_merged_by_email_and_groups_map_to_roles() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-eng", "eng@example.com", &["eng", "all"]),
    ])
    .await;
    let (token, org, _, idp_id) = prepared(&h, &idp).await;
    login(&h, json!({"email": "admin@example.com"}))
        .await
        .unwrap();

    // A second provider for the same domain: the login page asks which one.
    let other = dev_oidc(vec![user("another-sub", "admin@example.com", &[])]).await;
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/identity-providers"),
            &token,
            &[],
            Some(json!({
                "kind": "oidc", "display_name": "Other", "issuer": other.issuer,
                "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET,
                "allowed_email_domains": ["example.com"],
            })),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let other_id = r.body["id"].as_str().unwrap().to_string();
    let r = raw(
        &h,
        "POST",
        "/admin/v1/auth/login",
        &[],
        &[],
        Some(json!({"email": "admin@example.com"})),
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(r.body["authorization_url"].is_null());
    assert_eq!(r.body["identity_providers"].as_array().unwrap().len(), 2);

    // The same email from another identity is a different person: refused.
    assert_eq!(
        login(
            &h,
            json!({"email": "admin@example.com", "identity_provider_id": other_id})
        )
        .await,
        Err("identity_conflict".into())
    );

    // Group mapping: members of `eng` enter as auditors without an invitation.
    let path = format!("/admin/v1/organizations/{org}/identity-providers/{idp_id}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"group_role_mappings": [{"claim": "groups", "value": "eng", "roles": ["auditor"]}]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let eng = login(
        &h,
        json!({"email": "eng@example.com", "identity_provider_id": idp_id}),
    )
    .await
    .unwrap();
    let me = raw(&h, "GET", "/admin/v1/me", &[&eng], &[], None).await;
    assert_eq!(me.body["organizations"][0]["roles"], json!(["auditor"]));
    let audit = raw(
        &h,
        "GET",
        &format!("/admin/v1/audit-events?organization_id={org}"),
        &[&eng],
        &[],
        None,
    )
    .await;
    assert_eq!(audit.status, 200, "{}", audit.body);
    let providers = raw(
        &h,
        "GET",
        &format!("/admin/v1/organizations/{org}/providers"),
        &[&eng],
        &[],
        None,
    )
    .await;
    assert_eq!(providers.status, 403);

    // Disabling a provider ends its sessions.
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        raw(&h, "GET", "/admin/v1/me", &[&eng], &[], None)
            .await
            .status,
        401
    );
}

#[tokio::test]
async fn setup_checks_the_identity_provider_domains() {
    let Some(h) = harness().await else { return };
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({
                "administrator": {"email": "admin@example.com"},
                "identity_provider": {
                    "kind": "google", "display_name": "Google",
                    "client_id": "id", "client_secret": "secret",
                    "allowed_email_domains": ["other.org"],
                },
            })),
        )
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(r.body["errors"][0]["pointer"], "/administrator/email");
}

#[tokio::test]
async fn an_organization_admin_provider_cannot_take_over_the_installation_admin() {
    let Some(h) = harness().await else { return };
    let trusted = dev_oidc(vec![
        user("sub-dev", "dev@example.com", &[]),
        user("sub-admin", "admin@example.com", &[]),
    ])
    .await;
    let (token, org, _project, trusted_id) = prepared(&h, &trusted).await;

    // dev becomes an organization admin, but not an installation admin.
    let r = h
        .call(
            "POST",
            &format!("/admin/v1/organizations/{org}/invitations"),
            &token,
            &[],
            Some(json!({"email": "dev@example.com", "roles": ["org_admin"]})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let dev = login(&h, json!({"email": "dev@example.com"}))
        .await
        .unwrap();

    // dev adds a provider of their own that claims the installation admin's email.
    let rogue = dev_oidc(vec![user("sub-rogue", "admin@example.com", &[])]).await;
    let r = raw(
        &h,
        "POST",
        &format!("/admin/v1/organizations/{org}/identity-providers"),
        &[&dev],
        &[("x-gateway-csrf", "1")],
        Some(json!({
            "kind": "oidc", "display_name": "Rogue", "issuer": rogue.issuer,
            "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET,
            "allowed_email_domains": ["example.com"],
        })),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let rogue_id = r.body["id"].as_str().unwrap().to_string();
    assert_eq!(
        login(
            &h,
            json!({"identity_provider_id": rogue_id, "email": "admin@example.com"})
        )
        .await,
        Err("identity_conflict".into())
    );

    // The provider configured by the installation admin still links them.
    let admin = login(
        &h,
        json!({"identity_provider_id": trusted_id, "email": "admin@example.com"}),
    )
    .await
    .unwrap();
    let me = raw(&h, "GET", "/admin/v1/me", &[&admin], &[], None).await;
    assert_eq!(me.body["installation_admin"], true, "{}", me.body);
}

/// The setup token makes the first administrator and nothing else: before, only the right
/// one is taken; after, not even that one.
#[tokio::test]
async fn the_setup_token_works_once_and_only_for_who_has_it() {
    let Some(h) = harness().await else { return };
    let admin = |email: &str| Some(json!({"administrator": {"email": email}}));
    let administrators = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM users WHERE installation_admin")
            .fetch_one(&h.state.pool)
            .await
            .unwrap()
    };

    // Made up, or missing: no administrator, and the real token is still good.
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            "lgw_setup_made-up",
            &[],
            admin("intruder@example.com"),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = raw(
        &h,
        "POST",
        "/admin/v1/setup",
        &[],
        &[],
        admin("intruder@example.com"),
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(administrators().await, 0);

    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            admin("admin@example.com"),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Used: the same token makes no second administrator, and it is gone from the
    // database, hash included.
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            admin("second@example.com"),
        )
        .await;
    assert_eq!(
        (r.status.as_u16(), r.body["code"].as_str()),
        (409, Some("setup_completed")),
        "{}",
        r.body
    );
    assert_eq!(administrators().await, 1);
    let kept: bool = sqlx::query_scalar("SELECT setup_token_hash IS NOT NULL FROM installation")
        .fetch_one(&h.state.pool)
        .await
        .unwrap();
    assert!(!kept);
    // Nor does it open the Admin API.
    let r = h
        .call("GET", "/admin/v1/me", &h.setup_token, &[], None)
        .await;
    assert_eq!(r.status, 401);
}

async fn sql(h: &Harness, statement: &'static str) {
    sqlx::query(statement).execute(&h.state.pool).await.unwrap();
}

/// A session ends at its expiry and after two hours without a request, an access token at
/// its expiry: checked at every request, not only when they are made.
#[tokio::test]
async fn sessions_and_tokens_end_at_their_expiry() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![user("sub-admin", "admin@example.com", &[])]).await;
    let (token, ..) = prepared(&h, &idp).await;
    let session = login(&h, json!({"email": "admin@example.com"}))
        .await
        .unwrap();
    let with_session = || async {
        raw(&h, "GET", "/admin/v1/me", &[&session], &[], None)
            .await
            .status
            .as_u16()
    };
    let with_token = || async {
        h.call("GET", "/admin/v1/me", &token, &[], None)
            .await
            .status
            .as_u16()
    };
    assert_eq!((with_session().await, with_token().await), (200, 200));

    sql(
        &h,
        "UPDATE sessions SET last_seen_at = now() - interval '2 hours 1 minute'",
    )
    .await;
    assert_eq!(with_session().await, 401, "idle for more than two hours");
    sql(
        &h,
        "UPDATE sessions SET last_seen_at = now() - interval '1 hour 59 minutes'",
    )
    .await;
    assert_eq!(with_session().await, 200);
    sql(
        &h,
        "UPDATE sessions SET expires_at = now() - interval '1 second'",
    )
    .await;
    assert_eq!(with_session().await, 401, "past its twelve hours");

    sql(
        &h,
        "UPDATE access_tokens SET expires_at = now() - interval '1 second'",
    )
    .await;
    assert_eq!(with_token().await, 401);
    sql(
        &h,
        "UPDATE access_tokens SET expires_at = now() + interval '1 day', revoked_at = now()",
    )
    .await;
    assert_eq!(with_token().await, 401, "revoked, whatever its expiry");
}

/// Reads `path` with a session cookie.
async fn read(h: &Harness, session: &str, path: &str) -> Res {
    raw(h, "GET", path, &[session], &[], None).await
}

/// A write with a session cookie, as the console sends it.
async fn write(h: &Harness, session: &str, method: &str, path: &str, body: Option<Value>) -> Res {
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
async fn patch(h: &Harness, token: &str, path: &str, body: Value) -> Res {
    let etag = h.etag(path, token).await;
    h.call("PATCH", path, token, &[("if-match", &etag)], Some(body))
        .await
}

/// Lets the group `eng` in, with roles that reach the whole organization and its keys.
async fn map_engineers(h: &Harness, token: &str, org: &str, idp: &str) {
    let r = patch(
        h,
        token,
        &format!("/admin/v1/organizations/{org}/identity-providers/{idp}"),
        json!({"group_role_mappings": [{"claim": "groups", "value": "eng", "roles": ["org_admin"]}]}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

/// ADR-0068: someone who leaves is out of the organization by every way in, their keys go on
/// and say so, and coming back gives the roles and nothing else.
#[tokio::test]
async fn a_deactivated_member_is_out_by_every_way_in() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-eng", "eng@example.com", &["eng"]),
    ])
    .await;
    let (token, org, project, idp_id) = prepared(&h, &idp).await;
    map_engineers(&h, &token, &org, &idp_id).await;
    let org_path = format!("/admin/v1/organizations/{org}");

    let session = login(&h, json!({"email": "eng@example.com"}))
        .await
        .unwrap();
    let eng = me_id(&h, &session).await;
    let r = write(
        &h,
        &session,
        "POST",
        "/admin/v1/me/access-tokens",
        Some(json!({"name": "ci"})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let eng_token = r.body["secret"].as_str().unwrap().to_string();
    let keys = format!("{org_path}/projects/{project}/keys");
    let r = h
        .call("POST", &keys, &eng_token, &[], Some(json!({"name": "app"})))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["creator_active"], true);
    let key = format!("{keys}/{}", r.body["id"].as_str().unwrap());

    let member = format!("{org_path}/members/{eng}");
    let r = patch(&h, &token, &member, json!({"payload_reader": true})).await;
    assert_eq!(r.body["active"], true);
    assert_eq!(
        r.body["active_keys"],
        json!([{"project_id": project, "count": 1}])
    );

    // The new key is still being published: wait, or its snapshot would look like ours.
    let version = h.settled().await.version();
    let r = patch(&h, &token, &member, json!({"active": false})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["active"], false);
    assert!(r.body["deactivated_at"].is_string());
    assert_eq!(r.body["payload_reader"], false);
    assert_eq!(
        r.body["roles"],
        json!(["org_admin"]),
        "kept, without effect"
    );
    assert_eq!(
        h.settled().await.version(),
        version,
        "people are not in the snapshot"
    );

    // The session, the token, the login with a mapped group, an invitation.
    assert_eq!(read(&h, &session, "/admin/v1/me").await.status, 401);
    let r = h.call("GET", "/admin/v1/me", &eng_token, &[], None).await;
    assert_eq!(r.status, 401);
    assert_eq!(
        login(&h, json!({"email": "eng@example.com"})).await,
        Err("member_deactivated".into())
    );
    let r = h
        .call(
            "POST",
            &format!("{org_path}/invitations"),
            &token,
            &[],
            Some(json!({"email": "eng@example.com"})),
        )
        .await;
    assert_eq!(r.body["code"], "already_member");

    // The key goes on, and says that its creator left.
    let r = h.call("GET", &key, &token, &[], None).await;
    assert_eq!(r.body["status"], "active");
    assert_eq!(r.body["creator_active"], false);
    let r = h.call("GET", &keys, &token, &[], None).await;
    assert_eq!(r.body["data"][0]["creator_active"], false);

    let r = h
        .call(
            "GET",
            &format!("/admin/v1/audit-events?organization_id={org}&action=member.deactivated"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.body["data"][0]["resource"]["id"], json!(eng));
    assert_eq!(
        r.body["data"][0]["details"],
        json!({"sessions_closed": 1, "tokens_revoked": 1})
    );

    // Back again: the roles, not the token nor the right to read payloads.
    let r = patch(&h, &token, &member, json!({"active": true})).await;
    assert_eq!(r.body["active"], true, "{}", r.body);
    assert_eq!(r.body["payload_reader"], false);
    let r = h.call("GET", "/admin/v1/me", &eng_token, &[], None).await;
    assert_eq!(r.status, 401);
    assert_eq!(read(&h, &session, "/admin/v1/me").await.status, 401);
    let again = login(&h, json!({"email": "eng@example.com"}))
        .await
        .unwrap();
    let me = read(&h, &again, "/admin/v1/me").await;
    assert_eq!(me.body["organizations"][0]["roles"], json!(["org_admin"]));
}

/// A token that stays valid, because its owner belongs elsewhere too, reaches nothing of the
/// organization that deactivated them: every query that looks for roles is checked here.
#[tokio::test]
async fn the_roles_of_a_deactivated_member_count_nowhere() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-eng", "eng@example.com", &["eng"]),
    ])
    .await;
    let (token, org, _, idp_id) = prepared(&h, &idp).await;
    map_engineers(&h, &token, &org, &idp_id).await;
    let session = login(&h, json!({"email": "eng@example.com"}))
        .await
        .unwrap();
    let eng = me_id(&h, &session).await;
    let r = write(
        &h,
        &session,
        "POST",
        "/admin/v1/me/access-tokens",
        Some(json!({"name": "ci"})),
    )
    .await;
    let eng_token = r.body["secret"].as_str().unwrap().to_string();
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &token,
            &[],
            Some(json!({"name": "Other", "slug": "other"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let other = r.body["id"].as_str().unwrap().to_string();
    sqlx::query("INSERT INTO organization_members (organization_id, user_id) VALUES ($1, $2)")
        .bind(&other)
        .bind(&eng)
        .execute(&h.state.pool)
        .await
        .unwrap();

    let org_path = format!("/admin/v1/organizations/{org}");
    let see = async |path: &str| h.call("GET", path, &eng_token, &[], None).await;
    assert_eq!(see(&org_path).await.status, 200);
    assert!(
        !see("/admin/v1/audit-events").await.body["data"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let member = format!("{org_path}/members/{eng}");
    let r = patch(&h, &token, &member, json!({"active": false})).await;
    assert_eq!(r.status, 200, "{}", r.body);

    let me = see("/admin/v1/me").await;
    assert_eq!(me.status, 200, "the token still reaches the other one");
    let orgs = me.body["organizations"].as_array().unwrap();
    assert_eq!(orgs.len(), 1);
    assert_eq!(orgs[0]["organization_id"], json!(other));
    assert_eq!(see("/admin/v1/organizations").await.body["data"], json!([]));
    assert_eq!(see("/admin/v1/audit-events").await.body["data"], json!([]));
    for path in [
        "",
        "/members",
        "/sessions",
        "/providers",
        "/models",
        "/projects",
        "/limits",
        "/config/versions",
        "/payloads",
        "/identity-providers",
        "/mcp-servers",
    ] {
        let r = see(&format!("{org_path}{path}")).await;
        assert_eq!(r.status, 404, "{path}: {}", r.body);
    }
    let day = |ago: i64| (time::OffsetDateTime::now_utc() - time::Duration::days(ago)).date();
    let (from, to) = (
        format!("{}T00:00:00Z", day(1)),
        format!("{}T00:00:00Z", day(0)),
    );
    for path in ["usage", "audit-events", "usage/receipts", "usage/mcp"] {
        let r = see(&format!(
            "/admin/v1/{path}?organization_id={org}&from={from}&to={to}"
        ))
        .await;
        assert_eq!(r.status, 404, "{path}: {}", r.body);
    }

    // They do not count as the administrator who is left, either.
    let admin = h.call("GET", "/admin/v1/me", &token, &[], None).await.body["id"]
        .as_str()
        .unwrap()
        .to_string();
    let myself = format!("{org_path}/members/{admin}");
    for change in [json!({"active": false}), json!({"roles": []})] {
        let r = patch(&h, &token, &myself, change).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert_eq!(r.body["code"], "last_org_admin");
    }
}

#[tokio::test]
async fn sessions_are_listed_and_closed_by_their_owner_and_by_an_administrator() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-dev", "dev@example.com", &["dev"]),
    ])
    .await;
    let (token, org, _, idp_id) = prepared(&h, &idp).await;
    let r = patch(
        &h,
        &token,
        &format!("/admin/v1/organizations/{org}/identity-providers/{idp_id}"),
        json!({"group_role_mappings": [{"claim": "groups", "value": "dev", "roles": ["auditor"]}]}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut dev = Vec::new();
    for _ in 0..3 {
        dev.push(
            login(&h, json!({"email": "dev@example.com"}))
                .await
                .unwrap(),
        );
    }
    let admin = login(&h, json!({"email": "admin@example.com"}))
        .await
        .unwrap();
    let dev_id = me_id(&h, &dev[0]).await;

    let r = read(&h, &dev[2], "/admin/v1/me/sessions").await;
    let own = r.body["data"].as_array().unwrap().clone();
    assert_eq!(own.len(), 3, "{}", r.body);
    assert_eq!(own[0]["current"], true, "the latest first");
    assert_eq!(own[0]["identity_provider"], "Dev");
    assert_eq!(own.iter().filter(|s| s["current"] == true).count(), 1);
    for cookie in &dev {
        let secret = cookie.split_once('=').unwrap().1;
        assert!(!String::from_utf8_lossy(&r.raw).contains(secret));
    }

    // One of their own, never someone else's, and nobody's list without the role.
    let org_sessions = format!("/admin/v1/organizations/{org}/sessions");
    assert_eq!(read(&h, &dev[2], &org_sessions).await.status, 403);
    let r = read(&h, &admin, &org_sessions).await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 4);
    let admins = r.body["data"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(r.body["data"][0]["email"], "admin@example.com");
    let r = read(&h, &admin, &format!("{org_sessions}?limit=3")).await;
    let cursor = r.body["next_cursor"].as_str().unwrap();
    let r = read(
        &h,
        &admin,
        &format!("{org_sessions}?limit=3&cursor={cursor}"),
    )
    .await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1);

    let close = |id: &str| format!("/admin/v1/me/sessions/{id}");
    let r = write(&h, &dev[2], "DELETE", &close(&admins), None).await;
    assert_eq!(r.status, 404);
    let first = own[2]["id"].as_str().unwrap();
    let r = write(&h, &dev[2], "DELETE", &close(first), None).await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(read(&h, &dev[0], "/admin/v1/me").await.status, 401);
    let r = write(&h, &dev[2], "DELETE", &close(first), None).await;
    assert_eq!(r.status, 404, "already closed");

    // The others, not the one in use.
    let r = write(&h, &dev[2], "DELETE", "/admin/v1/me/sessions", None).await;
    assert_eq!(r.status, 204);
    assert_eq!(read(&h, &dev[1], "/admin/v1/me").await.status, 401);
    assert_eq!(read(&h, &dev[2], "/admin/v1/me").await.status, 200);

    // An administrator: one, then all of a person. They may log in again.
    let id = own[0]["id"].as_str().unwrap();
    let r = write(&h, &admin, "DELETE", &format!("{org_sessions}/{id}"), None).await;
    assert_eq!(r.status, 204);
    assert_eq!(read(&h, &dev[2], "/admin/v1/me").await.status, 401);
    let again = login(&h, json!({"email": "dev@example.com"}))
        .await
        .unwrap();
    let all = format!("/admin/v1/organizations/{org}/members/{dev_id}/sessions");
    assert_eq!(write(&h, &again, "DELETE", &all, None).await.status, 403);
    assert_eq!(write(&h, &admin, "DELETE", &all, None).await.status, 204);
    assert_eq!(read(&h, &again, "/admin/v1/me").await.status, 401);
    let r = read(&h, &admin, &org_sessions).await;
    assert_eq!(r.body["data"].as_array().unwrap().len(), 1);

    // Another organization's administrator does not reach them.
    let r = h
        .call(
            "POST",
            "/admin/v1/organizations",
            &token,
            &[],
            Some(json!({"name": "Other", "slug": "other"})),
        )
        .await;
    let other = r.body["id"].as_str().unwrap();
    let r = h
        .call(
            "DELETE",
            &format!("/admin/v1/organizations/{other}/sessions/{admins}"),
            &token,
            &[],
            None,
        )
        .await;
    assert_eq!(r.status, 404);
    assert_eq!(read(&h, &admin, "/admin/v1/me").await.status, 200);
}
