//! The corporate proxy an installation leaves its network through, and the certificate
//! authority to trust besides the system's (ADR-0067): the options, what `state.json`
//! remembers of them, the files in `secrets/`, and the HTTP clients of `lgw` itself.
//!
//! The state holds the address of the proxy and the checksum of the authority. The
//! credentials are only in `secrets/`: the state says that there are some, nothing more.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use lgw_egress::outbound::{self as egress, ProxyFailure};
use reqwest::blocking::{Client, ClientBuilder};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use url::{Host, Url};

use crate::dir::{InstallDir, Secret, read_secret_file, write_file};
use crate::host::Probe;
use crate::plan::TraceEndpoint;
use crate::render::fits_env_file;
use crate::report::{Code, Failure, Warning, WarningCode};

/// The options of `install` this module reads; `upgrade` changes them.
pub const OPTIONS: &[&str] = &[
    "--outbound-proxy",
    "--outbound-proxy-auth-file",
    "--outbound-ca",
];

/// Where Bifrost downloads what it knows of the models, at every start: without it, it
/// stops. Name and page (docs/spec/bifrost.md).
pub const BIFROST_CATALOG: &str = "getbifrost.ai";
const CATALOG_PAGE: &str = "https://getbifrost.ai/datasheet";

/// What `state.json` remembers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Outbound {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Whether `secrets/outbound-proxy-auth` holds its credentials.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auth: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_sha256: Option<String>,
    /// The host of the trace collector, when it is internal: Bifrost reaches it directly.
    /// Decided when the options change, so that the files depend on the state alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_collector: Option<String>,
}

impl Outbound {
    pub fn is_default(&self) -> bool {
        *self == Outbound::default()
    }
}

/// The values themselves: from the options, or from the installation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pub proxy: Option<String>,
    pub auth: Option<Secret>,
    /// One PEM certificate or more.
    pub ca: Option<String>,
}

/// The options of `upgrade` about the proxy.
#[derive(Clone, Copy, Debug, Default)]
pub struct Removed {
    pub proxy: bool,
    pub ca: bool,
}

fn invalid(message: impl Into<String>, remedy: &str) -> Failure {
    Failure::new(Code::UsageInvalid, message, remedy)
}

fn proxy_address(raw: &str) -> Result<String, Failure> {
    const REMEDY: &str = "Indica il proxy come http://proxy.example.com:3128, senza percorso. Le credenziali vanno in un file, con --outbound-proxy-auth-file.";
    // The value may hold a password by mistake: the message does not repeat it.
    let url = egress::proxy_url(raw)
        .ok()
        .filter(|url| fits_env_file(url.as_str()))
        .ok_or_else(|| invalid("--outbound-proxy non è l'indirizzo di un proxy.", REMEDY))?;
    if on_this_host(&url) {
        return Err(invalid(
            "--outbound-proxy indica questo stesso host: i container non lo raggiungono.",
            "Indica un nome o un indirizzo che si raggiunge anche dai container di Docker.",
        ));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn on_this_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
        }
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        None => false,
    }
}

impl Values {
    /// The options given now, checked.
    pub fn given(
        proxy: Option<&str>,
        auth_file: Option<&PathBuf>,
        ca_file: Option<&PathBuf>,
    ) -> Result<Values, Failure> {
        let proxy = proxy.map(proxy_address).transpose()?;
        let auth = auth_file
            .map(|file| {
                let auth = read_secret_file(file, "--outbound-proxy-auth-file")?;
                let well_formed =
                    egress::Outbound::new(Some("http://proxy"), Some(auth.expose()), None).is_ok();
                if well_formed && fits_env_file(auth.expose()) {
                    return Ok(auth);
                }
                Err(invalid(
                    format!("{} non contiene le credenziali del proxy.", file.display()),
                    "Scrivi nel file utente:password, su una riga e senza apici.",
                ))
            })
            .transpose()?;
        let ca = ca_file
            .map(|file| {
                let refused = |message: String| {
                    invalid(
                        message,
                        "Indica con --outbound-ca solo il certificato della CA, in formato PEM.",
                    )
                };
                let pem = fs::read_to_string(file)
                    .map_err(|_| refused(format!("{} non si legge.", file.display())))?;
                if pem.contains("PRIVATE KEY") {
                    return Err(refused(format!(
                        "{} contiene una chiave privata.",
                        file.display()
                    )));
                }
                egress::Outbound::new(None, None, Some(pem.as_bytes())).map_err(|_| {
                    refused(format!("{} non contiene certificati PEM.", file.display()))
                })?;
                Ok(pem)
            })
            .transpose()?;
        Ok(Values { proxy, auth, ca })
    }

    /// For a new installation: credentials need a proxy.
    pub fn complete(self) -> Result<Values, Failure> {
        if self.auth.is_some() && self.proxy.is_none() {
            return Err(invalid(
                "--outbound-proxy-auth-file vale solo con un proxy.",
                "Aggiungi --outbound-proxy, oppure togli --outbound-proxy-auth-file.",
            ));
        }
        Ok(self)
    }

    /// The values of the installation in `dir`.
    pub fn recorded(dir: &InstallDir, options: &Outbound) -> Result<Values, Failure> {
        let auth = options
            .auth
            .then(|| read_secret_file(&auth_file(dir), "--outbound-proxy-auth-file"))
            .transpose()?;
        let ca = options
            .ca_sha256
            .as_ref()
            .map(|_| {
                let file = ca_file(dir);
                fs::read_to_string(&file)
                    .map_err(|e| Failure::internal(format!("{}: {e}", file.display())))
            })
            .transpose()?;
        Ok(Values {
            proxy: options.proxy.clone(),
            auth,
            ca,
        })
    }

    /// These values with the ones `given` to `upgrade`. The credentials go with their proxy:
    /// another proxy never gets them.
    pub fn changed(&self, given: Values, removed: Removed) -> Result<Values, Failure> {
        let proxy = match (given.proxy, removed.proxy) {
            (_, true) => None,
            (Some(new), _) => Some(new),
            (None, _) => self.proxy.clone(),
        };
        let same = proxy.is_some() && proxy == self.proxy;
        Values {
            auth: given.auth.or_else(|| self.auth.clone().filter(|_| same)),
            ca: given.ca.or_else(|| self.ca.clone().filter(|_| !removed.ca)),
            proxy,
        }
        .complete()
    }

    /// What to remember of these values.
    pub fn options(&self, collector: Option<&TraceEndpoint>) -> Outbound {
        let direct_collector = collector
            .filter(|_| self.proxy.is_some())
            .filter(|url| !self.egress().own_through_proxy_blocking(url.as_str()))
            .and_then(|url| Url::parse(url.as_str()).ok())
            .and_then(|url| url.host_str().map(str::to_string));
        Outbound {
            proxy: self.proxy.clone(),
            auth: self.auth.is_some(),
            ca_sha256: self
                .ca
                .as_ref()
                .map(|pem| hex::encode(Sha256::digest(pem.as_bytes()))),
            direct_collector,
        }
    }

    /// Writes the files of `secrets/`, or removes them; true if something changed.
    pub fn save(&self, dir: &InstallDir) -> Result<bool, Failure> {
        let files = [
            (
                auth_file(dir),
                self.auth.as_ref().map(Secret::expose),
                0o600,
            ),
            // Read by the users of the containers; secrets/ keeps the others out.
            (ca_file(dir), self.ca.as_deref(), 0o644),
        ];
        let mut changed = false;
        for (file, text, mode) in files {
            changed |= match text {
                Some(text) => write_file(&file, text, mode)?,
                None => match fs::remove_file(&file) {
                    Ok(()) => true,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                    Err(e) => return Err(Failure::internal(format!("{}: {e}", file.display()))),
                },
            };
        }
        Ok(changed)
    }

    fn egress(&self) -> egress::Outbound {
        egress::Outbound::new(
            self.proxy.as_deref(),
            self.auth.as_ref().map(Secret::expose),
            self.ca.as_ref().map(String::as_bytes),
        )
        .expect("checked when they were given")
    }

    /// Makes them the way out of this `lgw` too.
    pub fn use_here(&self) {
        self.egress().install();
    }
}

fn auth_file(dir: &InstallDir) -> PathBuf {
    dir.secret("outbound-proxy-auth")
}

pub fn ca_file(dir: &InstallDir) -> PathBuf {
    dir.secret("outbound-ca.pem")
}

/// The client for `url`: through the proxy of the installation, or directly when `url` is
/// internal. Never the proxy of the environment.
pub fn client(url: &str) -> ClientBuilder {
    let outbound = egress::Outbound::installed();
    let builder = Client::builder()
        .no_proxy()
        .tls_certs_merge(outbound.certificates());
    match outbound
        .proxy()
        .filter(|_| outbound.own_through_proxy_blocking(url))
    {
        Some(proxy) => builder.proxy(proxy),
        None => builder,
    }
}

/// The failure to report when `error` came from the proxy and not from the destination.
pub fn failure(error: &reqwest::Error) -> Option<Failure> {
    Some(match egress::proxy_failure(error)? {
        ProxyFailure::Unreachable => Failure::new(
            Code::OutboundProxyUnreachable,
            "Il proxy in uscita non risponde.",
            "Controlla l'indirizzo di --outbound-proxy, e che questo host raggiunga il proxy.",
        ),
        ProxyFailure::Refused => refused(error.url().and_then(Url::host_str)),
    })
}

fn refused(host: Option<&str>) -> Failure {
    let host = host.unwrap_or("la destinazione");
    Failure::new(
        Code::OutboundProxyRefused,
        format!("Il proxy in uscita rifiuta {host}, o le credenziali."),
        "Controlla le credenziali di --outbound-proxy-auth-file, e chiedi a chi gestisce il proxy di permettere la destinazione.",
    )
    .with_details(json!({ "destination": host }))
}

/// For `lgw check`: the proxy answers and lets Bifrost's catalog through.
pub fn check() -> Result<String, Failure> {
    let client = client(CATALOG_PAGE)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(Failure::internal)?;
    let response = client.head(CATALOG_PAGE).send().map_err(|e| {
        failure(&e).unwrap_or_else(|| {
            Failure::new(
                Code::OutboundDestinationUnreachable,
                format!("Il proxy risponde, ma {BIFROST_CATALOG} non si raggiunge: senza, Bifrost non parte."),
                "Se il proxy ispeziona il TLS, indica la sua CA con --outbound-ca; altrimenti chiedi a chi lo gestisce perché la connessione si interrompe.",
            )
            .with_details(json!({ "destination": BIFROST_CATALOG, "reason": chain(&e) }))
        })
    })?;
    // A proxy that inspects TLS refuses with a page of its own.
    if !response.status().is_success() {
        return Err(refused(Some(BIFROST_CATALOG)));
    }
    Ok(format!(
        "Il proxy in uscita risponde e lascia passare {BIFROST_CATALOG}."
    ))
}

/// An error with its causes: the reason of a TLS failure is the last one.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(e) = source {
        text = format!("{text}: {e}");
        source = e.source();
    }
    text
}

/// What the person should know before an installation with these values.
pub fn warnings(values: &Values, probe: &dyn Probe, env: &dyn lgw_config::Env) -> Vec<Warning> {
    let ours = lgw_config::OutboundParameters {
        proxy: values.proxy.clone(),
        ..Default::default()
    };
    let mut warnings = Vec::new();
    if let Some(name) = ours.ignored(env) {
        warnings.push(Warning {
            code: WarningCode::OutboundEnvIgnored,
            message: format!(
                "L'ambiente ha {name}, che lgw e il gateway non usano: se questa rete esce da un proxy, indicalo con --outbound-proxy."
            ),
        });
    }
    if values.proxy.is_some() && probe.docker_proxy().is_some_and(|p| p.is_empty()) {
        warnings.push(Warning {
            code: WarningCode::DockerProxyMissing,
            message: "Docker non ha un proxy suo: se questo host non esce direttamente, non scaricherà le immagini. La pagina prerequisiti.md della guida dice come impostarlo.".into(),
        });
    }
    warnings
}

/// The address of the proxy with its credentials, as `HTTPS_PROXY` wants it.
pub fn with_credentials(proxy: &str, auth: Option<&Secret>) -> Secret {
    let Some((user, password)) = auth.and_then(|a| a.expose().split_once(':')) else {
        return Secret::new(proxy.to_string());
    };
    let (scheme, host) = proxy.split_once("://").unwrap_or(("http", proxy));
    Secret::new(format!(
        "{scheme}://{}:{}@{host}",
        percent_encoded(user),
        percent_encoded(password)
    ))
}

fn percent_encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use super::*;
    use crate::testing::Listening;

    fn proxy(raw: &str) -> Result<Values, Failure> {
        Values::given(Some(raw), None, None)
    }

    fn dir(name: &str) -> InstallDir {
        let root =
            std::env::temp_dir().join(format!("lgw-cli-outbound-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("secrets")).unwrap();
        InstallDir::new(&root)
    }

    #[test]
    fn a_proxy_is_an_address_the_containers_reach_without_credentials() {
        let good = proxy("http://proxy.corp:3128/").unwrap();
        assert_eq!(good.proxy.as_deref(), Some("http://proxy.corp:3128"));
        assert!(proxy("https://10.0.0.9:8443").is_ok());
        for bad in [
            "proxy.corp:3128",
            "socks5://proxy.corp:1080",
            "http://user:hunter2@proxy.corp:3128",
            "http://localhost:3128",
            "http://x.localhost:3128",
            "http://127.0.0.1:3128",
            "http://[::1]:3128",
            "http://[::ffff:127.0.0.1]:3128",
            "http://0.0.0.0:3128",
            "http://pro'xy:3128",
        ] {
            let f = proxy(bad).unwrap_err();
            assert_eq!(f.code, Code::UsageInvalid, "{bad}");
            assert!(!format!("{f:?}").contains("hunter2"));
        }
    }

    #[test]
    fn the_files_are_checked_and_never_repeated() {
        let dir = dir("files");
        let file = |name: &str, text: &str| {
            let path = dir.root().join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let auth = |text: &str| Values::given(None, Some(&file("auth", text)), None);
        assert!(auth("user:a:b$\n").is_ok());
        for bad in ["hunter2", ":hunter2", "user:hun'ter2", "user:hunter2\nx"] {
            let f = auth(bad).unwrap_err();
            assert!(!format!("{f:?}").contains("hun"), "{f:?}");
        }
        let ca = |text: &str| Values::given(None, None, Some(&file("ca.pem", text)));
        assert!(ca("nothing").is_err());
        let key = ca("-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n");
        assert!(key.unwrap_err().message.contains("chiave privata"));
        assert!(auth("user:pw").unwrap().complete().is_err(), "no proxy");
        fs::remove_dir_all(dir.root()).unwrap();
    }

    #[test]
    fn an_upgrade_changes_only_what_it_is_given() {
        let secret = |s: &str| Some(Secret::new(s.into()));
        let now = Values {
            proxy: Some("http://a:1".into()),
            auth: secret("u:p"),
            ca: Some("pem".into()),
        };
        let nothing = Values::default;
        let keep = Removed::default();
        assert_eq!(now.changed(nothing(), keep).unwrap(), now);
        // The same proxy keeps its credentials, another one does not get them.
        let same = Values {
            proxy: now.proxy.clone(),
            ..nothing()
        };
        assert_eq!(now.changed(same, keep).unwrap(), now);
        let other = Values {
            proxy: Some("http://b:1".into()),
            ..nothing()
        };
        let moved = now.changed(other, keep).unwrap();
        assert_eq!((moved.auth, moved.ca), (None, now.ca.clone()));
        let password = Values {
            auth: secret("u:q"),
            ..nothing()
        };
        let renewed = now.changed(password.clone(), keep).unwrap();
        assert_eq!(
            (renewed.proxy, renewed.auth),
            (now.proxy.clone(), secret("u:q"))
        );
        let gone = now
            .changed(
                nothing(),
                Removed {
                    proxy: true,
                    ca: false,
                },
            )
            .unwrap();
        assert_eq!(
            (gone.proxy, gone.auth, gone.ca),
            (None, None, now.ca.clone())
        );
        assert!(nothing().changed(password, keep).is_err(), "no proxy");
    }

    #[test]
    fn what_is_saved_is_read_again_and_the_state_has_no_credentials() {
        let dir = dir("saved");
        let values = Values {
            proxy: Some("http://proxy.corp:3128".into()),
            auth: Some(Secret::new("user:hunter2".into())),
            ca: None,
        };
        assert!(values.save(&dir).unwrap());
        assert!(!values.save(&dir).unwrap(), "nothing new");
        let options = values.options(None);
        let text = serde_json::to_string(&options).unwrap();
        assert_eq!(text, r#"{"proxy":"http://proxy.corp:3128","auth":true}"#);
        assert_eq!(Values::recorded(&dir, &options).unwrap(), values);
        assert!(Values::default().save(&dir).unwrap());
        assert!(!auth_file(&dir).exists());
        fs::remove_dir_all(dir.root()).unwrap();
    }

    #[test]
    fn an_internal_collector_stays_out_of_the_proxy() {
        let values = proxy("http://proxy.corp:3128").unwrap();
        let collector = |host: &str| {
            TraceEndpoint::option(Some(&format!("https://{host}:4318/v1/traces"))).unwrap()
        };
        let inside = collector("otel.internal");
        assert_eq!(
            values.options(inside.as_ref()).direct_collector.as_deref(),
            Some("otel.internal")
        );
        let none = Values::default().options(inside.as_ref());
        assert!(
            none.is_default(),
            "without a proxy there is nothing to avoid"
        );
    }

    #[test]
    fn credentials_are_encoded_in_the_address() {
        let auth = Secret::new("us@er:a:b/$%".into());
        assert_eq!(
            with_credentials("http://proxy:3128", Some(&auth)).expose(),
            "http://us%40er:a%3Ab%2F%24%25@proxy:3128"
        );
        assert_eq!(
            with_credentials("https://proxy", None).expose(),
            "https://proxy"
        );
    }

    #[test]
    fn a_proxy_only_in_the_environment_is_told() {
        struct Env(HashMap<&'static str, &'static str>);
        impl lgw_config::Env for Env {
            fn get(&self, name: &str) -> Option<String> {
                self.0.get(name).map(ToString::to_string)
            }
        }
        let env = Env(HashMap::from([("HTTPS_PROXY", "http://user:hunter2@p:1")]));
        let probe = Listening(BTreeSet::new());
        let codes = |values: &Values| -> Vec<WarningCode> {
            let warnings = warnings(values, &probe, &env);
            assert!(warnings.iter().all(|w| !w.message.contains("hunter2")));
            warnings.iter().map(|w| w.code).collect()
        };
        assert_eq!(codes(&Values::default()), [WarningCode::OutboundEnvIgnored]);
        assert_eq!(
            codes(&proxy("http://proxy.corp:3128").unwrap()),
            [WarningCode::DockerProxyMissing]
        );
    }
}
