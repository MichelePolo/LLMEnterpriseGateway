//! The client address behind trusted proxies (ADR-0040, ADR-0041) and the access limits of
//! the endpoints that anyone can call: login, its callback and the first-run setup.
//!
//! The address is decided once per request by [`client_address`], a middleware, and used
//! by the limits, the audit and the sessions alike (through `RequestMeta`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::Response;
use lgw_provider_probe::egress::Net;
use tokio::time::Instant;

use crate::egress::{ClientAddressHeader, InstallationSettings};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// The client address of a request, set by [`client_address`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddr(pub IpAddr);

/// Endpoints with a limit per client address (ADR-0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Limit {
    Login,
    Callback,
    Setup,
}

impl Limit {
    fn per_minute(self) -> u32 {
        match self {
            Self::Login => 10,
            Self::Callback => 30,
            Self::Setup => 10,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Callback => "callback",
            Self::Setup => "setup",
        }
    }
}

/// Above this many buckets, the full ones are dropped before adding a new one.
const PRUNE_ABOVE: usize = 4096;

/// What the control plane keeps in memory for the access of anonymous callers.
#[derive(Default)]
pub struct Access {
    proxies: RwLock<Proxies>,
    buckets: Mutex<HashMap<(Limit, IpAddr), Bucket>>,
}

impl Access {
    /// Takes the proxy settings: at start and after every change of the installation
    /// settings.
    pub fn set_proxies(&self, settings: &InstallationSettings) {
        let proxies = Proxies {
            // Validated when saved; an entry that does not parse trusts nothing.
            nets: settings
                .trusted_proxies
                .iter()
                .filter_map(|p| Net::parse(p))
                .collect(),
            header: settings.client_address_header,
        };
        *self.proxies.write().unwrap_or_else(|e| e.into_inner()) = proxies;
    }

    /// The client address of a connection from `peer`.
    pub fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        self.proxies
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .client(peer, headers)
    }

    /// Counts one attempt of `client` on `limit`; over the limit, `429 rate_limited` with
    /// the seconds to wait. Without an address (a request that did not come through a
    /// socket, as in tests) nothing is counted.
    pub fn check(&self, limit: Limit, client: Option<IpAddr>) -> ApiResult<()> {
        let Some(ip) = client else { return Ok(()) };
        let now = Instant::now();
        let capacity = f64::from(limit.per_minute());
        let key = (limit, bucket_key(ip));
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if buckets.len() > PRUNE_ABOVE && !buckets.contains_key(&key) {
            buckets.retain(|(l, _), b| !b.full(f64::from(l.per_minute()), now));
        }
        let bucket = buckets.entry(key).or_insert(Bucket {
            tokens: capacity,
            at: now,
        });
        bucket.take(capacity, now).map_err(|wait| {
            // The log, not the audit: repeated attempts would only be noise there.
            tracing::warn!(limit = limit.name(), client = %ip, retry_after_s = wait, "access limit reached");
            ApiError::rate_limited(wait)
        })
    }
}

/// An IPv6 client owns at least a /64: counting single addresses would give it billions
/// of attempts.
fn bucket_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & (u128::MAX << 64)).into()),
    }
}

/// A token bucket: `capacity` attempts at once, refilled at `capacity` per minute.
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn refill(&mut self, capacity: f64, now: Instant) {
        let elapsed = now.duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + elapsed * capacity / 60.0).min(capacity);
        self.at = now;
    }

    /// Takes one attempt, or says how many whole seconds until the next one.
    fn take(&mut self, capacity: f64, now: Instant) -> Result<(), u64> {
        self.refill(capacity, now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            return Ok(());
        }
        let wait = (1.0 - self.tokens) * 60.0 / capacity;
        Err(wait.ceil().max(1.0) as u64)
    }

    fn full(&self, capacity: f64, now: Instant) -> bool {
        let elapsed = now.duration_since(self.at).as_secs_f64();
        self.tokens + elapsed * capacity / 60.0 >= capacity
    }
}

/// The proxy settings in effect.
#[derive(Debug, Default)]
struct Proxies {
    nets: Vec<Net>,
    header: ClientAddressHeader,
}

impl Proxies {
    fn trusted(&self, ip: IpAddr) -> bool {
        self.nets.iter().any(|n| n.contains(ip))
    }

    /// ADR-0041: only from a trusted proxy, only the chosen header, all its lines as one
    /// list, right to left skipping trusted addresses. The first address left is the
    /// client; the leftmost one if all are trusted. A missing header, or an entry that is
    /// not an IP address, leaves the address of the connection.
    fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        if !self.trusted(peer) {
            return peer;
        }
        let name = match self.header {
            ClientAddressHeader::XForwardedFor => "x-forwarded-for",
            ClientAddressHeader::Forwarded => "forwarded",
        };
        let mut entries = Vec::new();
        for value in headers.get_all(name) {
            let Ok(text) = value.to_str() else {
                tracing::warn!(header = name, proxy = %peer, "client address header is not text: using the connection address");
                return peer;
            };
            entries.extend(text.split(',').map(str::trim));
        }
        let mut client = peer;
        for entry in entries.iter().rev() {
            let ip = match self.header {
                ClientAddressHeader::XForwardedFor => address(entry),
                ClientAddressHeader::Forwarded => forwarded_for(entry),
            };
            let Some(ip) = ip.map(|i| i.to_canonical()) else {
                tracing::warn!(header = name, proxy = %peer, "client address entry is not an IP address: using the connection address");
                return peer;
            };
            if !self.trusted(ip) {
                return ip;
            }
            client = ip;
        }
        client
    }
}

/// An IP address, with or without a port (`192.0.2.1:4711`, `[2001:db8::1]:4711`).
fn address(s: &str) -> Option<IpAddr> {
    s.parse::<IpAddr>()
        .ok()
        .or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// The `for` node of one `Forwarded` element (RFC 7239): `for=192.0.2.60`,
/// `for="[2001:db8:cafe::17]:4711"`. `unknown`, obfuscated identifiers and elements
/// without `for` are not addresses.
fn forwarded_for(element: &str) -> Option<IpAddr> {
    let value = element.split(';').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        k.trim().eq_ignore_ascii_case("for").then(|| v.trim())
    })?;
    let node = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let host = match node.strip_prefix('[') {
        // IPv6 in brackets, with an optional port after the closing one.
        Some(rest) => rest.split_once(']').map(|(h, _)| h)?,
        None => node.split_once(':').map_or(node, |(h, _)| h),
    };
    host.parse().ok()
}

/// Middleware: puts the [`ClientAddr`] of the request among its extensions.
pub async fn client_address(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(ConnectInfo(peer)) = req.extensions().get::<ConnectInfo<SocketAddr>>().copied() {
        let ip = state.access.client(peer.ip(), req.headers());
        req.extensions_mut().insert(ClientAddr(ip));
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::http::HeaderValue;

    use super::*;

    fn proxies(nets: &[&str], header: ClientAddressHeader) -> Proxies {
        Proxies {
            nets: nets.iter().map(|n| Net::parse(n).unwrap()).collect(),
            header,
        }
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn the_header_counts_only_from_a_trusted_proxy() {
        let p = proxies(&["10.0.0.0/8"], ClientAddressHeader::XForwardedFor);
        let spoofed = headers(&[("x-forwarded-for", "1.2.3.4")]);
        // A client that writes the header itself is not believed.
        assert_eq!(p.client(ip("203.0.113.9"), &spoofed), ip("203.0.113.9"));
        // From the proxy, the header names the client.
        assert_eq!(p.client(ip("10.0.0.2"), &spoofed), ip("1.2.3.4"));
        // A mapped IPv6 peer is the IPv4 proxy.
        assert_eq!(p.client(ip("::ffff:10.0.0.2"), &spoofed), ip("1.2.3.4"));
        // No header: the connection.
        assert_eq!(p.client(ip("10.0.0.2"), &HeaderMap::new()), ip("10.0.0.2"));
    }

    #[test]
    fn right_to_left_skipping_trusted_proxies() {
        let p = proxies(
            &["10.0.0.0/8", "192.168.1.1"],
            ClientAddressHeader::XForwardedFor,
        );
        // The client prepended a fake address: the proxies' entries are on the right.
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 198.51.100.7, 192.168.1.1")]);
        assert_eq!(p.client(ip("10.0.0.2"), &h), ip("198.51.100.7"));
        // Several lines are one list, in order.
        let h = headers(&[
            ("x-forwarded-for", "6.6.6.6"),
            ("x-forwarded-for", "198.51.100.7, 10.1.1.1"),
        ]);
        assert_eq!(p.client(ip("10.0.0.2"), &h), ip("198.51.100.7"));
        // All trusted: the leftmost.
        let h = headers(&[("x-forwarded-for", "10.9.9.9, 10.1.1.1")]);
        assert_eq!(p.client(ip("10.0.0.2"), &h), ip("10.9.9.9"));
        // With a port, still an address.
        let h = headers(&[("x-forwarded-for", "[2001:db8::7]:4711")]);
        assert_eq!(p.client(ip("10.0.0.2"), &h), ip("2001:db8::7"));
    }

    #[test]
    fn an_entry_that_is_not_an_address_leaves_the_connection() {
        let p = proxies(&["10.0.0.0/8"], ClientAddressHeader::XForwardedFor);
        for bad in ["unknown", "not-an-ip", "1.2.3.4, ", "1.2.3.4, _hidden"] {
            let h = headers(&[("x-forwarded-for", bad)]);
            assert_eq!(p.client(ip("10.0.0.2"), &h), ip("10.0.0.2"), "{bad}");
        }
    }

    #[test]
    fn only_the_chosen_header_is_read() {
        let both = headers(&[("x-forwarded-for", "1.1.1.1"), ("forwarded", "for=2.2.2.2")]);
        let xff = proxies(&["10.0.0.0/8"], ClientAddressHeader::XForwardedFor);
        assert_eq!(xff.client(ip("10.0.0.2"), &both), ip("1.1.1.1"));
        let fwd = proxies(&["10.0.0.0/8"], ClientAddressHeader::Forwarded);
        assert_eq!(fwd.client(ip("10.0.0.2"), &both), ip("2.2.2.2"));
        // The other header alone is not a fallback.
        let only_xff = headers(&[("x-forwarded-for", "1.1.1.1")]);
        assert_eq!(fwd.client(ip("10.0.0.2"), &only_xff), ip("10.0.0.2"));
    }

    #[test]
    fn forwarded_follows_rfc_7239() {
        let p = proxies(&["10.0.0.0/8"], ClientAddressHeader::Forwarded);
        let cases = [
            ("for=192.0.2.60;proto=http;by=203.0.113.43", "192.0.2.60"),
            (r#"For="[2001:db8:cafe::17]:4711""#, "2001:db8:cafe::17"),
            ("for=192.0.2.43:8080", "192.0.2.43"),
            (
                "for=6.6.6.6, for=198.51.100.17, for=10.1.1.1",
                "198.51.100.17",
            ),
        ];
        for (value, want) in cases {
            let h = headers(&[("forwarded", value)]);
            assert_eq!(p.client(ip("10.0.0.2"), &h), ip(want), "{value}");
        }
        for bad in [
            "for=unknown",
            "for=_hidden",
            "proto=https",
            r#"for="[2001:db8::1""#,
        ] {
            let h = headers(&[("forwarded", bad)]);
            assert_eq!(p.client(ip("10.0.0.2"), &h), ip("10.0.0.2"), "{bad}");
        }
    }

    #[test]
    fn behind_caddy_the_caller_is_the_last_entry() {
        // ADR-0047: Caddy, on 127.0.0.1, appends the address that connects to it to
        // X-Forwarded-For and adds a Forwarded line with it (the Caddyfile of lgw-cli,
        // render.rs). What a client writes stays on the left.
        let caddy = ip("127.0.0.1");
        let chains = |client: &str, caller: &str, v6: bool| {
            let node = if v6 {
                format!("for=\"[{caller}]\"")
            } else {
                format!("for={caller}")
            };
            [
                headers(&[("x-forwarded-for", &format!("{client}, {caller}"))]),
                headers(&[
                    ("forwarded", &format!("for={client}")),
                    ("forwarded", &node),
                ]),
            ]
        };
        for header in [
            ClientAddressHeader::XForwardedFor,
            ClientAddressHeader::Forwarded,
        ] {
            let i = usize::from(header == ClientAddressHeader::Forwarded);
            // Only Caddy trusted: whoever connects is the client, whatever it wrote.
            let only_caddy = proxies(&["127.0.0.1/32"], header);
            let h = &chains("6.6.6.6", "198.51.100.7", false)[i];
            assert_eq!(
                only_caddy.client(caddy, h),
                ip("198.51.100.7"),
                "{header:?}"
            );
            let h = &chains("6.6.6.6", "2001:db8::7", true)[i];
            assert_eq!(only_caddy.client(caddy, h), ip("2001:db8::7"), "{header:?}");
            // A trusted proxy in front of Caddy: its entry names the client.
            let with_proxy = proxies(&["127.0.0.1/32", "10.0.0.0/8"], header);
            let h = &chains("198.51.100.9", "10.0.0.5", false)[i];
            assert_eq!(
                with_proxy.client(caddy, h),
                ip("198.51.100.9"),
                "{header:?}"
            );
        }
    }

    #[test]
    fn a_6to4_client_is_not_the_proxy_it_embeds() {
        let p = proxies(&["10.0.0.0/8"], ClientAddressHeader::XForwardedFor);
        let h = headers(&[("x-forwarded-for", "1.2.3.4")]);
        assert_eq!(p.client(ip("2002:a00:1::1"), &h), ip("2002:a00:1::1"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_limit_refills_over_the_minute() {
        let access = Access::default();
        let me = Some(ip("198.51.100.7"));
        for _ in 0..10 {
            access.check(Limit::Login, me).unwrap();
        }
        let err = access.check(Limit::Login, me).unwrap_err();
        assert_eq!(err.code, "rate_limited");
        assert_eq!(err.retry_after, Some(6));
        // Another address, another endpoint: their own buckets.
        access
            .check(Limit::Login, Some(ip("198.51.100.8")))
            .unwrap();
        access.check(Limit::Setup, me).unwrap();
        // One attempt comes back every 6 seconds.
        tokio::time::advance(Duration::from_secs(6)).await;
        access.check(Limit::Login, me).unwrap();
        assert!(access.check(Limit::Login, me).is_err());
        // The callback allows 30.
        for _ in 0..30 {
            access.check(Limit::Callback, me).unwrap();
        }
        assert!(access.check(Limit::Callback, me).is_err());
        // No address, no count.
        for _ in 0..50 {
            access.check(Limit::Login, None).unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_ipv6_client_counts_by_its_64() {
        let access = Access::default();
        for i in 0..10 {
            access
                .check(Limit::Login, Some(ip(&format!("2001:db8:1:2::{i:x}"))))
                .unwrap();
        }
        assert!(
            access
                .check(Limit::Login, Some(ip("2001:db8:1:2:ffff::1")))
                .is_err()
        );
        access
            .check(Limit::Login, Some(ip("2001:db8:1:3::1")))
            .unwrap();
    }
}
