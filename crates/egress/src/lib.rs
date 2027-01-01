//! Egress rules for destinations chosen by an organization admin (docs/security.md, SSRF):
//! self-hosted providers and identity providers. Public addresses need no entry; private
//! and loopback ones need an entry of the installation allowlist; cloud metadata and
//! link-local addresses are always refused.
//!
//! The control plane checks them when a provider is saved and when it runs a test; a node
//! checks them again with its own DNS when it runs a test (ADR-0035). [`Resolver`] applies
//! them at every connection (ADR-0038): it hands the HTTP client only the addresses the
//! rules allow, so the client connects where the check looked, with no second resolution
//! (DNS rebinding). A resolver never sees a host written as an IP address: [`Rules::check_url`]
//! covers that case before the request.
//!
//! Where the network is left through a proxy, [`outbound`] says who goes through it
//! (ADR-0067): callers ask [`Rules::route`] or [`resolve`] and use the client of that way.

pub mod outbound;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use outbound::{Outbound, Route};

use serde::{Deserialize, Serialize};

/// One entry of the installation allowlist.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AllowEntry {
    pub cidr_or_host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    /// Empty: every organization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Whether `s` can be the target of an entry: an IP, a CIDR or a host name.
pub fn is_valid_target(s: &str) -> bool {
    parse_cidr(s).is_some() || is_hostname(s)
}

fn is_hostname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !l.starts_with('-')
        })
}

/// `addr/len` or a single address.
fn parse_cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (addr, len) = match s.split_once('/') {
        Some((a, l)) => (a.parse::<IpAddr>().ok()?, l.parse::<u8>().ok()?),
        None => {
            let a = s.parse::<IpAddr>().ok()?;
            (a, if a.is_ipv4() { 32 } else { 128 })
        }
    };
    let max = if addr.is_ipv4() { 32 } else { 128 };
    (len <= max).then_some((addr, len))
}

/// A CIDR network, or a single address as a network of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net {
    addr: IpAddr,
    len: u8,
}

impl Net {
    /// `addr/len` or a single address; `None` for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        parse_cidr(s).map(|(addr, len)| Self { addr, len })
    }

    pub fn prefix_len(self) -> u8 {
        self.len
    }

    /// Whether `ip` is in the network, as written: an IPv4 address is never in an IPv6
    /// network, nor the other way round. Unlike the egress check, an IPv4 address hidden
    /// in an IPv6 one (6to4, NAT64) is not unwrapped: a 6to4 client is not the IPv4 host
    /// it names. Callers turn mapped addresses into IPv4 first (`to_canonical`).
    pub fn contains(self, ip: IpAddr) -> bool {
        same_prefix(ip, self.addr, self.len)
    }
}

/// The IPv4 address hidden in an IPv6 one (mapped, compatible, NAT64, 6to4), so that an
/// internal IPv4 cannot hide behind an IPv6 spelling.
fn embedded_v4(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else { return ip };
    if let Some(v4) = v6.to_ipv4_mapped() {
        return IpAddr::V4(v4);
    }
    let s = v6.segments();
    let low = |a: u16, b: u16| {
        IpAddr::V4(std::net::Ipv4Addr::from(
            (u32::from(a) << 16) | u32::from(b),
        ))
    };
    match s {
        // ::a.b.c.d (deprecated IPv4-compatible), except :: and ::1.
        [0, 0, 0, 0, 0, 0, a, b] if (a, b) != (0, 0) && (a, b) != (0, 1) => low(a, b),
        // 64:ff9b::/96 NAT64.
        [0x64, 0xff9b, 0, 0, 0, 0, a, b] => low(a, b),
        // 2002:AABB:CCDD::/48 6to4.
        [0x2002, a, b, ..] => low(a, b),
        _ => ip,
    }
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(v4) => (u128::from(u32::from(v4)), 32),
        IpAddr::V6(v6) => (u128::from(v6), 128),
    }
}

fn in_cidr(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    same_prefix(embedded_v4(ip), net, len)
}

/// `ip` and `net` share the first `len` bits, with no unwrapping of IPv4 hidden in IPv6.
fn same_prefix(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    let (a, wa) = bits(ip);
    let (n, wn) = bits(net);
    if wa != wn {
        return false;
    }
    if len == 0 {
        return true;
    }
    let shift = u32::from(wa - len);
    (a >> shift) == (n >> shift)
}

fn in_any(ip: IpAddr, ranges: &[(&str, u8)]) -> bool {
    ranges
        .iter()
        .any(|(n, l)| in_cidr(ip, n.parse().expect("valid constant"), *l))
}

/// Always refused: link-local (cloud metadata lives there) and known metadata addresses.
fn forbidden(ip: IpAddr) -> bool {
    in_any(
        ip,
        &[
            // Link-local: cloud metadata services (AWS, GCP, Azure IMDS 169.254.169.254).
            ("169.254.0.0", 16),
            ("fe80::", 10),
            // Alibaba Cloud metadata.
            ("100.100.100.200", 32),
            // AWS IMDS over IPv6.
            ("fd00:ec2::254", 128),
            // Azure WireServer (host agent, certificates).
            ("168.63.129.16", 32),
            // Local-use NAT64 (RFC 8215): the embedded IPv4 position is not fixed, so the
            // real destination cannot be checked.
            ("64:ff9b:1::", 48),
        ],
    )
}

/// Deny by default: anything that is not plain global unicast needs an allowlist entry
/// (private, loopback, CGNAT, documentation, benchmarking, multicast, reserved, Teredo...).
fn internal(ip: IpAddr) -> bool {
    in_any(
        ip,
        &[
            ("0.0.0.0", 8),
            ("10.0.0.0", 8),
            ("100.64.0.0", 10),
            ("127.0.0.0", 8),
            ("172.16.0.0", 12),
            ("192.0.0.0", 24),
            ("192.0.2.0", 24),
            ("192.88.99.0", 24),
            ("192.168.0.0", 16),
            ("198.18.0.0", 15),
            ("198.51.100.0", 24),
            ("203.0.113.0", 24),
            ("224.0.0.0", 4),
            ("240.0.0.0", 4),
            ("::", 128),
            ("::1", 128),
            ("100::", 64),
            ("2001::", 32),
            ("2001:db8::", 32),
            ("fc00::", 7),
            ("ff00::", 8),
        ],
    ) || matches!(embedded_v4(ip), IpAddr::V6(v6) if (v6.segments()[0] & 0xe000) != 0x2000)
}

/// Whether an entry for `org_id` names `host`, or the network of `ip`.
fn listed(
    allowlist: &[AllowEntry],
    org_id: &str,
    host: &str,
    port: u16,
    ip: Option<IpAddr>,
) -> bool {
    allowlist.iter().any(|e| {
        let target = match parse_cidr(&e.cidr_or_host) {
            Some((net, len)) => ip.is_some_and(|ip| in_cidr(ip, net, len)),
            None => e.cidr_or_host.eq_ignore_ascii_case(host),
        };
        target
            && (e.ports.is_empty() || e.ports.contains(&port))
            && (e.organization_ids.is_empty() || e.organization_ids.iter().any(|o| o == org_id))
    })
}

/// Decides one resolved address of `host:port` for organization `org_id`.
pub fn decide(
    allowlist: &[AllowEntry],
    org_id: &str,
    host: &str,
    port: u16,
    ip: IpAddr,
) -> Result<(), String> {
    if forbidden(ip) {
        return Err(format!("{ip} is a link-local or cloud metadata address"));
    }
    if !internal(ip) || listed(allowlist, org_id, host, port, Some(ip)) {
        Ok(())
    } else {
        Err(format!(
            "{ip} is an internal address not in the installation egress allowlist"
        ))
    }
}

/// An allowlist entry that applies to the organization of a request sent to one node
/// (ADR-0035), so without the organizations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowRule {
    pub cidr_or_host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
}

impl From<&AllowRule> for AllowEntry {
    fn from(rule: &AllowRule) -> Self {
        Self {
            cidr_or_host: rule.cidr_or_host.clone(),
            ports: rule.ports.clone(),
            organization_ids: Vec::new(),
            note: None,
        }
    }
}

/// Why a destination cannot be reached.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The URL itself is not acceptable (scheme, credentials, no host).
    Invalid(&'static str),
    /// The host name does not resolve.
    Unresolved(String),
    /// An address is not allowed by the egress rules.
    Denied(String),
}

/// A destination the rules allow, with what its HTTP client needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// The host and its checked addresses, which the client is pinned to: a second
    /// resolution could return another address (DNS rebinding).
    Direct(String, Vec<SocketAddr>),
    Proxy,
}

impl Destination {
    /// The client of this way.
    pub fn client(&self) -> reqwest::ClientBuilder {
        let outbound = Outbound::installed();
        match self {
            Self::Direct(host, addresses) => outbound.direct().resolve_to_addrs(host, addresses),
            Self::Proxy => outbound.proxied(),
        }
    }
}

/// Resolves `base_url` and checks every address.
pub async fn resolve(
    allowlist: &[AllowEntry],
    org_id: &str,
    base_url: &str,
) -> Result<Destination, Refusal> {
    let url = url::Url::parse(base_url).map_err(|_| Refusal::Invalid("not a valid URL"))?;
    let rules = Rules::new(allowlist.into(), org_id);
    let port = match rules.route(&url).await? {
        Route::Proxy => return Ok(Destination::Proxy),
        Route::Direct(port) => port,
    };
    let host = url
        .host_str()
        .ok_or(Refusal::Invalid("URL without host"))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|_| Refusal::Unresolved(format!("{host} does not resolve")))?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(Refusal::Unresolved(format!("{host} does not resolve")));
    }
    for a in &addrs {
        decide(allowlist, org_id, &host, port, a.ip()).map_err(Refusal::Denied)?;
    }
    Ok(Destination::Direct(host, addrs))
}

/// A connection refused by the egress rules. A [`Resolver`] returns it as its error, so a
/// caller finds it among the sources of the HTTP client's error with [`denied`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied(pub String);

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Denied {}

/// The [`Denied`] among `err` and its sources, if there is one.
pub fn denied<'a>(err: &'a (dyn std::error::Error + 'static)) -> Option<&'a Denied> {
    let mut current = Some(err);
    while let Some(e) = current {
        if let Some(d) = e.downcast_ref::<Denied>() {
            return Some(d);
        }
        current = e.source();
    }
    None
}

/// The egress rules for the connections of one organization: the installation allowlist
/// and the organization that owns the destination.
#[derive(Clone)]
pub struct Rules {
    allowlist: Arc<[AllowEntry]>,
    org_id: Arc<str>,
    outbound: Outbound,
    routes: Arc<Mutex<Routes>>,
}

/// The way to each scheme, host and port, with when it was chosen.
type Routes = HashMap<(String, u16), (Instant, Route)>;

/// How long the way to a name is remembered: a request must not wait for the DNS each time.
/// A direct connection checks the addresses again anyway.
const ROUTE_TTL: Duration = Duration::from_secs(60);

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules")
            .field("entries", &self.allowlist.len())
            .field("org_id", &self.org_id)
            .finish()
    }
}

impl Rules {
    pub fn new(allowlist: Arc<[AllowEntry]>, org_id: &str) -> Self {
        Self {
            allowlist,
            org_id: org_id.into(),
            outbound: Outbound::installed(),
            routes: Arc::default(),
        }
    }

    /// With another way out than the one of the process.
    #[must_use]
    pub fn through(mut self, outbound: Outbound) -> Self {
        self.outbound = outbound;
        self
    }

    pub fn outbound(&self) -> &Outbound {
        &self.outbound
    }

    /// The way to `url`: direct without a proxy, otherwise as ADR-0067 says.
    pub async fn route(&self, url: &url::Url) -> Result<Route, Refusal> {
        let port = self.check_url(url)?;
        let host = url.host_str().unwrap_or_default();
        if !self.outbound.has_proxy() || outbound::literal(url).is_some() {
            return self.way(url, None);
        }
        // The scheme decides too, and the port tells it only by habit.
        let key = (format!("{}://{host}", url.scheme()), port);
        {
            let routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((when, route)) = routes.get(&key)
                && when.elapsed() < ROUTE_TTL
            {
                return Ok(route.clone());
            }
        }
        let found = outbound::lookup(host, port).await;
        let found: Option<Vec<IpAddr>> = found.map(|a| a.iter().map(SocketAddr::ip).collect());
        let route = self.way(url, found.as_deref())?;
        let mut routes = self.routes.lock().unwrap_or_else(|e| e.into_inner());
        routes.insert(key, (Instant::now(), route.clone()));
        Ok(route)
    }

    /// [`Rules::route`] given what the local DNS answered for a name, `None` for nothing.
    fn way(&self, url: &url::Url, found: Option<&[IpAddr]>) -> Result<Route, Refusal> {
        let port = self.check_url(url)?;
        let direct = Ok(Route::Direct(port));
        if !self.outbound.has_proxy() {
            return direct;
        }
        let host = url.host_str().unwrap_or_default();
        let written = outbound::literal(url);
        let found = written.as_ref().map(std::slice::from_ref).or(found);
        let listed = |ip| listed(&self.allowlist, &self.org_id, host, port, ip);
        let known = found.unwrap_or_default();
        let any_listed = known.iter().any(|ip| !forbidden(*ip) && listed(Some(*ip)));
        // The resolver of a direct connection drops the addresses that are not allowed.
        if any_listed || (known.is_empty() && listed(None)) {
            return direct;
        }
        // The proxy chooses among the addresses of the name: one refused is enough.
        for ip in known {
            decide(&self.allowlist, &self.org_id, host, port, *ip).map_err(Refusal::Denied)?;
        }
        match outbound::proxy_refusal(url, !known.is_empty()) {
            Some(refusal) => Err(refusal),
            None => Ok(Route::Proxy),
        }
    }

    /// Checks what a resolver cannot see: the scheme and credentials of `url`, and its
    /// host when it is an IP address. Returns the port, for [`Rules::resolver`].
    pub fn check_url(&self, url: &url::Url) -> Result<u16, Refusal> {
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Refusal::Invalid("http or https URL without credentials"));
        }
        let port = url
            .port_or_known_default()
            .ok_or(Refusal::Invalid("URL without port"))?;
        let ip = match url.host() {
            Some(url::Host::Ipv4(v4)) => IpAddr::V4(v4),
            Some(url::Host::Ipv6(v6)) => IpAddr::V6(v6),
            Some(url::Host::Domain(_)) => return Ok(port),
            None => return Err(Refusal::Invalid("URL without host")),
        };
        decide(&self.allowlist, &self.org_id, &ip.to_string(), port, ip)
            .map_err(Refusal::Denied)?;
        Ok(port)
    }

    /// A DNS resolver for connections to `port` that applies these rules.
    pub fn resolver(&self, port: u16) -> Resolver {
        Resolver {
            rules: self.clone(),
            port,
        }
    }

    /// The addresses of `found` that the rules allow, or [`Denied`] when none is left.
    fn allowed(
        &self,
        host: &str,
        port: u16,
        found: Vec<SocketAddr>,
    ) -> Result<Vec<SocketAddr>, Denied> {
        let mut refused = None;
        let kept: Vec<SocketAddr> = found
            .into_iter()
            .filter(
                |a| match decide(&self.allowlist, &self.org_id, host, port, a.ip()) {
                    Ok(()) => true,
                    Err(why) => {
                        refused.get_or_insert(why);
                        false
                    }
                },
            )
            .collect();
        match refused {
            Some(why) if kept.is_empty() => Err(Denied(format!("{host}: {why}"))),
            _ => Ok(kept),
        }
    }
}

/// DNS resolver that resolves a name and keeps only the addresses the rules allow for its
/// port. The client connects to those, so a name that changes address between two lookups
/// cannot lead it elsewhere.
#[derive(Debug, Clone)]
pub struct Resolver {
    rules: Rules,
    port: u16,
}

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let rules = self.rules.clone();
        let port = self.port;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                .await?
                .collect();
            if found.is_empty() {
                return Err(std::io::Error::other(format!("{host} does not resolve")).into());
            }
            let kept = rules.allowed(&host, port, found)?;
            Ok(Box::new(kept.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn entry(target: &str, ports: &[u16], orgs: &[&str]) -> AllowEntry {
        AllowEntry {
            cidr_or_host: target.into(),
            ports: ports.to_vec(),
            organization_ids: orgs.iter().map(|o| o.to_string()).collect(),
            note: None,
        }
    }

    #[test]
    fn public_ok_internal_needs_entry_metadata_never() {
        let none: &[AllowEntry] = &[];
        assert!(decide(none, "org_a", "api.example", 443, ip("93.184.216.34")).is_ok());
        assert!(decide(none, "org_a", "localhost", 11434, ip("127.0.0.1")).is_err());
        assert!(decide(none, "org_a", "x", 80, ip("::ffff:10.1.2.3")).is_err());
        let everything = [entry("0.0.0.0/0", &[], &[]), entry("::/0", &[], &[])];
        for metadata in [
            "169.254.169.254",
            "168.63.129.16",
            "100.100.100.200",
            "fd00:ec2::254",
            "64:ff9b:1::a9fe:a9fe",
        ] {
            assert!(
                decide(&everything, "org_a", "x", 80, ip(metadata)).is_err(),
                "{metadata}"
            );
        }
        let listed = [
            entry("127.0.0.1/32", &[11434], &["org_a"]),
            entry("169.254.0.0/16", &[], &[]),
        ];
        assert!(decide(&listed, "org_a", "localhost", 11434, ip("127.0.0.1")).is_ok());
        assert!(decide(&listed, "org_a", "localhost", 8080, ip("127.0.0.1")).is_err());
        assert!(decide(&listed, "org_b", "localhost", 11434, ip("127.0.0.1")).is_err());
        // Listing metadata ranges does not open them.
        assert!(decide(&listed, "org_a", "m", 80, ip("169.254.169.254")).is_err());
        // IPv6 spellings of internal IPv4 and non-global IPv6 need an entry too.
        for hidden in [
            "64:ff9b::a01:203",
            "2002:a01:203::1",
            "::10.1.2.3",
            "2001::1",
            "fd12::1",
            "ff02::1",
        ] {
            assert!(
                decide(none, "org_a", "x", 80, ip(hidden)).is_err(),
                "{hidden}"
            );
        }
        assert!(decide(none, "org_a", "x", 80, ip("2606:4700::1111")).is_ok());
        // An allowlisted IPv4 is also reachable through its mapped form.
        assert!(decide(&listed, "org_a", "localhost", 11434, ip("::ffff:127.0.0.1")).is_ok());
    }

    #[test]
    fn entry_targets_are_ips_cidrs_or_host_names() {
        for good in [
            "10.0.0.0/8",
            "127.0.0.1",
            "fd00::/8",
            "vllm.internal",
            "localhost",
        ] {
            assert!(is_valid_target(good), "{good}");
        }
        for bad in ["", "10.0.0.0/33", "-bad.example", "a..b", "http://x"] {
            assert!(!is_valid_target(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn urls_with_credentials_or_odd_schemes_are_refused() {
        let none: &[AllowEntry] = &[];
        assert!(matches!(
            resolve(none, "org_a", "ftp://example.com").await,
            Err(Refusal::Invalid(_))
        ));
        assert!(matches!(
            resolve(none, "org_a", "http://user:pw@example.com").await,
            Err(Refusal::Invalid(_))
        ));
        assert!(matches!(
            resolve(none, "org_a", "http://127.0.0.1:11434").await,
            Err(Refusal::Denied(_))
        ));
    }

    fn rules(entries: Vec<AllowEntry>) -> Rules {
        Rules::new(entries.into(), "org_a")
    }

    fn url(s: &str) -> url::Url {
        s.parse().unwrap()
    }

    #[test]
    fn a_net_holds_its_addresses_and_no_other_family() {
        let net = Net::parse("10.0.0.0/8").unwrap();
        assert_eq!(net.prefix_len(), 8);
        assert!(net.contains("10.20.30.40".parse().unwrap()));
        assert!(!net.contains("11.0.0.1".parse().unwrap()));
        assert!(!net.contains("::ffff:10.0.0.1".parse().unwrap()));
        // 6to4 of 10.0.0.1: an address anyone can use, not the host in 10.0.0.0/8.
        assert!(!net.contains("2002:a00:1::1".parse().unwrap()));
        let one = Net::parse("2001:db8::1").unwrap();
        assert_eq!(one.prefix_len(), 128);
        assert!(one.contains("2001:db8::1".parse().unwrap()));
        for bad in ["10.0.0.0/33", "example.com", "10.0.0.0/x", ""] {
            assert!(Net::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn an_ip_in_the_url_is_checked_before_the_request() {
        let none = rules(vec![]);
        assert!(matches!(
            none.check_url(&url("http://127.0.0.1:11434/v1")),
            Err(Refusal::Denied(_))
        ));
        assert!(matches!(
            none.check_url(&url("http://[::ffff:169.254.169.254]/")),
            Err(Refusal::Denied(_))
        ));
        // WHATWG parsing turns this spelling into 127.0.0.1, as the HTTP client does.
        assert!(matches!(
            none.check_url(&url("http://0x7f.1:11434/")),
            Err(Refusal::Denied(_))
        ));
        assert!(matches!(
            none.check_url(&url("http://user:pw@ollama.internal/")),
            Err(Refusal::Invalid(_))
        ));
        assert_eq!(none.check_url(&url("http://ollama.internal/v1")), Ok(80));
        assert_eq!(none.check_url(&url("https://93.184.216.34/")), Ok(443));
        let listed = rules(vec![entry("127.0.0.1/32", &[11434], &["org_a"])]);
        assert_eq!(listed.check_url(&url("http://127.0.0.1:11434/")), Ok(11434));
        assert!(listed.check_url(&url("http://127.0.0.1:8080/")).is_err());
        let other_org = Rules::new(vec![entry("127.0.0.1/32", &[], &["org_b"])].into(), "org_a");
        assert!(
            other_org
                .check_url(&url("http://127.0.0.1:11434/"))
                .is_err()
        );
    }

    #[test]
    fn the_resolver_keeps_only_the_allowed_addresses() {
        let listed = rules(vec![entry("10.0.0.0/8", &[], &[])]);
        let found = vec![
            SocketAddr::new(ip("10.1.2.3"), 80),
            SocketAddr::new(ip("169.254.169.254"), 80),
            SocketAddr::new(ip("192.168.1.1"), 80),
            SocketAddr::new(ip("93.184.216.34"), 80),
        ];
        assert_eq!(
            listed.allowed("vllm.internal", 80, found).unwrap(),
            vec![
                SocketAddr::new(ip("10.1.2.3"), 80),
                SocketAddr::new(ip("93.184.216.34"), 80)
            ]
        );
        let refused = rules(vec![])
            .allowed("x.internal", 80, vec![SocketAddr::new(ip("10.1.2.3"), 80)])
            .unwrap_err();
        assert!(refused.0.starts_with("x.internal: 10.1.2.3"), "{refused}");
    }

    async fn server() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "ok" }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        port
    }

    fn client(rules: &Rules, port: u16) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .dns_resolver(Arc::new(rules.resolver(port)))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn a_client_with_the_resolver_connects_only_where_the_rules_allow() {
        let port = server().await;
        let target = format!("http://localhost:{port}/");

        let err = client(&rules(vec![]), port)
            .get(&target)
            .send()
            .await
            .unwrap_err();
        let why = denied(&err).expect("the refusal is among the error sources");
        assert!(why.0.contains("allowlist"), "{why}");

        let listed = rules(vec![entry("127.0.0.1/32", &[port], &["org_a"])]);
        let body = client(&listed, port)
            .get(&target)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "ok");

        let wrong_port = rules(vec![entry("127.0.0.1/32", &[port + 1], &[])]);
        let err = client(&wrong_port, port)
            .get(&target)
            .send()
            .await
            .unwrap_err();
        assert!(denied(&err).is_some());
    }
}
