//! The console served beside the APIs and the security headers of every response
//! (ADR-0037), through the router as the binary serves it. The files here are a small
//! console of the test: the built one enters only with the `console` feature. Runs only
//! with `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use common::{Harness, harness, harness_with_public_url};
use http_body_util::BodyExt;
use lgw_control_plane::app_with_console;
use lgw_control_plane::console::Assets;
use serde_json::json;
use tower::ServiceExt;

const PAGE: &[u8] = b"<!doctype html><div id=\"root\"></div>";
const FILES: Assets = Assets(&[
    ("index.html", PAGE),
    ("theme-init.js", b"/* theme */"),
    ("assets/index-abc123.js", b"console.log(1)"),
    ("assets/index-abc123.css", b"body{}"),
]);

fn console(h: &Harness) -> Router {
    app_with_console(h.state.clone(), Some(FILES))
}

async fn send(app: &Router, method: &str, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, body)
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> &'a str {
    h.get(name).map_or("", |v| v.to_str().unwrap())
}

#[tokio::test]
async fn the_console_is_served_on_every_path_that_is_not_an_api() {
    let Some(h) = harness().await else { return };
    let app = console(&h);

    // The page, on / and on the routes of the console, never cached.
    for path in [
        "/",
        "/index.html",
        "/chat",
        "/providers/prv_1",
        "/docs/guida",
    ] {
        let (status, headers, body) = send(&app, "GET", path).await;
        assert_eq!(status, 200, "{path}");
        assert_eq!(body, PAGE, "{path}");
        assert_eq!(header(&headers, "content-type"), "text/html; charset=utf-8");
        assert_eq!(header(&headers, "cache-control"), "no-cache", "{path}");
    }

    // The files: those with a hash in the name are kept by the browser, the others not.
    let (status, headers, body) = send(&app, "GET", "/assets/index-abc123.js").await;
    assert_eq!(status, 200);
    assert_eq!(body, b"console.log(1)");
    assert_eq!(
        header(&headers, "content-type"),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        header(&headers, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    let (_, headers, _) = send(&app, "GET", "/assets/index-abc123.css").await;
    assert_eq!(header(&headers, "content-type"), "text/css; charset=utf-8");
    let (status, headers, _) = send(&app, "GET", "/theme-init.js").await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "cache-control"), "no-cache");

    // A hashed file that is not there is a 404, not the page with the wrong type.
    let (status, _, body) = send(&app, "GET", "/assets/index-old000.js").await;
    assert_eq!(status, 404);
    assert!(body.is_empty());

    // HEAD answers like GET, without the body.
    let (status, headers, body) = send(&app, "HEAD", "/").await;
    assert_eq!(status, 200);
    assert!(body.is_empty());
    assert_eq!(header(&headers, "content-length"), PAGE.len().to_string());

    // The console only reads.
    let (status, headers, _) = send(&app, "POST", "/chat").await;
    assert_eq!(status, 405);
    assert_eq!(header(&headers, "allow"), "GET, HEAD");
}

#[tokio::test]
async fn an_unknown_api_path_is_never_the_console() {
    let Some(h) = harness().await else { return };
    let app = console(&h);
    for path in [
        "/admin",
        "/admin/v1/nope",
        "/admin/v2/organizations",
        "/distribution/v1/nope",
        "/distribution",
    ] {
        let (status, headers, body) = send(&app, "GET", path).await;
        assert_eq!(status, 404, "{path}");
        let problem: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(problem["code"], "not_found", "{path}");
        assert_eq!(header(&headers, "content-security-policy"), "", "{path}");
    }
    // The APIs answer as before.
    let (status, _, body) = send(&app, "GET", "/healthz").await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"ok"[..]));
    let (status, _, body) = send(&app, "GET", "/admin/v1/setup").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("\"required\":true"));
    // A wrong method on an API route is the API's answer too.
    let (status, _, _) = send(&app, "DELETE", "/admin/v1/setup").await;
    assert_eq!(status, 405);

    // Without the console, as in a build without the feature, nothing else is served.
    let plain = app_with_console(h.state.clone(), None);
    let (status, _, _) = send(&plain, "GET", "/").await;
    assert_eq!(status, 404);
    let (status, _, _) = send(&plain, "GET", "/healthz").await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn every_response_has_the_security_headers() {
    let Some(h) = harness().await else { return };
    let app = console(&h);
    for path in [
        "/",
        "/assets/index-abc123.js",
        "/healthz",
        "/admin/v1/setup",
        "/admin/v1/nope",
    ] {
        let (_, headers, _) = send(&app, "GET", path).await;
        assert_eq!(
            header(&headers, "x-content-type-options"),
            "nosniff",
            "{path}"
        );
        assert_eq!(header(&headers, "referrer-policy"), "no-referrer", "{path}");
        assert_eq!(
            header(&headers, "cross-origin-opener-policy"),
            "same-origin",
            "{path}"
        );
        assert_eq!(header(&headers, "x-frame-options"), "DENY", "{path}");
        assert_eq!(
            header(&headers, "permissions-policy"),
            "camera=(), microphone=(), geolocation=()",
            "{path}"
        );
        // The public URL of the harness is http: no HSTS.
        assert_eq!(header(&headers, "strict-transport-security"), "", "{path}");
    }
    // The Content-Security-Policy is on the console, files included.
    for path in ["/", "/chat", "/assets/index-abc123.js"] {
        let (_, headers, _) = send(&app, "GET", path).await;
        assert_eq!(
            header(&headers, "content-security-policy"),
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; \
             object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
            "{path}"
        );
    }

    // HSTS only where the browser reaches the installation in https.
    let Some(h) = harness_with_public_url("https://gateway.example.com").await else {
        return;
    };
    for path in ["/", "/healthz"] {
        let (_, headers, _) = send(&console(&h), "GET", path).await;
        assert_eq!(
            header(&headers, "strict-transport-security"),
            "max-age=31536000",
            "{path}"
        );
    }
}

#[tokio::test]
async fn the_gateway_address_is_allowed_as_soon_as_it_is_saved() {
    let Some(h) = harness().await else { return };
    let app = console(&h);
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

    let connect = |headers: &HeaderMap| {
        header(headers, "content-security-policy")
            .split("; ")
            .find(|d| d.starts_with("connect-src"))
            .unwrap()
            .to_string()
    };
    let (_, headers, _) = send(&app, "GET", "/").await;
    assert_eq!(connect(&headers), "connect-src 'self'");

    // The chat calls the node: its origin enters connect-src, without the path.
    let settings = "/admin/v1/installation/settings";
    let etag = h.etag(settings, &token).await;
    let r = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            Some(json!({"gateway_url": "https://llm.example.com/gateway"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, headers, _) = send(&app, "GET", "/chat").await;
    assert_eq!(
        connect(&headers),
        "connect-src 'self' https://llm.example.com"
    );

    // And leaves it when the address is removed.
    let etag = h.etag(settings, &token).await;
    let r = h
        .call(
            "PUT",
            settings,
            &token,
            &[("if-match", &etag)],
            Some(json!({})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, headers, _) = send(&app, "GET", "/").await;
    assert_eq!(connect(&headers), "connect-src 'self'");
}

/// The console built into the binary: it needs `npm run build` and the `console` feature.
#[cfg(feature = "console")]
mod embedded {
    use lgw_control_plane::console::embedded;

    /// Every `<script>` of the page loads a file of the console: no code in the page,
    /// which the Content-Security-Policy would refuse.
    #[test]
    fn the_page_has_no_inline_script() {
        let files = embedded().expect("the console feature embeds the console");
        let page = std::str::from_utf8(files.get("index.html").unwrap()).unwrap();
        assert!(page.contains("<div id=\"root\""), "{page}");
        let mut scripts = 0;
        for tag in page.split("<script").skip(1) {
            let (attrs, rest) = tag.split_once('>').unwrap();
            let code = rest.split_once("</script>").unwrap().0;
            assert!(code.trim().is_empty(), "inline script: {code}");
            let src = attrs
                .split_once("src=\"")
                .unwrap()
                .1
                .split_once('"')
                .unwrap()
                .0;
            assert!(src.starts_with('/'), "script from elsewhere: {src}");
            assert!(files.get(&src[1..]).is_some(), "missing file: {src}");
            scripts += 1;
        }
        assert!(scripts >= 2, "the theme script and the application: {page}");
        // No handler in an attribute, no javascript: address.
        let lower = page.to_ascii_lowercase();
        assert!(!lower.contains("javascript:"), "{page}");
        for word in lower.split(|c: char| c.is_whitespace() || c == '<') {
            let handler = word.starts_with("on") && word.contains('=');
            assert!(!handler, "inline handler: {word}");
        }
        // The style sheet and the preloaded modules are files of the console too.
        for link in page.split("href=\"").skip(1) {
            let href = link.split_once('"').unwrap().0;
            assert!(files.get(href.trim_start_matches('/')).is_some(), "{href}");
        }
    }
}
