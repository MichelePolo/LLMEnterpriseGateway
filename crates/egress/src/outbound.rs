//! The corporate proxy an installation leaves its network through (ADR-0067): who goes
//! through it, who is reached directly, and the HTTP clients of both ways.
//!
//! The proxy resolves the names itself, so the check after the DNS lookup does not hold
//! alone. Three rules stand in for it: only `https` goes through the proxy, where the server
//! must prove its name; what the local DNS answers is checked first; names that are clearly
//! internal are refused when the local DNS does not know them.
//!
//! A process has one proxy, read once at the start with [`Outbound::install`]. Every
//! [`crate::Rules`] takes it from there, so no caller can forget it.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::{Certificate, ClientBuilder};

use crate::{Refusal, forbidden, internal};

/// Longest wait for the local DNS before a name counts as unknown: behind a proxy the DNS
/// of the network may drop the questions about public names.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

/// Names nobody outside the network can own. `home.arpa` is RFC 8375.
const INTERNAL_SUFFIXES: [&str; 4] = [".internal", ".local", ".localhost", ".home.arpa"];

#[derive(Default)]
struct Settings {
    proxy: Option<url::Url>,
    /// User name and password.
    credentials: Option<(String, String)>,
    certificates: Vec<Certificate>,
}

/// The way out of the network: the proxy, if there is one, and the certificate authorities
/// to trust besides the system's. `Debug` never shows the credentials.
#[derive(Clone, Default)]
pub struct Outbound(Arc<Settings>);

impl std::fmt::Debug for Outbound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outbound")
            .field("proxy", &self.0.proxy.as_ref().map(url::Url::as_str))
            .field("credentials", &self.0.credentials.is_some())
            .field("certificates", &self.0.certificates.len())
            .finish()
    }
}

static INSTALLED: OnceLock<Outbound> = OnceLock::new();

/// Parses the address of a proxy: `http` or `https`, a host, and nothing else.
pub fn proxy_url(raw: &str) -> Result<url::Url, &'static str> {
    let url = url::Url::parse(raw).map_err(|_| "not a valid URL")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https proxies");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("no user name or password in the URL");
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err("no path, query or fragment");
    }
    match url.host() {
        None => Err("no host"),
        Some(url::Host::Ipv4(ip)) if forbidden(ip.into()) => Err("a link-local address"),
        Some(url::Host::Ipv6(ip)) if forbidden(ip.into()) => Err("a link-local address"),
        Some(_) => Ok(url),
    }
}

/// Splits `user:password`; the password may contain colons.
fn credentials(raw: &str) -> Result<(String, String), &'static str> {
    match raw.trim_end_matches(['\r', '\n']).split_once(':') {
        Some((user, password)) if !user.is_empty() && !raw.contains('\0') => {
            Ok((user.into(), password.into()))
        }
        _ => Err("not in the form user:password"),
    }
}

impl Outbound {
    /// `auth` is `user:password`, `ca` a PEM file with one certificate or more. The reasons
    /// of a refusal never repeat a value.
    pub fn new(
        proxy: Option<&str>,
        auth: Option<&str>,
        ca: Option<&[u8]>,
    ) -> Result<Self, &'static str> {
        if auth.is_some() && proxy.is_none() {
            return Err("credentials without a proxy");
        }
        let certificates = match ca {
            None => Vec::new(),
            Some(pem) => Certificate::from_pem_bundle(pem)
                .ok()
                .filter(|found| !found.is_empty())
                .ok_or("no certificate in PEM form")?,
        };
        Ok(Self(Arc::new(Settings {
            proxy: proxy.map(proxy_url).transpose()?,
            credentials: auth.map(credentials).transpose()?,
            certificates,
        })))
    }

    /// Reads the parameters a process starts with. The error names the parameter, never its
    /// value.
    pub fn from_parameters(
        proxy: Option<&str>,
        auth: Option<&str>,
        ca_file: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        let ca = ca_file.map(std::fs::read).transpose();
        let ca = ca.map_err(|e| format!("cannot read GATEWAY_OUTBOUND_CA_FILE: {e}"))?;
        Self::new(proxy, auth, ca.as_deref())
            .map_err(|why| format!("invalid GATEWAY_OUTBOUND_* parameters: {why}"))
    }

    /// Makes this the way out of the whole process. Only the first call counts.
    pub fn install(self) {
        let _ = INSTALLED.set(self);
    }

    /// The way out of this process: direct, when nothing was installed.
    pub fn installed() -> Self {
        INSTALLED.get().cloned().unwrap_or_default()
    }

    pub fn has_proxy(&self) -> bool {
        self.0.proxy.is_some()
    }

    /// A client that connects directly. Like every client made here it ignores the proxy
    /// variables of the environment and does not follow redirects.
    pub fn direct(&self) -> ClientBuilder {
        ClientBuilder::new()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .tls_certs_merge(self.0.certificates.iter().cloned())
    }

    /// A client that sends everything through the proxy; a direct one without a proxy, so
    /// the caller decides with [`crate::Rules::route`] and never by this.
    pub fn proxied(&self) -> ClientBuilder {
        match self.proxy() {
            Some(proxy) => self.direct().proxy(proxy),
            None => self.direct(),
        }
    }

    /// For the clients that are not built here (the blocking ones).
    pub fn proxy(&self) -> Option<reqwest::Proxy> {
        let url = self.0.proxy.as_ref()?;
        let proxy = reqwest::Proxy::all(url.as_str()).expect("the address was checked");
        Some(match &self.0.credentials {
            Some((user, password)) => proxy.basic_auth(user, password),
            None => proxy,
        })
    }

    pub fn certificates(&self) -> impl Iterator<Item = Certificate> + '_ {
        self.0.certificates.iter().cloned()
    }

    /// Whether an address of the installation itself (the control plane, the collector) is
    /// reached through the proxy: no administrator chose it in the console, so an internal
    /// one needs no entry of the allowlist.
    fn own_through_proxy(&self, url: &url::Url, found: Option<&[IpAddr]>) -> bool {
        if !self.has_proxy() {
            return false;
        }
        match (literal(url), found) {
            (Some(ip), _) => !internal(ip),
            (None, Some(addresses)) => !addresses.iter().any(|ip| internal(*ip)),
            (None, None) => !url.host_str().is_some_and(internal_name),
        }
    }
}

/// The IP address written in `url`, if its host is one.
pub(crate) fn literal(url: &url::Url) -> Option<IpAddr> {
    match url.host()? {
        url::Host::Ipv4(ip) => Some(ip.into()),
        url::Host::Ipv6(ip) => Some(ip.into()),
        url::Host::Domain(_) => None,
    }
}

/// Whether `host` is a name that only the inside of a network can answer.
pub(crate) fn internal_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !host.contains('.') || INTERNAL_SUFFIXES.iter().any(|s| host.ends_with(s))
}

/// What the local DNS answers; `None` when it does not know the name, or not in time.
pub(crate) async fn lookup(host: &str, port: u16) -> Option<Vec<SocketAddr>> {
    let found = tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host((host, port)));
    let found: Vec<SocketAddr> = found.await.ok()?.ok()?.collect();
    (!found.is_empty()).then_some(found)
}

/// The clients for an address of the installation itself, asked before every call: a name
/// that changes side does not need a restart.
pub struct OwnClient {
    outbound: Outbound,
    direct: reqwest::Client,
    proxied: reqwest::Client,
}

impl OwnClient {
    /// `with` sets the timeouts.
    pub fn new(with: impl Fn(ClientBuilder) -> ClientBuilder) -> Result<Self, reqwest::Error> {
        let outbound = Outbound::installed();
        // The installation chose the address: where it redirects is its choice too.
        let with = |b: ClientBuilder| with(b.redirect(reqwest::redirect::Policy::default()));
        Ok(Self {
            direct: with(outbound.direct()).build()?,
            proxied: with(outbound.proxied()).build()?,
            outbound,
        })
    }

    /// The client for `url`.
    pub async fn to(&self, url: &str) -> &reqwest::Client {
        if !self.outbound.has_proxy() {
            return &self.direct;
        }
        let Ok(url) = url::Url::parse(url) else {
            return &self.direct;
        };
        let found = match (literal(&url), url.host_str()) {
            (None, Some(host)) => lookup(host, 0).await,
            _ => None,
        };
        let found: Option<Vec<IpAddr>> = found.map(|a| a.iter().map(SocketAddr::ip).collect());
        if self.outbound.own_through_proxy(&url, found.as_deref()) {
            &self.proxied
        } else {
            &self.direct
        }
    }
}

/// The blocking twin of [`OwnClient::to`]: whether `url` goes through the proxy of this
/// process.
pub fn own_through_proxy_blocking(url: &str) -> bool {
    let outbound = Outbound::installed();
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    if !outbound.has_proxy() {
        return false;
    }
    let found = url.host_str().filter(|_| literal(&url).is_none());
    let found: Option<Vec<IpAddr>> = found
        .and_then(|host| std::net::ToSocketAddrs::to_socket_addrs(&(host, 0)).ok())
        .map(|found| found.map(|a| a.ip()).collect())
        .filter(|found: &Vec<IpAddr>| !found.is_empty());
    outbound.own_through_proxy(&url, found.as_deref())
}

/// The way to a destination the rules allow.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    /// To this port, with [`crate::Rules::resolver`].
    Direct(u16),
    Proxy,
}

/// Why `url` cannot go through the proxy, if it cannot.
pub(crate) fn proxy_refusal(url: &url::Url, known: bool) -> Option<Refusal> {
    let host = url.host_str().unwrap_or_default();
    if !known && internal_name(host) {
        return Some(Refusal::Denied(format!(
            "{host} is an internal name that does not resolve here"
        )));
    }
    (url.scheme() != "https").then(|| {
        Refusal::Denied(format!(
            "{host} is reached through the outbound proxy, which carries https only: \
             an entry of the installation egress allowlist reaches it directly"
        ))
    })
}

/// What went wrong at the proxy, before the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyFailure {
    Unreachable,
    /// The proxy answered, and refused the destination or our credentials.
    Refused,
}

impl std::fmt::Display for ProxyFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unreachable => "The outbound proxy of the installation does not answer.",
            Self::Refused => {
                "The outbound proxy of the installation refused the destination, or its credentials."
            }
        })
    }
}

/// The failure of the proxy among the sources of `err`, if that is where it failed. The
/// HTTP library names it only in its words (`TunnelError` is private): a test holds them.
pub fn proxy_failure(err: &(dyn std::error::Error + 'static)) -> Option<ProxyFailure> {
    let mut current = Some(err);
    while let Some(e) = current {
        if let Some(what) = e.to_string().strip_prefix("tunnel error: ") {
            return Some(match what {
                "failed to create underlying connection" | "io error establishing tunnel" => {
                    ProxyFailure::Unreachable
                }
                _ => ProxyFailure::Refused,
            });
        }
        current = e.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;
    use crate::{AllowEntry, Rules};

    fn url(s: &str) -> url::Url {
        s.parse().unwrap()
    }

    fn through(proxy: &str, auth: Option<&str>) -> Outbound {
        Outbound::new(Some(proxy), auth, None).unwrap()
    }

    fn rules(entries: &[&str], outbound: Outbound) -> Rules {
        let entries: Vec<AllowEntry> = entries
            .iter()
            .map(|target| AllowEntry {
                cidr_or_host: (*target).into(),
                ports: vec![],
                organization_ids: vec![],
                note: None,
            })
            .collect();
        Rules::new(entries.into(), "org_a").through(outbound)
    }

    fn found(addresses: &[&str]) -> Option<Vec<IpAddr>> {
        Some(addresses.iter().map(|a| a.parse().unwrap()).collect())
    }

    #[test]
    fn a_proxy_address_is_a_scheme_and_a_host() {
        for good in [
            "http://proxy.corp:3128",
            "https://10.0.0.9",
            "http://[fd00::1]:8080/",
        ] {
            assert!(proxy_url(good).is_ok(), "{good}");
        }
        for bad in [
            "proxy.corp:3128",
            "socks5://proxy.corp:1080",
            "http://user:pw@proxy.corp:3128",
            "http://proxy.corp:3128/path",
            "http://169.254.169.254:80",
            "http://[fe80::1]:3128",
        ] {
            assert!(proxy_url(bad).is_err(), "{bad}");
        }
        assert!(Outbound::new(None, Some("u:p"), None).is_err());
        assert!(Outbound::new(Some("http://p"), Some("no-colon"), None).is_err());
        assert!(Outbound::new(None, None, Some(b"not a certificate")).is_err());
        let shown = format!("{:?}", through("http://p:1", Some("user:hunter2")));
        assert!(
            !shown.contains("hunter2") && !shown.contains("user"),
            "{shown}"
        );
    }

    #[test]
    fn with_a_proxy_each_destination_has_one_way() {
        let proxy = through("http://proxy.corp:3128", None);
        let none = rules(&[], proxy.clone());
        let listed = rules(&["10.0.0.0/8", "partner.example", "203.0.113.0/24"], proxy);
        let way = |r: &Rules, u: &str, f: Option<Vec<IpAddr>>| r.way(&url(u), f.as_deref());
        let public = || found(&["93.184.216.34"]);

        // Public and unknown names: the proxy.
        assert_eq!(
            way(&none, "https://api.example/v1", public()),
            Ok(Route::Proxy)
        );
        assert_eq!(way(&none, "https://api.example/v1", None), Ok(Route::Proxy));
        assert_eq!(way(&none, "https://93.184.216.34/", None), Ok(Route::Proxy));
        // Listed ones: direct, public or not.
        let inside = || found(&["10.1.2.3"]);
        assert_eq!(
            way(&listed, "http://vllm.corp:8000/", inside()),
            Ok(Route::Direct(8000))
        );
        assert_eq!(
            way(&listed, "http://10.1.2.3:8000/", None),
            Ok(Route::Direct(8000))
        );
        assert_eq!(
            way(&listed, "http://partner.example/", None),
            Ok(Route::Direct(80))
        );
        let range = found(&["203.0.113.7"]);
        assert_eq!(
            way(&listed, "https://in-range.example/", range),
            Ok(Route::Direct(443))
        );

        let refused = |r: &Rules, u: &str, f: Option<Vec<IpAddr>>| {
            assert!(matches!(way(r, u, f), Err(Refusal::Denied(_))), "{u}");
        };
        // Internal without an entry, and metadata always, even beside a public address.
        refused(&none, "https://vllm.corp/", inside());
        refused(&none, "https://10.1.2.3/", None);
        refused(
            &listed,
            "https://metadata.example/",
            found(&["169.254.169.254"]),
        );
        refused(
            &none,
            "https://both.example/",
            found(&["93.184.216.34", "10.1.2.3"]),
        );
        refused(
            &none,
            "https://both.example/",
            found(&["93.184.216.34", "169.254.169.254"]),
        );
    }

    #[test]
    fn only_https_goes_through_the_proxy() {
        let r = rules(&[], through("http://proxy.corp:3128", None));
        for (u, known) in [
            ("http://api.example/", found(&["93.184.216.34"])),
            ("http://api.example/", None),
            ("http://93.184.216.34/", None),
        ] {
            let refusal = r.way(&url(u), known.as_deref()).unwrap_err();
            assert!(
                matches!(&refusal, Refusal::Denied(why) if why.contains("https only")),
                "{refusal:?}"
            );
        }
    }

    #[test]
    fn internal_names_the_local_dns_does_not_know_are_refused() {
        let r = rules(&[], through("http://proxy.corp:3128", None));
        for name in [
            "intranet",
            "metadata.google.internal",
            "printer.local",
            "x.localhost",
            "nas.home.arpa",
            "nas.home.arpa.",
            "DB.Internal",
        ] {
            let u = url(&format!("https://{name}/"));
            assert!(matches!(r.way(&u, None), Err(Refusal::Denied(_))), "{name}");
        }
        assert_eq!(
            r.way(&url("https://internal.example/"), None),
            Ok(Route::Proxy)
        );
    }

    #[test]
    fn without_a_proxy_everything_is_direct() {
        let r = rules(&[], Outbound::default());
        assert_eq!(
            r.way(&url("http://api.example/"), None),
            Ok(Route::Direct(80))
        );
        assert!(r.way(&url("http://10.1.2.3/"), None).is_err());
    }

    #[test]
    fn the_installation_reaches_its_own_internal_addresses_directly() {
        let proxy = through("http://proxy.corp:3128", None);
        let goes = |u: &str, f: Option<Vec<IpAddr>>| proxy.own_through_proxy(&url(u), f.as_deref());
        assert!(!goes("http://127.0.0.1:8081", None));
        assert!(!goes("https://gw.corp", found(&["10.0.0.5"])));
        assert!(!goes("https://collector.internal", None));
        assert!(goes("https://gw.example.com", found(&["93.184.216.34"])));
        assert!(goes("https://gw.example.com", None));
        assert!(!Outbound::default().own_through_proxy(&url("https://gw.example.com"), None));
    }

    /// A proxy that answers every CONNECT with `status` and returns what it was asked.
    async fn proxy(status: &'static str) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tell, asked) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if stream.read_line(&mut head).await.unwrap_or(0) == 0 {
                        break;
                    }
                }
                let _ = tell.send(head);
                let answer = format!("HTTP/1.1 {status}\r\n\r\n");
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        (port, asked)
    }

    async fn failure(port: u16) -> reqwest::Error {
        let out = through(&format!("http://127.0.0.1:{port}"), Some("user:a:b"));
        let client = out.proxied().build().unwrap();
        client
            .get("https://api.example/v1")
            .send()
            .await
            .unwrap_err()
    }

    #[tokio::test]
    async fn the_proxy_gets_the_name_and_its_failures_are_told_apart() {
        let (port, mut asked) = proxy("403 Forbidden").await;
        let err = failure(port).await;
        assert_eq!(proxy_failure(&err), Some(ProxyFailure::Refused), "{err:?}");
        let head = asked.recv().await.unwrap();
        assert!(
            head.starts_with("CONNECT api.example:443 HTTP/1.1"),
            "{head}"
        );
        // Base64 of user:a:b.
        assert!(
            head.to_ascii_lowercase()
                .contains("proxy-authorization: basic")
        );
        assert!(head.contains("dXNlcjphOmI="), "{head}");

        let (port, _asked) = proxy("407 Proxy Authentication Required").await;
        assert_eq!(
            proxy_failure(&failure(port).await),
            Some(ProxyFailure::Refused)
        );

        // Open tunnel, closed before TLS: the destination's failure, not the proxy's.
        let (port, _asked) = proxy("200 OK").await;
        assert_eq!(proxy_failure(&failure(port).await), None);

        let free = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        assert_eq!(
            proxy_failure(&failure(port).await),
            Some(ProxyFailure::Unreachable)
        );
    }
}
