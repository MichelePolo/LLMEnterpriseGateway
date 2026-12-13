//! OpenID Connect relying party (ADR-0022): discovery, authorization code flow with PKCE
//! and nonce, ID token validation. Works with any standard provider; Google is only a
//! preset of issuer and scopes. Every outbound call follows the installation egress rules
//! and never follows redirects.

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

use crate::egress::{self, InstallationSettings};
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

/// HTTP client for the OIDC library: egress check on every request, no redirects,
/// bounded time and size.
#[derive(Clone)]
struct Http {
    client: reqwest::Client,
    settings: Arc<InstallationSettings>,
    org: String,
}

impl Http {
    fn new(settings: InstallationSettings, org: &str) -> ApiResult<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(|_| ApiError::internal())?;
        Ok(Self {
            client,
            settings: Arc::new(settings),
            org: org.to_string(),
        })
    }

    async fn send(self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let url = req.uri().to_string();
        egress::check(&self.settings, &self.org, &url)
            .await
            .map_err(|e| HttpError(e.detail))?;
        let (parts, body) = req.into_parts();
        let res = self
            .client
            .request(parts.method, &url)
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(|e| HttpError(format!("request to the identity provider failed: {e}")))?;
        let status = res.status();
        let headers = res.headers().clone();
        let body = res
            .bytes()
            .await
            .map_err(|_| HttpError("unreadable response".into()))?;
        if body.len() > MAX_RESPONSE {
            return Err(HttpError("response too large".into()));
        }
        let mut out = openidconnect::http::Response::builder().status(status);
        if let Some(h) = out.headers_mut() {
            *h = headers;
        }
        out.body(body.to_vec())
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
    let http = Http::new(settings, &idp.organization_id)
        .map_err(|_| LoginError::Provider("http client".into()))?;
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
    let http = Http::new(settings, &idp.organization_id)
        .map_err(|_| LoginError::Provider("http client".into()))?;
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
