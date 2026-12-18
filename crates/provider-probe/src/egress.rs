//! Egress rules for provider destinations (docs/security.md, SSRF). Public addresses need
//! no entry; private and loopback ones need an entry of the installation allowlist; cloud
//! metadata and link-local addresses are always refused. The control plane checks them
//! when a provider is saved and when it runs a test; a node checks them again with its own
//! DNS when it runs a test (ADR-0035).

use std::net::{IpAddr, SocketAddr};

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
    allowlist: &[AllowEntry],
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
    let allowed = allowlist.iter().any(|e| {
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
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The URL itself is not acceptable (scheme, credentials, no host).
    Invalid(&'static str),
    /// The host name does not resolve.
    Unresolved(String),
    /// An address is not allowed by the egress rules.
    Denied(String),
}

/// Resolves `base_url` and checks every address. Returns the host and the checked
/// addresses, so that a caller can pin them and connect where the check looked (a second
/// resolution could return another address: DNS rebinding).
pub async fn resolve(
    allowlist: &[AllowEntry],
    org_id: &str,
    base_url: &str,
) -> Result<(String, Vec<SocketAddr>), Refusal> {
    let url = url::Url::parse(base_url).map_err(|_| Refusal::Invalid("not a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Refusal::Invalid("http or https URL without credentials"));
    }
    let host = url
        .host_str()
        .ok_or(Refusal::Invalid("URL without host"))?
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
        decide(allowlist, org_id, &host, port, a.ip()).map_err(Refusal::Denied)?;
    }
    Ok((host, addrs))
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
}
