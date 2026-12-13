//! A small OpenID provider for development and tests: discovery, authorization code
//! with PKCE (S256), RS256 ID tokens, JWKS. It knows a fixed list of people and logs one
//! in without a password, so it must never face a real network.
//!
//! The login page lists the configured people; with `login_hint` equal to one of their
//! emails it skips the page and redirects at once, which is what tests use.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, sha2::Sha256 as RsaSha256};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A person the provider can log in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub sub: String,
    pub email: String,
    #[serde(default = "yes")]
    pub email_verified: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct Config {
    pub client_id: String,
    pub client_secret: String,
    pub users: Vec<User>,
}

struct Grant {
    user: User,
    client_id: String,
    redirect_uri: String,
    nonce: Option<String>,
    challenge: Option<String>,
}

struct Inner {
    issuer: String,
    config: Config,
    key: RsaPrivateKey,
    codes: Mutex<HashMap<String, Grant>>,
}

/// A running provider.
pub struct DevOidc {
    pub issuer: String,
    pub addr: SocketAddr,
    inner: Arc<Inner>,
}

impl DevOidc {
    /// Starts on `addr` (port 0 picks a free one) and serves until the runtime stops.
    pub async fn start(addr: SocketAddr, config: Config) -> anyhow::Result<Self> {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let issuer = format!("http://{addr}");
        let key = RsaPrivateKey::new(&mut rand_core::OsRng, 2048)?;
        let inner = Arc::new(Inner {
            issuer: issuer.clone(),
            config,
            key,
            codes: Mutex::new(HashMap::new()),
        });
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .route("/approve", get(approve))
            .route("/token", post(token))
            .with_state(inner.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });
        Ok(Self {
            issuer,
            addr,
            inner,
        })
    }

    /// Signs an arbitrary ID token with the provider key (tests of refusals).
    pub fn sign(&self, claims: &Value) -> String {
        sign(&self.inner.key, claims)
    }
}

fn sign(key: &RsaPrivateKey, claims: &Value) -> String {
    let header = json!({"alg": "RS256", "typ": "JWT", "kid": "dev"});
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let sig = SigningKey::<RsaSha256>::new(key.clone()).sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig.to_vec()))
}

async fn discovery(State(s): State<Arc<Inner>>) -> Json<Value> {
    let i = &s.issuer;
    Json(json!({
        "issuer": i,
        "authorization_endpoint": format!("{i}/authorize"),
        "token_endpoint": format!("{i}/token"),
        "jwks_uri": format!("{i}/jwks"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": ["openid", "email", "profile"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        "code_challenge_methods_supported": ["S256"],
        "claims_supported": ["sub", "email", "email_verified", "name", "groups"],
    }))
}

async fn jwks(State(s): State<Arc<Inner>>) -> Json<Value> {
    let public = s.key.to_public_key();
    Json(json!({"keys": [{
        "kty": "RSA",
        "use": "sig",
        "alg": "RS256",
        "kid": "dev",
        "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
        "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
    }]}))
}

#[derive(Deserialize)]
struct AuthorizeQuery {
    client_id: String,
    redirect_uri: String,
    response_type: String,
    state: Option<String>,
    nonce: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    login_hint: Option<String>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn authorize(State(s): State<Arc<Inner>>, Query(q): Query<AuthorizeQuery>) -> Response {
    if q.client_id != s.config.client_id || q.response_type != "code" {
        return (StatusCode::BAD_REQUEST, "unknown client or response type").into_response();
    }
    if q.code_challenge.is_some() && q.code_challenge_method.as_deref() != Some("S256") {
        return (StatusCode::BAD_REQUEST, "only S256").into_response();
    }
    if let Some(hint) = &q.login_hint
        && let Some(i) = s.config.users.iter().position(|u| &u.email == hint)
    {
        return issue(&s, q, i);
    }
    // Development page: pick who to be.
    let base = serde_json::to_string(&json!({
        "client_id": q.client_id, "redirect_uri": q.redirect_uri, "state": q.state,
        "nonce": q.nonce, "code_challenge": q.code_challenge,
    }))
    .unwrap_or_default();
    let base = URL_SAFE_NO_PAD.encode(base);
    let items: String = s
        .config
        .users
        .iter()
        .enumerate()
        .map(|(i, u)| {
            format!(
                "<li><a href=\"/approve?r={base}&amp;u={i}\">{}</a> {}</li>",
                esc(&u.email),
                esc(u.name.as_deref().unwrap_or(""))
            )
        })
        .collect();
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>dev-oidc</title>\
         <h1>dev-oidc</h1><p>Development identity provider. Log in as:</p><ul>{items}</ul>"
    ))
    .into_response()
}

#[derive(Deserialize)]
struct ApproveQuery {
    r: String,
    u: usize,
}

async fn approve(State(s): State<Arc<Inner>>, Query(a): Query<ApproveQuery>) -> Response {
    let Some(q) = URL_SAFE_NO_PAD
        .decode(&a.r)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let str_of = |k: &str| q[k].as_str().map(str::to_string);
    let q = AuthorizeQuery {
        client_id: str_of("client_id").unwrap_or_default(),
        redirect_uri: str_of("redirect_uri").unwrap_or_default(),
        response_type: "code".into(),
        state: str_of("state"),
        nonce: str_of("nonce"),
        code_challenge: str_of("code_challenge"),
        code_challenge_method: Some("S256".into()),
        login_hint: None,
    };
    if q.client_id != s.config.client_id || a.u >= s.config.users.len() {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    }
    issue(&s, q, a.u)
}

fn issue(s: &Inner, q: AuthorizeQuery, user: usize) -> Response {
    let code = uuid::Uuid::new_v4().simple().to_string();
    s.codes.lock().unwrap_or_else(|e| e.into_inner()).insert(
        code.clone(),
        Grant {
            user: s.config.users[user].clone(),
            client_id: q.client_id,
            redirect_uri: q.redirect_uri.clone(),
            nonce: q.nonce,
            challenge: q.code_challenge,
        },
    );
    let Ok(mut url) = url::Url::parse(&q.redirect_uri) else {
        return (StatusCode::BAD_REQUEST, "bad redirect_uri").into_response();
    };
    url.query_pairs_mut().append_pair("code", &code);
    if let Some(st) = &q.state {
        url.query_pairs_mut().append_pair("state", st);
    }
    Redirect::to(url.as_str()).into_response()
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
}

fn token_error(code: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": code}))).into_response()
}

async fn token(
    State(s): State<Arc<Inner>>,
    headers: HeaderMap,
    Form(f): Form<TokenForm>,
) -> Response {
    // client_secret_basic, or client_secret_post.
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|b| STANDARD.decode(b).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|b| {
            let (id, secret) = b.split_once(':')?;
            Some((
                url::form_urlencoded::parse(id.as_bytes())
                    .map(|(k, _)| k.into_owned())
                    .next()
                    .unwrap_or_default(),
                url::form_urlencoded::parse(secret.as_bytes())
                    .map(|(k, _)| k.into_owned())
                    .next()
                    .unwrap_or_default(),
            ))
        });
    let (id, secret) = basic.unwrap_or((
        f.client_id.clone().unwrap_or_default(),
        f.client_secret.clone().unwrap_or_default(),
    ));
    if id != s.config.client_id || secret != s.config.client_secret {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid_client"})),
        )
            .into_response();
    }
    if f.grant_type != "authorization_code" {
        return token_error("unsupported_grant_type");
    }
    let Some(g) = s
        .codes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&f.code)
    else {
        return token_error("invalid_grant");
    };
    if g.client_id != id || g.redirect_uri != f.redirect_uri {
        return token_error("invalid_grant");
    }
    if let Some(challenge) = &g.challenge {
        let ok = f
            .code_verifier
            .as_deref()
            .is_some_and(|v| URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes())) == *challenge);
        if !ok {
            return token_error("invalid_grant");
        }
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let mut claims = json!({
        "iss": s.issuer,
        "sub": g.user.sub,
        "aud": id,
        "iat": now,
        "exp": now + 300,
        "email": g.user.email,
        "email_verified": g.user.email_verified,
        "groups": g.user.groups,
    });
    if let Some(n) = &g.nonce {
        claims["nonce"] = json!(n);
    }
    if let Some(n) = &g.user.name {
        claims["name"] = json!(n);
    }
    Json(json!({
        "access_token": uuid::Uuid::new_v4().simple().to_string(),
        "token_type": "Bearer",
        "expires_in": 300,
        "id_token": sign(&s.key, &claims),
    }))
    .into_response()
}
