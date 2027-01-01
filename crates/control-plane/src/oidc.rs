//! OpenID Connect relying party (ADR-0022): discovery, authorization code flow with PKCE
//! and nonce, ID token validation. Works with any standard provider; Google is only a
//! preset of issuer and scopes. Every outbound call follows the installation egress rules
//! at every connection (ADR-0038), ignores the proxy of the environment, never follows
//! redirects and reads at most 1 MiB, counted while the response arrives.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm, CoreProviderMetadata,
};
use openidconnect::{
    AuthorizationCode, ClaimsVerificationError, ClientId, ClientSecret, CsrfToken, HttpRequest,
    HttpResponse, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, Scope, TokenResponse,
};
use serde_json::Value;

use lgw_provider_probe::egress::outbound::{Route, proxy_failure};
use lgw_provider_probe::egress::{self as rules, Refusal, Rules};

use crate::egress::InstallationSettings;
use crate::error::{ApiError, ApiResult};

/// Issuer of Google accounts, preset by the `google` kind.
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";
/// Provider metadata and signing keys are kept this long; a signature that does not
/// verify with cached keys triggers one refresh (key rotation).
const METADATA_TTL: Duration = Duration::from_secs(600);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE: usize = 1 << 20;

/// Identity provider settings needed for a login, with the decrypted client secret.
#[derive(Clone)]
pub struct IdpConfig {
    pub id: String,
    pub organization_id: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: Vec<String>,
}

/// Cache of provider metadata by issuer and organization.
#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<(String, String), (Instant, CoreProviderMetadata)>>,
}

impl Cache {
    fn get(&self, key: &(String, String)) -> Option<CoreProviderMetadata> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .get(key)
            .filter(|(at, _)| at.elapsed() < METADATA_TTL)
            .map(|(_, m)| m.clone())
    }

    fn put(&self, key: (String, String), meta: CoreProviderMetadata) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.insert(key, (Instant::now(), meta));
    }

    pub fn forget(&self, issuer: &str) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(i, _), _| i != issuer);
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct HttpError(String);

/// HTTP client for the OIDC library: the egress rules of the identity provider's
/// organization at every connection, no proxy from the environment, no redirects, bounded
/// time and size.
#[derive(Clone)]
struct Http {
    rules: Rules,
    /// Clients by way: the resolver of a direct one checks the addresses for one port.
    clients: Arc<Mutex<HashMap<Route, reqwest::Client>>>,
    org: String,
}

impl Http {
    fn new(settings: InstallationSettings, org: &str) -> Self {
        Self {
            rules: Rules::new(settings.egress_allowlist.into(), org),
            clients: Arc::default(),
            org: org.to_string(),
        }
    }

    fn client(&self, route: Route) -> Result<reqwest::Client, HttpError> {
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = clients.get(&route) {
            return Ok(c.clone());
        }
        let outbound = self.rules.outbound();
        let builder = match route {
            Route::Direct(port) => outbound
                .direct()
                .dns_resolver(Arc::new(self.rules.resolver(port))),
            Route::Proxy => outbound.proxied(),
        };
        let client = builder
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|_| HttpError("the HTTP client could not start".into()))?;
        clients.insert(route, client.clone());
        Ok(client)
    }

    async fn send(self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let url = reqwest::Url::parse(&req.uri().to_string())
            .map_err(|_| HttpError("not a valid URL".into()))?;
        // A host written as an IP address is checked here; a name by the client's resolver.
        let route = self.rules.route(&url).await.map_err(|r| match r {
            Refusal::Denied(why) | Refusal::Unresolved(why) => HttpError(why),
            Refusal::Invalid(why) => HttpError(why.into()),
        })?;
        let (parts, body) = req.into_parts();
        let mut res = self
            .client(route)?
            .request(parts.method, url)
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(|e| match rules::denied(&e) {
                Some(d) => HttpError(d.0.clone()),
                None => match proxy_failure(&e) {
                    Some(failure) => HttpError(failure.to_string()),
                    None => HttpError(format!("request to the identity provider failed: {e}")),
                },
            })?;
        let status = res.status();
        let headers = res.headers().clone();
        let too_large = || HttpError("response too large".into());
        if res
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE as u64)
        {
            return Err(too_large());
        }
        let mut body = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|_| HttpError("unreadable response".into()))?
        {
            if body.len() + chunk.len() > MAX_RESPONSE {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        let mut out = openidconnect::http::Response::builder().status(status);
        if let Some(h) = out.headers_mut() {
            *h = headers;
        }
        out.body(body)
            .map_err(|_| HttpError("invalid response".into()))
    }
}

/// Checks that an issuer is an acceptable URL: https, or http only on loopback for
/// development and local test providers.
pub fn validate_issuer(issuer: &str) -> ApiResult<()> {
    let bad = || ApiError::validation("/issuer", "https URL of the OpenID provider");
    let url = url::Url::parse(issuer).map_err(|_| bad())?;
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
        return Err(bad());
    }
    match url.scheme() {
        "https" => Ok(()),
        "http" if matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) => Ok(()),
        _ => Err(bad()),
    }
}

async fn metadata(
    cache: &Cache,
    http: &Http,
    issuer: &str,
    fresh: bool,
) -> Result<CoreProviderMetadata, LoginError> {
    let key = (issuer.to_string(), http.org.clone());
    if !fresh && let Some(m) = cache.get(&key) {
        return Ok(m);
    }
    let issuer_url = IssuerUrl::new(issuer.to_string())
        .map_err(|_| LoginError::Provider("bad issuer".into()))?;
    let send = |req: HttpRequest| http.clone().send(req);
    let meta = CoreProviderMetadata::discover_async(issuer_url, &send)
        .await
        .map_err(|e| LoginError::Provider(format!("discovery failed: {e}")))?;
    cache.put(key, meta.clone());
    Ok(meta)
}

/// A login sent to the identity provider; the caller stores state, nonce and verifier.
pub struct Started {
    pub authorization_url: String,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

/// Why a login failed. The browser gets only the code; details go to the log.
#[derive(Debug)]
pub enum LoginError {
    /// The identity provider could not be reached or answered something unexpected.
    Provider(String),
    /// The ID token did not verify.
    InvalidToken(String),
}

impl LoginError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Provider(_) => "identity_provider_error",
            Self::InvalidToken(_) => "invalid_id_token",
        }
    }
}

/// Starts the authorization code flow with PKCE (S256) and a nonce.
pub async fn start(
    cache: &Cache,
    settings: InstallationSettings,
    idp: &IdpConfig,
    redirect_uri: &str,
    login_hint: Option<&str>,
) -> Result<Started, LoginError> {
    let http = Http::new(settings, &idp.organization_id);
    let meta = metadata(cache, &http, &idp.issuer, false).await?;
    let client = CoreClient::from_provider_metadata(
        meta,
        ClientId::new(idp.client_id.clone()),
        Some(ClientSecret::new(idp.client_secret.clone())),
    )
    .set_redirect_uri(
        RedirectUrl::new(redirect_uri.to_string())
            .map_err(|_| LoginError::Provider("bad redirect URI".into()))?,
    );
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let mut req = client
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .set_pkce_challenge(challenge);
    for s in idp.scopes.iter().filter(|s| *s != "openid") {
        req = req.add_scope(Scope::new(s.clone()));
    }
    if let Some(hint) = login_hint {
        req = req.add_extra_param("login_hint", hint);
    }
    let (url, state, nonce) = req.url();
    Ok(Started {
        authorization_url: url.to_string(),
        state: state.secret().clone(),
        nonce: nonce.secret().clone(),
        pkce_verifier: verifier.secret().clone(),
    })
}

/// Identity proven by a verified ID token.
#[derive(Debug, Clone)]
pub struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    /// All claims of the verified token, for group and domain mappings.
    pub claims: Value,
}

/// Exchanges the code and verifies the ID token: signature with the provider keys,
/// issuer, audience, expiry and nonce.
pub async fn finish(
    cache: &Cache,
    settings: InstallationSettings,
    idp: &IdpConfig,
    redirect_uri: &str,
    code: &str,
    pkce_verifier: &str,
    nonce: &str,
) -> Result<VerifiedIdentity, LoginError> {
    let http = Http::new(settings, &idp.organization_id);
    let client_for = |meta: CoreProviderMetadata| -> Result<_, LoginError> {
        Ok(CoreClient::from_provider_metadata(
            meta,
            ClientId::new(idp.client_id.clone()),
            Some(ClientSecret::new(idp.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(redirect_uri.to_string())
                .map_err(|_| LoginError::Provider("bad redirect URI".into()))?,
        ))
    };
    let client = client_for(metadata(cache, &http, &idp.issuer, false).await?)?;
    let send = |req: HttpRequest| http.clone().send(req);
    let token = client
        .exchange_code(AuthorizationCode::new(code.to_string()))
        .map_err(|e| LoginError::Provider(format!("no token endpoint: {e}")))?
        .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier.to_string()))
        .request_async(&send)
        .await
        .map_err(|e| LoginError::Provider(format!("code exchange failed: {e}")))?;
    let _ = token.access_token();
    let id_token = token
        .id_token()
        .ok_or_else(|| LoginError::InvalidToken("no id_token in the token response".into()))?;
    let nonce = Nonce::new(nonce.to_string());
    let algs = vec![
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        CoreJwsSigningAlgorithm::RsaSsaPssSha256,
        CoreJwsSigningAlgorithm::EcdsaP256Sha256,
    ];
    let verified = {
        let verifier = client.id_token_verifier().set_allowed_algs(algs.clone());
        match id_token.claims(&verifier, &nonce) {
            Ok(c) => Ok(identity(c)),
            Err(ClaimsVerificationError::SignatureVerification(_)) => Err(true),
            Err(e) => return Err(LoginError::InvalidToken(e.to_string())),
        }
    };
    let mut verified = match verified {
        Ok(v) => v,
        Err(_) => {
            // The provider may have rotated its keys: one refresh, then give up.
            let client = client_for(metadata(cache, &http, &idp.issuer, true).await?)?;
            let verifier = client.id_token_verifier().set_allowed_algs(algs);
            identity(
                id_token
                    .claims(&verifier, &nonce)
                    .map_err(|e| LoginError::InvalidToken(e.to_string()))?,
            )
        }
    };
    // The signature is verified: the payload can be read as plain JSON for the claims
    // that the standard types do not carry (groups, hd).
    verified.claims = id_token
        .to_string()
        .split('.')
        .nth(1)
        .and_then(|p| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(p)
                .ok()
        })
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    Ok(verified)
}

fn identity(c: &openidconnect::core::CoreIdTokenClaims) -> VerifiedIdentity {
    VerifiedIdentity {
        issuer: c.issuer().as_str().to_string(),
        subject: c.subject().as_str().to_string(),
        email: c.email().map(|e| e.as_str().to_lowercase()),
        email_verified: c.email_verified().unwrap_or(false),
        name: c
            .name()
            .and_then(|n| n.get(None))
            .map(|n| n.as_str().to_string()),
        claims: Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, Bytes};
    use axum::http::{StatusCode, header};
    use axum::routing::get;
    use serde_json::json;

    use super::*;

    const ORG: &str = "org_default01";

    fn http(allowlist: Value) -> Http {
        let settings = serde_json::from_value(json!({ "egress_allowlist": allowlist })).unwrap();
        Http::new(settings, ORG)
    }

    async fn call(http: &Http, url: &str) -> Result<HttpResponse, HttpError> {
        let req = openidconnect::http::Request::builder()
            .uri(url)
            .body(Vec::new())
            .unwrap();
        http.clone().send(req).await
    }

    /// Chunked body with no length: the limit can only be counted while it arrives.
    fn chunked(total: usize) -> Body {
        let chunk = 64 * 1024;
        let chunks = (0..total.div_ceil(chunk)).map(move |i| {
            let len = chunk.min(total - i * chunk);
            Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; len]))
        });
        Body::from_stream(futures::stream::iter(chunks))
    }

    async fn serve() -> u16 {
        let app = axum::Router::new()
            .route("/", get(|| async { "{}" }))
            .route(
                "/moved",
                get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/")]) }),
            )
            .route("/exactly", get(|| async { chunked(MAX_RESPONSE) }))
            .route("/streamed", get(|| async { chunked(MAX_RESPONSE + 1) }))
            .route("/declared", get(|| async { vec![b'x'; MAX_RESPONSE + 1] }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    }

    #[tokio::test]
    async fn the_identity_provider_is_reached_only_where_the_rules_allow() {
        let port = serve().await;
        let by_ip = format!("http://127.0.0.1:{port}/");
        let by_name = format!("http://localhost:{port}/");

        // No rule: a loopback address is refused, written as an IP or behind a name.
        let closed = http(json!([]));
        for url in [&by_ip, &by_name] {
            let err = call(&closed, url).await.unwrap_err();
            assert!(err.0.contains("egress allowlist"), "{url}: {err}");
        }

        // A rule for another organization does not open the way.
        let other =
            http(json!([{ "cidr_or_host": "127.0.0.1/32", "organization_ids": ["org_other"] }]));
        assert!(call(&other, &by_ip).await.is_err());
        assert!(call(&other, &by_name).await.is_err());

        // The organization's rule does, with the IP and with the name.
        let open = http(json!([{ "cidr_or_host": "127.0.0.1/32", "organization_ids": [ORG] }]));
        for url in [&by_ip, &by_name] {
            let res = call(&open, url).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{url}");
        }

        // A redirect comes back as it is, never followed.
        let res = call(&open, &format!("{by_ip}moved")).await.unwrap();
        assert_eq!(res.status(), StatusCode::FOUND);
    }

    #[tokio::test]
    async fn a_response_over_one_mebibyte_is_refused_while_it_arrives() {
        let port = serve().await;
        let open = http(json!([{ "cidr_or_host": "127.0.0.1/32" }]));
        let url = |path: &str| format!("http://127.0.0.1:{port}/{path}");

        let res = call(&open, &url("exactly")).await.unwrap();
        assert_eq!(res.body().len(), MAX_RESPONSE);

        for path in ["streamed", "declared"] {
            let err = call(&open, &url(path)).await.unwrap_err();
            assert_eq!(err.0, "response too large", "{path}");
        }
    }
}
