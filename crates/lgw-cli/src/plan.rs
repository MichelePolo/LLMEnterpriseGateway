//! The options of `install` and `check`, validated: what installation they describe.
//! Wrong or missing options stop here, before anything touches the host.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::json;
use url::{Host, Url};

use crate::cli::{InstallArgs, Tls};
use crate::dir::{Options, Secret, read_secret_file};
use crate::outbound::Values;
use crate::report::{Code, Failure};

#[derive(Debug)]
pub struct Plan {
    pub outbound: Values,
    otel_traces_endpoint: Option<TraceEndpoint>,
    pub public_url: Url,
    /// The administrator created at the first start: required by `install`.
    pub admin_email: Option<String>,
    pub tls: Tls,
    /// Certificate and key, with `--tls files`.
    pub tls_files: Option<(PathBuf, PathBuf)>,
    pub acme_email: Option<String>,
    /// An external database instead of the PostgreSQL of the compose.
    pub database_url: Option<Secret>,
    pub valkey: bool,
    /// Two read tokens while the repository is private (ADR-0046).
    pub registry_token: Option<Secret>,
    pub releases_token: Option<Secret>,
}

fn missing(option: &str, why: &str) -> Failure {
    Failure::new(
        Code::UsageOptionMissing,
        format!("Manca l'opzione {option}: {why}."),
        format!("Aggiungi {option} e riprova."),
    )
    .with_details(json!({ "option": option }))
}

fn invalid(message: impl Into<String>, remedy: impl Into<String>) -> Failure {
    Failure::new(Code::UsageInvalid, message, remedy)
}

/// A public, complete OTLP/HTTP traces URL shared by the host and the compose
/// network. Validate again on deserialization, before writing JSON or env files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct TraceEndpoint(String);

impl TraceEndpoint {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn option(raw: Option<&str>) -> Result<Option<Self>, Failure> {
        raw.map(|s| Self::try_from(s.to_owned())).transpose().map_err(|why| {
            invalid(why, "Usa https://collector.example.org:4318/v1/traces senza credenziali, query o frammenti.")
        })
    }
}

impl TryFrom<String> for TraceEndpoint {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        const INVALID: &str = "URL di --otel-traces-endpoint non valido.";
        // Do not let URL normalization hide userinfo, control characters, an
        // arbitrary path, or a value that could break compose's single quotes.
        let authority = raw
            .strip_prefix("https://")
            .and_then(|s| s.strip_suffix("/v1/traces"))
            .ok_or(INVALID)?;
        if !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            || authority.ends_with(':')
        {
            return Err(INVALID);
        }
        let url = Url::parse(&raw).map_err(|_| INVALID)?;
        let Some(Host::Domain(host)) = url.host() else {
            return Err(INVALID);
        };
        if host.len() > 253
            || host == "localhost"
            || host.ends_with(".localhost")
            || host
                .split('.')
                .any(|l| l.is_empty() || l.len() > 63 || l.starts_with('-') || l.ends_with('-'))
            || url.port() == Some(0)
        {
            return Err(INVALID);
        }
        Ok(Self(url.into()))
    }
}

impl Plan {
    pub fn from_args(args: &InstallArgs) -> Result<Plan, Failure> {
        let raw = args.public_url.as_deref().ok_or_else(|| {
            missing(
                "--public-url",
                "è l'indirizzo da cui si raggiunge il gateway",
            )
        })?;
        let tls = args
            .tls
            .ok_or_else(|| missing("--tls", "scegli acme, files oppure off"))?;
        let public_url = public_url(raw, tls)?;

        let tls_files = match tls {
            Tls::Files => {
                let cert = args
                    .tls_cert
                    .clone()
                    .ok_or_else(|| missing("--tls-cert", "serve con --tls files"))?;
                let key = args
                    .tls_key
                    .clone()
                    .ok_or_else(|| missing("--tls-key", "serve con --tls files"))?;
                Some((cert, key))
            }
            _ if args.tls_cert.is_some() || args.tls_key.is_some() => {
                return Err(invalid(
                    "--tls-cert e --tls-key valgono solo con --tls files.",
                    "Togli --tls-cert e --tls-key, oppure usa --tls files.",
                ));
            }
            _ => None,
        };
        if let Some(email) = &args.admin_email
            && !looks_like_email(email)
        {
            return Err(invalid(
                format!("--admin-email «{email}» non è un indirizzo email."),
                "Indica l'indirizzo dell'amministratore.",
            ));
        }
        if args.acme_email.is_some() && tls != Tls::Acme {
            return Err(invalid(
                "--acme-email vale solo con --tls acme.",
                "Togli --acme-email, oppure usa --tls acme.",
            ));
        }
        if let Some(email) = &args.acme_email
            && !looks_like_email(email)
        {
            return Err(invalid(
                format!("--acme-email «{email}» non è un indirizzo email."),
                "Indica un indirizzo valido.",
            ));
        }

        let database_url = match &args.database_url_file {
            Some(file) => {
                let url = read_secret_file(file, "--database-url-file")?;
                let scheme_ok = ["postgres://", "postgresql://"]
                    .iter()
                    .any(|s| url.expose().starts_with(s));
                if !scheme_ok {
                    // The value is a secret: the message names the file, never the content.
                    return Err(invalid(
                        format!(
                            "Il file {} non contiene un URL postgres:// o postgresql://.",
                            file.display()
                        ),
                        "Scrivi nel file l'URL del database, su una riga.",
                    ));
                }
                Some(url)
            }
            None => None,
        };
        let registry_token = match &args.registry_token_file {
            Some(file) => Some(read_secret_file(file, "--registry-token-file")?),
            None => None,
        };
        let releases_token = match &args.releases_token_file {
            Some(file) => Some(read_secret_file(file, "--releases-token-file")?),
            None => None,
        };

        let outbound = Values::given(
            args.outbound.outbound_proxy.as_deref(),
            args.outbound.outbound_proxy_auth_file.as_ref(),
            args.outbound.outbound_ca.as_ref(),
        )?
        .complete()?;

        Ok(Plan {
            outbound,
            otel_traces_endpoint: TraceEndpoint::option(args.otel_traces_endpoint.as_deref())?,
            public_url,
            admin_email: args.admin_email.clone(),
            tls,
            tls_files,
            acme_email: args.acme_email.clone(),
            database_url,
            valkey: args.valkey,
            registry_token,
            releases_token,
        })
    }

    /// The options `install` records and compares on the next run, without secrets.
    /// Fails without `--admin-email`, which `install` needs and `check` does not.
    pub fn options(&self) -> Result<Options, Failure> {
        let admin_email = self.admin_email.clone().ok_or_else(|| {
            missing(
                "--admin-email",
                "è l'amministratore che il primo avvio crea",
            )
        })?;
        let absolute = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone());
        Ok(Options {
            outbound: self.outbound.options(self.otel_traces_endpoint.as_ref()),
            otel_traces_endpoint: self.otel_traces_endpoint.clone(),
            public_url: self.public_url_text(),
            admin_email,
            tls: self.tls,
            tls_cert: self.tls_files.as_ref().map(|(c, _)| absolute(c)),
            tls_key: self.tls_files.as_ref().map(|(_, k)| absolute(k)),
            acme_email: self.acme_email.clone(),
            external_database: self.database_url.is_some(),
            valkey: self.valkey,
        })
    }

    /// The public URL without the trailing slash, as the Admin API saves `gateway_url`.
    pub fn public_url_text(&self) -> String {
        self.public_url.as_str().trim_end_matches('/').to_string()
    }

    /// The ports Caddy takes on the host. With TLS, 80 (certificates, redirect to HTTPS)
    /// and the port of the URL; without, the port of the URL, 80 if it names none.
    pub fn public_ports(&self) -> Vec<u16> {
        match self.tls {
            Tls::Acme | Tls::Files => {
                let https = self.public_url.port().unwrap_or(443);
                if https == 80 {
                    vec![80]
                } else {
                    vec![80, https]
                }
            }
            Tls::Off => vec![self.public_url.port().unwrap_or(80)],
        }
    }
}

fn public_url(raw: &str, tls: Tls) -> Result<Url, Failure> {
    let remedy = "Indica l'URL come https://gateway.example.com, senza percorso.";
    let url = Url::parse(raw)
        .map_err(|_| invalid(format!("--public-url «{raw}» non è un URL."), remedy))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid(
            format!("--public-url «{raw}» deve essere http:// o https://."),
            remedy,
        ));
    }
    if url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
    {
        return Err(invalid(
            format!("--public-url «{raw}» deve essere solo schema, nome e porta."),
            remedy,
        ));
    }
    if tls != Tls::Off && url.scheme() != "https" {
        return Err(invalid(
            format!("Con --tls {} l'URL pubblico è https://.", tls_name(tls)),
            "Usa https:// nell'URL, oppure --tls off se il TLS lo fa un proxy davanti.",
        ));
    }
    if tls == Tls::Acme && !is_public_name(&url) {
        return Err(invalid(
            "Con --tls acme serve un nome pubblico nel DNS, non un indirizzo IP o localhost.",
            "Usa un nome che punta a questo host, oppure --tls files o --tls off.",
        ));
    }
    Ok(url)
}

pub fn tls_name(tls: Tls) -> &'static str {
    match tls {
        Tls::Acme => "acme",
        Tls::Files => "files",
        Tls::Off => "off",
    }
}

fn is_public_name(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => {
            name != "localhost" && !name.ends_with(".localhost") && name.contains('.')
        }
        _ => false,
    }
}

fn looks_like_email(s: &str) -> bool {
    matches!(s.split_once('@'), Some((user, domain)) if !user.is_empty() && domain.contains('.') && !s.contains(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(url: &str, tls: Tls) -> InstallArgs {
        InstallArgs {
            public_url: Some(url.into()),
            tls: Some(tls),
            ..InstallArgs::default()
        }
    }

    fn code(args: &InstallArgs) -> Code {
        Plan::from_args(args).unwrap_err().code
    }

    #[test]
    fn traces_need_one_credential_free_https_endpoint_even_in_saved_state() {
        let mut a = args("https://gw.example.org", Tls::Acme);
        a.admin_email = Some("admin@example.org".into());
        for raw in [
            "",
            "http://host/v1/traces",
            "grpc://host:4317",
            "https://host",
            "https://localhost/v1/traces",
            "https://127.1/v1/traces",
            "https://[::1]:4318/v1/traces",
            "https://169.254.169.254/v1/traces",
            "https://bad..name/v1/traces",
            "https://host:0/v1/traces",
            "https://host:65536/v1/traces",
            "https://host:/v1/traces",
            "https://user:pass@host/v1/traces",
            "https://@host/v1/traces",
            "https://host/v1/traces?token=x",
            "https://host/v1/traces#x",
            "https://host/key/../v1/traces",
            "https://host/v1/metrics",
            "https://host'\nINJECT=x/v1/traces",
            "https://host\r/v1/traces",
            "https://%61/v1/traces",
            "https://${TOKEN}/v1/traces",
        ] {
            a.otel_traces_endpoint = Some(raw.into());
            assert_eq!(code(&a), Code::UsageInvalid);
            assert!(serde_json::from_value::<TraceEndpoint>(json!(raw)).is_err());
        }
        let mut legacy = serde_json::to_value(crate::dir::sample_state(47081)).unwrap();
        assert!(legacy["options"].get("otel_traces_endpoint").is_none());
        let old: crate::dir::State = serde_json::from_value(legacy.clone()).unwrap();
        assert!(old.options.otel_traces_endpoint.is_none());
        a.otel_traces_endpoint = Some("https://OTEL.example.org:443/v1/traces".into());
        let opts = Plan::from_args(&a).unwrap().options().unwrap();
        assert_eq!(
            opts.otel_traces_endpoint.unwrap().as_str(),
            "https://otel.example.org/v1/traces"
        );
        legacy["options"]["otel_traces_endpoint"] = json!("https://bad'\nINJECT=x/v1/traces");
        assert!(serde_json::from_value::<crate::dir::State>(legacy).is_err());
    }

    #[test]
    fn the_public_url_decides_the_ports_of_caddy() {
        let ports = |url: &str, tls| Plan::from_args(&args(url, tls)).unwrap().public_ports();
        assert_eq!(ports("https://gw.example.com", Tls::Acme), [80, 443]);
        assert_eq!(ports("https://gw.example.com:8443/", Tls::Acme), [80, 8443]);
        assert_eq!(ports("http://gw.example.com:8080", Tls::Off), [8080]);
        assert_eq!(ports("http://127.0.0.1", Tls::Off), [80]);
        assert_eq!(ports("https://gw.example.com", Tls::Off), [80]);
    }

    #[test]
    fn missing_options_are_named() {
        let mut a = args("https://gw.example.com", Tls::Acme);
        a.public_url = None;
        let f = Plan::from_args(&a).unwrap_err();
        assert_eq!(
            (f.code, f.details.unwrap()["option"].as_str()),
            (Code::UsageOptionMissing, Some("--public-url"))
        );
        let mut a = args("https://gw.example.com", Tls::Acme);
        a.tls = None;
        assert_eq!(code(&a), Code::UsageOptionMissing);
        let mut a = args("https://gw.example.com", Tls::Files);
        a.tls_cert = Some("/etc/ssl/gw.pem".into());
        let f = Plan::from_args(&a).unwrap_err();
        assert_eq!(f.details.unwrap()["option"], "--tls-key");
    }

    #[test]
    fn options_that_contradict_each_other_are_refused() {
        assert_eq!(
            code(&args("http://gw.example.com", Tls::Acme)),
            Code::UsageInvalid
        );
        assert_eq!(
            code(&args("https://10.0.0.5", Tls::Acme)),
            Code::UsageInvalid
        );
        assert_eq!(
            code(&args("https://localhost", Tls::Acme)),
            Code::UsageInvalid
        );
        assert_eq!(
            code(&args("https://gw.example.com/lgw", Tls::Acme)),
            Code::UsageInvalid
        );
        assert_eq!(
            code(&args("ftp://gw.example.com", Tls::Off)),
            Code::UsageInvalid
        );
        assert_eq!(code(&args("gw.example.com", Tls::Off)), Code::UsageInvalid);
        let mut a = args("http://gw.example.com", Tls::Off);
        a.tls_cert = Some("/etc/ssl/gw.pem".into());
        assert_eq!(code(&a), Code::UsageInvalid);
        let mut a = args("https://gw.example.com", Tls::Files);
        (a.tls_cert, a.tls_key) = (Some("c".into()), Some("k".into()));
        a.acme_email = Some("ops@example.com".into());
        assert_eq!(code(&a), Code::UsageInvalid);
        let mut a = args("https://gw.example.com", Tls::Acme);
        a.acme_email = Some("ops".into());
        assert_eq!(code(&a), Code::UsageInvalid);
    }

    #[test]
    fn install_needs_the_administrator_and_records_absolute_paths() {
        let mut a = args("https://gw.example.com:8443/", Tls::Files);
        (a.tls_cert, a.tls_key) = (Some("gw.pem".into()), Some("/etc/ssl/gw.key".into()));
        let plan = Plan::from_args(&a).unwrap();
        let f = plan.options().unwrap_err();
        assert_eq!(f.details.unwrap()["option"], "--admin-email");
        a.admin_email = Some("not an email".into());
        assert_eq!(code(&a), Code::UsageInvalid);
        a.admin_email = Some("admin@example.com".into());
        let options = Plan::from_args(&a).unwrap().options().unwrap();
        assert_eq!(options.public_url, "https://gw.example.com:8443");
        assert!(options.tls_cert.unwrap().is_absolute());
        assert_eq!(options.tls_key.unwrap(), PathBuf::from("/etc/ssl/gw.key"));
        assert!(!options.external_database);
    }

    #[test]
    fn secret_files_are_read_without_showing_them() {
        let dir = std::env::temp_dir().join(format!("lgw-cli-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("db");
        let mut a = args("https://gw.example.com", Tls::Acme);
        a.database_url_file = Some(file.clone());
        assert_eq!(code(&a), Code::SecretFileUnreadable);
        std::fs::write(&file, "mysql://user:hunter2@db/x\n").unwrap();
        let f = Plan::from_args(&a).unwrap_err();
        assert_eq!(f.code, Code::UsageInvalid);
        assert!(
            !format!("{f:?}").contains("hunter2"),
            "the content of a secret file never shows"
        );
        std::fs::write(&file, "postgres://user:hunter2@db/x\n").unwrap();
        let plan = Plan::from_args(&a).unwrap();
        assert_eq!(
            plan.database_url.as_ref().unwrap().expose(),
            "postgres://user:hunter2@db/x"
        );
        assert!(!format!("{plan:?}").contains("hunter2"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
