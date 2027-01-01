//! Whether the registry lets this host pull an image: the token flow of the Docker
//! Registry HTTP API, as `docker pull` does it, up to the manifest of the digest. While
//! the repository is private the person writes a read-only token in a file (ADR-0045).

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::{ACCEPT, WWW_AUTHENTICATE};
use serde_json::json;

use crate::dir::Secret;
use crate::outbound;
use crate::report::{Code, Failure};

const MANIFESTS: &str = "application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.oci.image.manifest.v1+json, \
    application/vnd.docker.distribution.manifest.v2+json";

/// The parts of `host/repository[:tag]@sha256:...`.
#[derive(Debug, PartialEq)]
pub struct Reference {
    pub host: String,
    pub repository: String,
    pub digest: String,
}

impl Reference {
    pub fn parse(reference: &str) -> Option<Reference> {
        let (name, digest) = reference.rsplit_once('@')?;
        // A tag next to the digest does not count for the pull.
        let name = match name.rsplit_once(':') {
            Some((n, tag)) if !tag.contains('/') => n,
            _ => name,
        };
        let (first, rest) = name.split_once('/').unwrap_or(("", name));
        let explicit_host = first.contains('.') || first.contains(':') || first == "localhost";
        let (host, repository) = if explicit_host {
            (first.to_string(), rest.to_string())
        } else if name.contains('/') {
            ("registry-1.docker.io".to_string(), name.to_string())
        } else {
            (
                "registry-1.docker.io".to_string(),
                format!("library/{name}"),
            )
        };
        let host = if host == "docker.io" {
            "registry-1.docker.io".to_string()
        } else {
            host
        };
        Some(Reference {
            host,
            repository,
            digest: digest.to_string(),
        })
    }

    /// Docker speaks plain HTTP only to a registry on the loopback.
    fn base(&self) -> String {
        let name = self
            .host
            .rsplit_once(':')
            .map_or(self.host.as_str(), |(h, _)| h);
        let local = name == "localhost" || name.starts_with("127.") || name == "[::1]";
        format!("{}://{}", if local { "http" } else { "https" }, self.host)
    }
}

fn unreachable(host: &str, reason: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::RegistryUnreachable,
        format!("Il registro {host} non risponde."),
        "Controlla la connessione verso Internet e il DNS, poi riprova. Se questa rete esce da un proxy, indicalo con --outbound-proxy.",
    )
    .with_details(json!({ "registry": host, "reason": reason.to_string() }))
}

fn refused(host: &str, token: Option<&Secret>) -> Failure {
    match token {
        None => Failure::new(
            Code::RegistryTokenMissing,
            format!("Il registro {host} non lascia scaricare le immagini senza un token."),
            "Scrivi in un file il token di sola lettura indicato dalla guida e passalo con --registry-token-file.",
        ),
        Some(_) => Failure::new(
            Code::RegistryUnauthorized,
            format!("Il registro {host} rifiuta il token, oppure non trova l'immagine con quel token."),
            "Controlla che il token sia valido, non scaduto e con il permesso di leggere i pacchetti.",
        ),
    }
    .with_details(json!({ "registry": host }))
}

fn send(request: RequestBuilder, host: &str) -> Result<Response, Failure> {
    request
        .send()
        .map_err(|e| outbound::failure(&e).unwrap_or_else(|| unreachable(host, e)))
}

/// Pulls nothing: reads the manifest of `reference`, as `docker pull` would before
/// downloading. `Ok` holds a message for people.
pub fn check_pull(reference: &str, token: Option<&Secret>) -> Result<String, Failure> {
    let r = Reference::parse(reference)
        .ok_or_else(|| Failure::internal(format!("not an image reference: {reference}")))?;
    let base = r.base();
    let client = outbound::client(&base)
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("lgw/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Failure::internal)?;

    let probe = send(client.get(format!("{base}/v2/")), &r.host)?;
    let bearer = match probe.status() {
        s if s.is_success() => None,
        StatusCode::UNAUTHORIZED => {
            let challenge = probe
                .headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            Some(bearer_token(&client, &r, &challenge, token)?)
        }
        s => return Err(unreachable(&r.host, format!("HTTP {s} on /v2/"))),
    };

    let mut head = client
        .head(format!("{base}/v2/{}/manifests/{}", r.repository, r.digest))
        .header(ACCEPT, MANIFESTS);
    if let Some(b) = &bearer {
        head = head.bearer_auth(b.expose());
    }
    let manifest = send(head, &r.host)?;
    match manifest.status() {
        s if s.is_success() => Ok(format!(
            "Il registro {} lascia scaricare le immagini.",
            r.host
        )),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            Err(refused(&r.host, token))
        }
        s => Err(unreachable(&r.host, format!("HTTP {s} on the manifest"))),
    }
}

/// The value of a parameter of a `Bearer realm="...",service="..."` challenge.
fn param(challenge: &str, key: &str) -> Option<String> {
    let start = challenge.find(&format!("{key}=\""))? + key.len() + 2;
    let end = challenge[start..].find('"')? + start;
    Some(challenge[start..end].to_string())
}

fn bearer_token(
    client: &Client,
    r: &Reference,
    challenge: &str,
    token: Option<&Secret>,
) -> Result<Secret, Failure> {
    if !challenge
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("bearer")
    {
        return Err(refused(&r.host, token));
    }
    let realm = param(challenge, "realm")
        .ok_or_else(|| unreachable(&r.host, "a challenge without realm"))?;
    let mut query = vec![(
        "scope".to_string(),
        format!("repository:{}:pull", r.repository),
    )];
    if let Some(service) = param(challenge, "service") {
        query.push(("service".to_string(), service));
    }
    let url = url::Url::parse_with_params(&realm, &query)
        .map_err(|e| unreachable(&r.host, format!("realm: {e}")))?;
    let mut req = client.get(url);
    if let Some(t) = token {
        // The registries of the guide ignore the user name of a token.
        req = req.basic_auth("lgw", Some(t.expose()));
    }
    let resp = send(req, &r.host)?;
    if matches!(
        resp.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Err(refused(&r.host, token));
    }
    if !resp.status().is_success() {
        return Err(unreachable(
            &r.host,
            format!("HTTP {} from the token service", resp.status()),
        ));
    }
    let body: serde_json::Value = resp.json().map_err(|e| unreachable(&r.host, e))?;
    body.get("token")
        .or_else(|| body.get("access_token"))
        .and_then(|t| t.as_str())
        .map(|t| Secret::new(t.to_string()))
        .ok_or_else(|| unreachable(&r.host, "the token service answered without a token"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Reply, serve};

    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn references_name_host_repository_and_digest() {
        let r = Reference::parse(&format!(
            "ghcr.io/michelepolo/llmenterprisegateway/gateway@{DIGEST}"
        ))
        .unwrap();
        assert_eq!(
            (r.host.as_str(), r.repository.as_str()),
            ("ghcr.io", "michelepolo/llmenterprisegateway/gateway")
        );
        let r =
            Reference::parse(&format!("docker.io/library/caddy:2.11.9-alpine@{DIGEST}")).unwrap();
        assert_eq!(
            (r.host.as_str(), r.repository.as_str()),
            ("registry-1.docker.io", "library/caddy")
        );
        let r = Reference::parse(&format!("localhost:5000/lgw/control-plane@{DIGEST}")).unwrap();
        assert_eq!(
            (r.host.as_str(), r.base().as_str()),
            ("localhost:5000", "http://localhost:5000")
        );
        let r = Reference::parse(&format!("caddy@{DIGEST}")).unwrap();
        assert_eq!(r.repository, "library/caddy");
        assert_eq!(r.digest, DIGEST);
        assert_eq!(Reference::parse("ghcr.io/x/y:1.0"), None);
    }

    #[test]
    fn an_open_registry_on_the_loopback_is_read_without_a_token() {
        let (port, requests) = serve(vec![Reply::status(200), Reply::status(200)]);
        let reference = format!("127.0.0.1:{port}/lgw/control-plane@{DIGEST}");
        assert!(check_pull(&reference, None).is_ok());
        let seen: Vec<String> = requests.try_iter().map(|r| r.request_line).collect();
        assert_eq!(
            seen,
            [
                "GET /v2/ HTTP/1.1".to_string(),
                format!("HEAD /v2/lgw/control-plane/manifests/{DIGEST} HTTP/1.1")
            ]
        );
    }

    fn private_registry(
        token_answer: Reply,
        manifest: Reply,
    ) -> (u16, std::sync::mpsc::Receiver<crate::testing::Request>) {
        // The realm points to the same fake server, which answers in order.
        let (port, requests) = serve(vec![
            Reply::status(401).header(
                "www-authenticate",
                "Bearer realm=\"http://127.0.0.1:{port}/token\",service=\"reg\"",
            ),
            token_answer,
            manifest,
        ]);
        (port, requests)
    }

    #[test]
    fn a_private_registry_asks_for_the_token_file() {
        let (port, _) = private_registry(Reply::status(401), Reply::status(200));
        let f = check_pull(&format!("127.0.0.1:{port}/lgw/gateway@{DIGEST}"), None).unwrap_err();
        assert_eq!(f.code, Code::RegistryTokenMissing);
        let (port, _) = private_registry(
            Reply::json(200, r#"{"token":"anonymous"}"#),
            Reply::status(404),
        );
        let f = check_pull(&format!("127.0.0.1:{port}/lgw/gateway@{DIGEST}"), None).unwrap_err();
        assert_eq!(
            f.code,
            Code::RegistryTokenMissing,
            "GHCR hides a private image as not found"
        );
    }

    #[test]
    fn a_token_goes_to_the_token_service_and_its_bearer_to_the_manifest() {
        let (port, requests) = private_registry(
            Reply::json(200, r#"{"token":"pull-bearer"}"#),
            Reply::status(200),
        );
        let token = Secret::new("ghp_readonly".into());
        assert!(
            check_pull(
                &format!("127.0.0.1:{port}/lgw/gateway@{DIGEST}"),
                Some(&token)
            )
            .is_ok()
        );
        let seen: Vec<_> = requests.try_iter().collect();
        assert!(
            seen[1]
                .request_line
                .starts_with("GET /token?scope=repository%3Algw%2Fgateway%3Apull&service=reg ")
        );
        // "lgw:ghp_readonly" in base64.
        assert_eq!(
            seen[1].header("authorization"),
            Some("Basic bGd3OmdocF9yZWFkb25seQ==")
        );
        assert_eq!(seen[2].header("authorization"), Some("Bearer pull-bearer"));
    }

    #[test]
    fn a_refused_token_is_unauthorized_and_a_dead_registry_unreachable() {
        let (port, _) = private_registry(Reply::status(403), Reply::status(200));
        let token = Secret::new("ghp_expired".into());
        let f = check_pull(
            &format!("127.0.0.1:{port}/lgw/gateway@{DIGEST}"),
            Some(&token),
        )
        .unwrap_err();
        assert_eq!(f.code, Code::RegistryUnauthorized);
        assert!(!format!("{f:?}").contains("ghp_expired"));
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let f = check_pull(&format!("127.0.0.1:{closed}/lgw/gateway@{DIGEST}"), None).unwrap_err();
        assert_eq!(f.code, Code::RegistryUnreachable);
    }
}
