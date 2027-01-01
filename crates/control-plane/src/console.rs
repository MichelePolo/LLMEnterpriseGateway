//! The console, served from the origin of the Admin API, and the security headers of
//! every response (ADR-0037).
//!
//! The built console enters the binary with the `console` feature; without it the control
//! plane serves only the APIs. The code that serves the files does not depend on the
//! feature, so the tests run on a small set of their own.

use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{
    ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY,
    STRICT_TRANSPORT_SECURITY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::egress::InstallationSettings;
use crate::error::ApiError;

#[cfg(feature = "console")]
include!(concat!(env!("OUT_DIR"), "/console_assets.rs"));

/// The files of a built console: path without the leading slash, and content.
#[derive(Debug, Clone, Copy)]
pub struct Assets(pub &'static [(&'static str, &'static [u8])]);

impl Assets {
    /// The content of the file at `name`, a path without the leading slash.
    pub fn get(self, name: &str) -> Option<&'static [u8]> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
    }
}

/// The console built into this binary, with the `console` feature.
pub fn embedded() -> Option<Assets> {
    #[cfg(feature = "console")]
    return Some(Assets(EMBEDDED));
    #[cfg(not(feature = "console"))]
    None
}

/// Files with a content hash in their name never change: the browser keeps them.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const HASHED: &str = "assets/";

/// The Content-Security-Policy of the console. Scripts come only from its own files;
/// `connect-src` adds the origin of the gateway, which the chat calls (ADR-0036).
fn csp(gateway_origin: Option<&str>) -> String {
    let gateway = gateway_origin.map(|o| format!(" {o}")).unwrap_or_default();
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; font-src 'self'; connect-src 'self'{gateway}; \
         object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    )
}

/// `scheme://host[:port]` of an http or https URL.
fn origin(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// What the console responses take from the installation settings, kept in memory: no
/// query per request.
pub struct Policy {
    csp: RwLock<HeaderValue>,
}

impl Default for Policy {
    fn default() -> Self {
        let policy = Self {
            csp: RwLock::new(HeaderValue::from_static("default-src 'self'")),
        };
        policy.set(None);
        policy
    }
}

impl Policy {
    fn set(&self, gateway_origin: Option<&str>) {
        // An origin that is not a header value leaves the gateway out: the chat stops
        // working, the console does not.
        let value = HeaderValue::from_str(&csp(gateway_origin))
            .or_else(|_| HeaderValue::from_str(&csp(None)));
        if let Ok(value) = value {
            *self.csp.write().unwrap_or_else(|e| e.into_inner()) = value;
        }
    }

    /// Takes `gateway_url`: at start and after every change of the installation settings,
    /// so a new address is allowed at once.
    pub fn set_gateway(&self, settings: &InstallationSettings) {
        self.set(settings.gateway_url.as_deref().and_then(origin).as_deref());
    }

    fn csp(&self) -> HeaderValue {
        self.csp.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// The paths of the APIs: what is unknown under them is never the console.
fn is_api(path: &str) -> bool {
    path == "/healthz"
        || ["/admin", "/distribution", "/scim"]
            .iter()
            .any(|p| path == *p || path.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
}

/// The fallback of the router: every path that is not an API route.
pub async fn serve(assets: Assets, state: Arc<AppState>, method: Method, uri: Uri) -> Response {
    let path = uri.path();
    if is_api(path) {
        return ApiError::not_found().into_response();
    }
    if !matches!(method, Method::GET | Method::HEAD) {
        return (StatusCode::METHOD_NOT_ALLOWED, [(ALLOW, "GET, HEAD")]).into_response();
    }
    let name = path.trim_start_matches('/');
    let (name, body) = match assets.get(name) {
        Some(body) => (name, body),
        // A hashed file that is gone (an old page after an upgrade) is not the page.
        None if name.starts_with(HASHED) => return StatusCode::NOT_FOUND.into_response(),
        // The routes of the console, such as /chat: the page, which routes by itself.
        None => match assets.get("index.html") {
            Some(body) => ("index.html", body),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let cache = if name.starts_with(HASHED) {
        IMMUTABLE
    } else {
        "no-cache"
    };
    let mut res = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(body)
    });
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(content_type(name)));
    h.insert(CONTENT_LENGTH, HeaderValue::from(body.len()));
    h.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(CONTENT_SECURITY_POLICY, state.console.csp());
    res
}

/// The headers of every response, APIs included.
pub async fn security_headers(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let mut set = |name: HeaderName, value: &'static str| {
        h.insert(name, HeaderValue::from_static(value));
    };
    set(X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(REFERRER_POLICY, "no-referrer");
    set(
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    );
    // For the browsers that do not read frame-ancestors.
    set(X_FRAME_OPTIONS, "DENY");
    set(
        HeaderName::from_static("permissions-policy"),
        "camera=(), microphone=(), geolocation=()",
    );
    // Only where the browser reaches the installation in https: on http it would be
    // ignored, and a wrong one locks the host out of http for a year.
    if state.public_url.starts_with("https://") {
        set(STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_allows_scripts_only_from_the_console() {
        let p = csp(None);
        assert!(p.contains("script-src 'self';"), "{p}");
        assert!(p.contains("connect-src 'self';"), "{p}");
        assert!(p.contains("object-src 'none'"), "{p}");
        assert!(p.contains("frame-ancestors 'none'"), "{p}");
        // No inline script, no eval, anywhere.
        let scripts = p.split(';').find(|d| d.contains("script-src")).unwrap();
        assert!(!scripts.contains("unsafe"), "{p}");
    }

    #[test]
    fn the_gateway_origin_enters_connect_src() {
        let policy = Policy::default();
        let with = |url: Option<&str>| {
            policy.set_gateway(&InstallationSettings {
                gateway_url: url.map(str::to_string),
                ..Default::default()
            });
            policy.csp().to_str().unwrap().to_string()
        };
        assert!(with(None).contains("connect-src 'self';"));
        // Only the origin: no path, no default port.
        assert!(
            with(Some("https://gw.example.com:443/base"))
                .contains("connect-src 'self' https://gw.example.com;")
        );
        assert!(
            with(Some("http://127.0.0.1:9088"))
                .contains("connect-src 'self' http://127.0.0.1:9088;")
        );
        // Back to none when the address is removed.
        assert!(with(None).contains("connect-src 'self';"));
        assert_eq!(origin("ftp://example.com"), None);
        assert_eq!(origin("not a url"), None);
    }

    #[test]
    fn api_paths_are_never_the_console() {
        for p in [
            "/healthz",
            "/admin",
            "/admin/v1/nope",
            "/admin/v2",
            "/distribution/v1/x",
            "/scim/v2/Nope",
        ] {
            assert!(is_api(p), "{p}");
        }
        for p in [
            "/",
            "/chat",
            "/administrators",
            "/healthz/x",
            "/assets/a.js",
        ] {
            assert!(!is_api(p), "{p}");
        }
    }

    #[test]
    fn files_have_the_type_their_extension_says() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            content_type("assets/index-BBuTMiH9.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("assets/a.b.css"), "text/css; charset=utf-8");
        assert_eq!(content_type("assets/inter.woff2"), "font/woff2");
        assert_eq!(content_type("favicon.svg"), "image/svg+xml");
        assert_eq!(content_type("LICENSE"), "application/octet-stream");
    }
}
