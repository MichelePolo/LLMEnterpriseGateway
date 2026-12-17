//! Egress rules for provider destinations (docs/security.md, SSRF). Checked when a
//! provider is saved: the host is resolved and every address must be allowed. Public
//! addresses need no entry; private and loopback ones need an entry of the installation
//! allowlist; cloud metadata and link-local addresses are always refused.

use std::net::{IpAddr, SocketAddr};

use serde::{Deserialize, Serialize};

use crate::error::{ApiError, ApiResult};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AllowEntry {
    pub cidr_or_host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct InstallationSettings {
    #[serde(default)]
    pub egress_allowlist: Vec<AllowEntry>,
    /// Seconds a node may go without contact with the control plane before it stops
    /// serving (ADR-0031); `None` means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_max_disconnected_seconds: Option<u64>,
    /// The address clients call for inference (ADR-0033). It does not reach the nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_url: Option<String>,
}

/// Shortest limit without contact: a few long polls of 30 seconds, with room for a
/// restart of the control plane.
pub const MIN_MAX_DISCONNECTED_SECONDS: u64 = 300;

impl InstallationSettings {
    /// Checks the settings, and saves `gateway_url` in its normal form.
    pub fn validate_and_normalize(&mut self) -> ApiResult<()> {
        if let Some(raw) = self.gateway_url.take() {
            self.gateway_url = Some(gateway_url(&raw)?);
        }
        if self
            .node_max_disconnected_seconds
            .is_some_and(|s| s < MIN_MAX_DISCONNECTED_SECONDS)
        {
            return Err(ApiError::validation(
                "/node_max_disconnected_seconds",
                "at least 300 seconds",
            ));
        }
        for (i, e) in self.egress_allowlist.iter().enumerate() {
            let pointer = format!("/egress_allowlist/{i}/cidr_or_host");
            if parse_cidr(&e.cidr_or_host).is_none() && !is_hostname(&e.cidr_or_host) {
                return Err(ApiError::validation(
                    &pointer,
                    "not an IP, a CIDR or a host name",
                ));
            }
            if e.ports.contains(&0) {
                return Err(ApiError::validation(
                    &format!("/egress_allowlist/{i}/ports"),
                    "ports start at 1",
                ));
            }
        }
        Ok(())
    }
}

/// `gateway_url` as saved: absolute `http` or `https` with a host, without credentials,
/// query or fragment, and without the trailing slash (paths are joined to it).
fn gateway_url(raw: &str) -> ApiResult<String> {
    let bad = |why: &str| ApiError::validation("/gateway_url", why);
    if raw.len() > 2048 {
        return Err(bad("at most 2048 characters"));
    }
    let url = url::Url::parse(raw).map_err(|_| bad("not a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(bad("an http or https URL with a host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("no user name or password in the URL"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(bad("no query or fragment"));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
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
    let (a, wa) = bits(embedded_v4(ip));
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

/// Decides one resolved address of `host:port` for organization `org_id`.
pub fn decide(
    settings: &InstallationSettings,
    org_id: &str,
    host: &str,
    port: u16,
    ip: IpAddr,
) -> Result<(), String> {
    if forbidden(ip) {
        return Err(format!("{ip} is a link-local or cloud metadata address"));
    }
    if !internal(ip) {
        return Ok(());
    }
    let allowed = settings.egress_allowlist.iter().any(|e| {
        let target = match parse_cidr(&e.cidr_or_host) {
            Some((net, len)) => in_cidr(ip, net, len),
            None => e.cidr_or_host.eq_ignore_ascii_case(host),
        };
        target
            && (e.ports.is_empty() || e.ports.contains(&port))
            && (e.organization_ids.is_empty() || e.organization_ids.iter().any(|o| o == org_id))
    });
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "{ip} is an internal address not in the installation egress allowlist"
        ))
    }
}

/// Why a destination cannot be reached.
#[derive(Debug)]
pub enum Refusal {
    /// The URL itself is not acceptable (scheme, credentials, no host).
    Invalid(ApiError),
    /// The host name does not resolve.
    Unresolved(String),
    /// An address is not allowed by the egress rules.
    Denied(String),
}

/// Resolves `base_url` and checks every address. Returns the host and the checked
/// addresses, so that a caller can pin them and connect where the check looked (a second
/// resolution could return another address: DNS rebinding).
pub async fn resolve(
    settings: &InstallationSettings,
    org_id: &str,
    base_url: &str,
) -> Result<(String, Vec<SocketAddr>), Refusal> {
    let invalid = |why: &str| Refusal::Invalid(ApiError::validation("/base_url", why));
    let url = url::Url::parse(base_url).map_err(|_| invalid("not a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid("http or https URL without credentials"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| invalid("URL without host"))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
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
        decide(settings, org_id, &host, port, a.ip()).map_err(Refusal::Denied)?;
    }
    Ok((host, addrs))
}

/// Resolves `base_url` and checks every address. Errors are `422 egress_denied` with a
/// fixed message: never the remote content.
pub async fn check(settings: &InstallationSettings, org_id: &str, base_url: &str) -> ApiResult<()> {
    match resolve(settings, org_id, base_url).await {
        Ok(_) => Ok(()),
        Err(Refusal::Invalid(e)) => Err(e),
        Err(Refusal::Unresolved(why) | Refusal::Denied(why)) => {
            Err(ApiError::unprocessable("egress_denied", why))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn the_gateway_url_is_saved_in_its_normal_form() {
        let check = |raw: &str| {
            let mut s = InstallationSettings {
                gateway_url: Some(raw.into()),
                ..Default::default()
            };
            s.validate_and_normalize().map(|()| s.gateway_url.unwrap())
        };
        assert_eq!(
            check("http://127.0.0.1:9088").unwrap(),
            "http://127.0.0.1:9088"
        );
        assert_eq!(
            check("https://LLM.example.com/").unwrap(),
            "https://llm.example.com"
        );
        assert_eq!(
            check("https://example.com/llm/gateway/").unwrap(),
            "https://example.com/llm/gateway"
        );
        for bad in [
            "",
            "llm.example.com",
            "ftp://example.com",
            "https://user:pw@example.com",
            "https://example.com/?a=1",
            "https://example.com/#top",
        ] {
            let err = check(bad).unwrap_err();
            assert!(
                format!("{err:?}").contains("/gateway_url"),
                "{bad}: {err:?}"
            );
        }
        let mut none = InstallationSettings::default();
        assert!(none.validate_and_normalize().is_ok());
        assert_eq!(none.gateway_url, None);
    }

    #[test]
    fn public_ok_internal_needs_entry_metadata_never() {
        let none = InstallationSettings::default();
        assert!(decide(&none, "org_a", "api.example", 443, ip("93.184.216.34")).is_ok());
        assert!(decide(&none, "org_a", "localhost", 11434, ip("127.0.0.1")).is_err());
        assert!(decide(&none, "org_a", "x", 80, ip("::ffff:10.1.2.3")).is_err());
        let everything = InstallationSettings {
            egress_allowlist: vec![
                AllowEntry {
                    cidr_or_host: "0.0.0.0/0".into(),
                    ports: vec![],
                    organization_ids: vec![],
                    note: None,
                },
                AllowEntry {
                    cidr_or_host: "::/0".into(),
                    ports: vec![],
                    organization_ids: vec![],
                    note: None,
                },
            ],
            ..Default::default()
        };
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
        let listed = InstallationSettings {
            egress_allowlist: vec![
                AllowEntry {
                    cidr_or_host: "127.0.0.1/32".into(),
                    ports: vec![11434],
                    organization_ids: vec!["org_a".into()],
                    note: None,
                },
                AllowEntry {
                    cidr_or_host: "169.254.0.0/16".into(),
                    ports: vec![],
                    organization_ids: vec![],
                    note: None,
                },
            ],
            ..Default::default()
        };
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
                decide(&none, "org_a", "x", 80, ip(hidden)).is_err(),
                "{hidden}"
            );
        }
        assert!(decide(&none, "org_a", "x", 80, ip("2606:4700::1111")).is_ok());
        // An allowlisted IPv4 is also reachable through its mapped form.
        assert!(decide(&listed, "org_a", "localhost", 11434, ip("::ffff:127.0.0.1")).is_ok());
    }

    #[tokio::test]
    async fn urls_with_credentials_or_odd_schemes_are_refused() {
        let s = InstallationSettings::default();
        assert!(check(&s, "org_a", "ftp://example.com").await.is_err());
        assert!(
            check(&s, "org_a", "http://user:pw@example.com")
                .await
                .is_err()
        );
        assert_eq!(
            check(&s, "org_a", "http://127.0.0.1:11434")
                .await
                .unwrap_err()
                .code,
            "egress_denied"
        );
    }
}
