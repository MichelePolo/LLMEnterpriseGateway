//! Bytes on the wire for the proof of confinement (docs/spec/lgw.md, "La sentinella"):
//! IPv4 networks, the packets the sentinel sniffs, the server name of a TLS ClientHello,
//! and the netlink message that makes a range of addresses local to the sentinel.

use std::fmt;
use std::net::Ipv4Addr;

/// An IPv4 network, `a.b.c.d/len`, with no host bits set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Net {
    pub base: Ipv4Addr,
    pub len: u8,
}

impl Net {
    pub fn parse(text: &str) -> Option<Net> {
        let (addr, len) = text.split_once('/')?;
        let base: Ipv4Addr = addr.parse().ok()?;
        let len: u8 = len.parse().ok()?;
        if len > 32 || u32::from(base) & !mask(len) != 0 {
            return None;
        }
        Some(Net { base, len })
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & mask(self.len) == u32::from(self.base)
    }

    /// How many addresses the network has.
    pub fn size(&self) -> u64 {
        1u64 << (32 - u32::from(self.len))
    }

    /// The `n`-th address, from 0.
    pub fn nth(&self, n: u64) -> Option<Ipv4Addr> {
        let n = u32::try_from(n)
            .ok()
            .filter(|&n| u64::from(n) < self.size())?;
        Some(Ipv4Addr::from(u32::from(self.base) + n))
    }
}

impl fmt::Display for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.base, self.len)
    }
}

fn mask(len: u8) -> u32 {
    u32::MAX.checked_shl(32 - u32::from(len)).unwrap_or(0)
}

/// Where a packet was going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destination {
    pub ip: Ipv4Addr,
    pub port: u16,
}

/// A TCP segment that opens a connection (SYN without ACK), from a raw IPv4 packet.
pub fn tcp_syn(packet: &[u8]) -> Option<Destination> {
    let (ip, tcp) = ipv4(packet, 6)?;
    let flags = *tcp.get(13)?;
    if flags & 0x02 == 0 || flags & 0x10 != 0 {
        return None;
    }
    Some(Destination {
        ip,
        port: u16::from_be_bytes([*tcp.get(2)?, *tcp.get(3)?]),
    })
}

/// A UDP datagram, from a raw IPv4 packet.
pub fn udp(packet: &[u8]) -> Option<Destination> {
    let (ip, udp) = ipv4(packet, 17)?;
    if udp.len() < 8 {
        return None;
    }
    Some(Destination {
        ip,
        port: u16::from_be_bytes([udp[2], udp[3]]),
    })
}

/// The destination and the payload of an IPv4 packet of `protocol`. Only the first
/// fragment carries the ports.
fn ipv4(packet: &[u8], protocol: u8) -> Option<(Ipv4Addr, &[u8])> {
    let first = *packet.first()?;
    let header = usize::from(first & 0x0f) * 4;
    if first >> 4 != 4 || header < 20 || packet.len() < header || packet[9] != protocol {
        return None;
    }
    if u16::from_be_bytes([packet[6], packet[7]]) & 0x1fff != 0 {
        return None;
    }
    let ip = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
    Some((ip, &packet[header..]))
}

/// The longest TLS record: what the sentinel reads at most to find the server name.
pub const MAX_RECORD: usize = 5 + 16 * 1024;

/// How many bytes the first TLS record takes, if `start` begins with a handshake record;
/// `None` if the connection does not start like TLS.
pub fn record_len(start: &[u8]) -> Option<usize> {
    if start.len() < 5 || start[0] != 22 || start[1] != 3 {
        return None;
    }
    Some(5 + usize::from(u16::from_be_bytes([start[3], start[4]])))
}

/// The server name (SNI) of a ClientHello in one TLS record, lowercase, if it is a valid
/// host name.
pub fn server_name(record: &[u8]) -> Option<String> {
    let mut r = Reader(record);
    if r.u8()? != 22 {
        return None;
    }
    r.skip(2)?;
    let len = usize::from(r.u16()?);
    let mut handshake = Reader(r.take(len)?);
    if handshake.u8()? != 1 {
        return None;
    }
    let len = handshake.u24()?;
    let mut hello = Reader(handshake.take(len)?);
    hello.skip(2 + 32)?;
    let session = usize::from(hello.u8()?);
    hello.skip(session)?;
    let suites = usize::from(hello.u16()?);
    hello.skip(suites)?;
    let compression = usize::from(hello.u8()?);
    hello.skip(compression)?;
    let len = usize::from(hello.u16()?);
    let mut extensions = Reader(hello.take(len)?);
    while !extensions.0.is_empty() {
        let kind = extensions.u16()?;
        let len = usize::from(extensions.u16()?);
        let mut data = Reader(extensions.take(len)?);
        if kind != 0 {
            continue;
        }
        let len = usize::from(data.u16()?);
        let mut names = Reader(data.take(len)?);
        while !names.0.is_empty() {
            let kind = names.u8()?;
            let len = usize::from(names.u16()?);
            let name = names.take(len)?;
            if kind == 0 {
                return host_name(name);
            }
        }
        return None;
    }
    None
}

/// A host name as it goes in a report: letters, digits, dots and hyphens, at most 253.
pub fn host_name(bytes: &[u8]) -> Option<String> {
    let ok = !bytes.is_empty()
        && bytes.len() <= 253
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    ok.then(|| String::from_utf8_lossy(bytes).to_ascii_lowercase())
}

/// A name for the report even when it is not a host name: the characters `host_name`
/// refuses become `?`. The relay records every attempt, whatever its name.
pub fn printable_name(bytes: &[u8]) -> String {
    host_name(bytes).unwrap_or_else(|| {
        let text: String = bytes
            .iter()
            .take(253)
            .map(|&b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_') {
                    char::from(b.to_ascii_lowercase())
                } else {
                    '?'
                }
            })
            .collect();
        if text.is_empty() { "?".into() } else { text }
    })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn u24(&mut self) -> Option<usize> {
        self.take(3)
            .map(|b| usize::from(b[0]) << 16 | usize::from(b[1]) << 8 | usize::from(b[2]))
    }
}

const RTM_NEWROUTE: u16 = 24;
const NLMSG_ERROR: u16 = 2;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_EXCL: u16 = 0x200;
const NLM_F_CREATE: u16 = 0x400;
const AF_INET: u8 = 2;
const RT_TABLE_LOCAL: u8 = 255;
const RTPROT_BOOT: u8 = 3;
const RT_SCOPE_HOST: u8 = 254;
const RTN_LOCAL: u8 = 2;
const RTA_DST: u16 = 1;
const RTA_OIF: u16 = 4;
/// EEXIST: the route is already there.
const EEXIST: i32 = 17;

/// `ip route add local <net> dev <interface>`: the kernel takes every address of `net`
/// as its own, so the sentinel receives connections to all of them and answers ARP for
/// them on the network of the proof.
pub fn local_route(net: Net, interface: u32, seq: u32) -> Vec<u8> {
    let mut attributes = Vec::new();
    attribute(&mut attributes, RTA_DST, &net.base.octets());
    attribute(&mut attributes, RTA_OIF, &interface.to_ne_bytes());
    let len = 16 + 12 + attributes.len();
    let mut message = Vec::with_capacity(len);
    message.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_ne_bytes());
    message.extend_from_slice(&RTM_NEWROUTE.to_ne_bytes());
    message
        .extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
    message.extend_from_slice(&seq.to_ne_bytes());
    message.extend_from_slice(&0u32.to_ne_bytes());
    message.extend_from_slice(&[
        AF_INET,
        net.len,
        0,
        0,
        RT_TABLE_LOCAL,
        RTPROT_BOOT,
        RT_SCOPE_HOST,
        RTN_LOCAL,
    ]);
    message.extend_from_slice(&0u32.to_ne_bytes());
    message.extend_from_slice(&attributes);
    message
}

fn attribute(buffer: &mut Vec<u8>, kind: u16, data: &[u8]) {
    let len = 4 + data.len();
    buffer.extend_from_slice(&u16::try_from(len).unwrap_or(u16::MAX).to_ne_bytes());
    buffer.extend_from_slice(&kind.to_ne_bytes());
    buffer.extend_from_slice(data);
    buffer.resize(buffer.len().next_multiple_of(4), 0);
}

/// The kernel's answer to a request with `NLM_F_ACK`: `Err` with the errno if it refused.
/// A route already there is fine.
pub fn ack(reply: &[u8]) -> Result<(), i32> {
    if reply.len() < 20 || u16::from_ne_bytes([reply[4], reply[5]]) != NLMSG_ERROR {
        return Err(0);
    }
    match -i32::from_ne_bytes([reply[16], reply[17], reply[18], reply[19]]) {
        0 | EEXIST => Ok(()),
        errno => Err(errno),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn a_network_has_its_addresses_and_no_others() {
        let net = Net::parse("10.213.24.0/21").unwrap();
        assert_eq!(net.size(), 2048);
        assert_eq!(net.nth(1), Some(Ipv4Addr::new(10, 213, 24, 1)));
        assert_eq!(net.nth(2047), Some(Ipv4Addr::new(10, 213, 31, 255)));
        assert_eq!(net.nth(2048), None);
        assert!(net.contains(Ipv4Addr::new(10, 213, 31, 7)));
        assert!(!net.contains(Ipv4Addr::new(10, 213, 16, 2)));
        assert_eq!(net.to_string(), "10.213.24.0/21");
        assert_eq!(Net::parse("10.213.24.1/21"), None, "host bits set");
        assert_eq!(Net::parse("10.213.24.0/33"), None);
        assert_eq!(Net::parse("0.0.0.0/0").unwrap().size(), 1 << 32);
    }

    /// An IPv4 packet towards `dst` with `payload` of `protocol`.
    pub fn packet(protocol: u8, dst: [u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut p = vec![
            0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, protocol, 0, 0, 10, 213, 16, 3,
        ];
        p.extend_from_slice(&dst);
        p.extend_from_slice(payload);
        p
    }

    fn tcp(port: u16, flags: u8) -> Vec<u8> {
        let mut t = vec![0xc3, 0x50];
        t.extend_from_slice(&port.to_be_bytes());
        t.extend_from_slice(&[0; 9]);
        t.push(flags);
        t.extend_from_slice(&[0; 6]);
        t
    }

    #[test]
    fn only_an_opening_segment_is_an_attempt() {
        let syn = packet(6, [10, 213, 24, 5], &tcp(443, 0x02));
        assert_eq!(
            tcp_syn(&syn),
            Some(Destination {
                ip: Ipv4Addr::new(10, 213, 24, 5),
                port: 443
            })
        );
        assert_eq!(
            tcp_syn(&packet(6, [10, 213, 24, 5], &tcp(443, 0x12))),
            None,
            "SYN-ACK"
        );
        assert_eq!(
            tcp_syn(&packet(6, [10, 213, 24, 5], &tcp(443, 0x10))),
            None,
            "ACK"
        );
        assert_eq!(
            tcp_syn(&packet(17, [10, 213, 24, 5], &tcp(443, 0x02))),
            None,
            "UDP"
        );
        assert_eq!(tcp_syn(&syn[..30]), None, "truncated");
        let mut fragment = syn.clone();
        fragment[7] = 8;
        assert_eq!(tcp_syn(&fragment), None, "a later fragment has no ports");
    }

    #[test]
    fn a_datagram_says_where_it_goes() {
        let datagram = packet(17, [10, 213, 24, 9], &[0x9c, 0x40, 0x01, 0xbb, 0, 8, 0, 0]);
        assert_eq!(
            udp(&datagram),
            Some(Destination {
                ip: Ipv4Addr::new(10, 213, 24, 9),
                port: 443
            })
        );
        assert_eq!(udp(&datagram[..26]), None);
    }

    /// A ClientHello in one record, with `name` in the SNI extension when given.
    pub fn client_hello(name: Option<&str>) -> Vec<u8> {
        let mut extensions = Vec::new();
        // An extension before SNI, to be skipped.
        extensions.extend_from_slice(&[0x00, 0x0b, 0x00, 0x02, 0x01, 0x00]);
        if let Some(name) = name {
            let n = name.len() as u16;
            extensions.extend_from_slice(&[0x00, 0x00]);
            extensions.extend_from_slice(&(n + 5).to_be_bytes());
            extensions.extend_from_slice(&(n + 3).to_be_bytes());
            extensions.push(0);
            extensions.extend_from_slice(&n.to_be_bytes());
            extensions.extend_from_slice(name.as_bytes());
        }
        let mut hello = vec![0x03, 0x03];
        hello.extend_from_slice(&[7; 32]);
        hello.extend_from_slice(&[0x20]);
        hello.extend_from_slice(&[9; 32]);
        hello.extend_from_slice(&[0x00, 0x02, 0x13, 0x01, 0x01, 0x00]);
        hello.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
        hello.extend_from_slice(&extensions);
        let mut handshake = vec![1, 0];
        handshake.extend_from_slice(&(hello.len() as u16).to_be_bytes());
        handshake.extend_from_slice(&hello);
        let mut record = vec![22, 3, 1];
        record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
        record.extend_from_slice(&handshake);
        record
    }

    #[test]
    fn the_server_name_comes_from_the_client_hello() {
        let record = client_hello(Some("API.OpenAI.com"));
        assert_eq!(record_len(&record), Some(record.len()));
        assert_eq!(server_name(&record).as_deref(), Some("api.openai.com"));
        assert_eq!(server_name(&client_hello(None)), None);
        assert_eq!(server_name(&record[..record.len() - 3]), None, "truncated");
        assert_eq!(record_len(b"GET / HTTP/1.1\r\n"), None, "not TLS");
        assert_eq!(
            server_name(&client_hello(Some("a b"))),
            None,
            "not a host name"
        );
    }

    #[test]
    fn every_name_has_a_printable_form() {
        assert_eq!(printable_name(b"API.Example.com"), "api.example.com");
        assert_eq!(printable_name(b"bad name\x00"), "bad?name?");
        assert_eq!(printable_name(b""), "?");
        assert_eq!(printable_name(&[b'a'; 300]).len(), 253);
    }

    #[test]
    fn the_route_message_is_what_the_kernel_expects() {
        let net = Net::parse("10.213.24.0/21").unwrap();
        let m = local_route(net, 1, 7);
        assert_eq!(m.len(), 16 + 12 + 8 + 8);
        assert_eq!(
            u32::from_ne_bytes(m[0..4].try_into().unwrap()) as usize,
            m.len()
        );
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), RTM_NEWROUTE);
        assert_eq!(&m[16..24], &[2, 21, 0, 0, 255, 3, 254, 2]);
        assert_eq!(&m[28..30], &8u16.to_ne_bytes());
        assert_eq!(&m[30..32], &RTA_DST.to_ne_bytes());
        assert_eq!(&m[32..36], &[10, 213, 24, 0]);
        assert_eq!(&m[38..40], &RTA_OIF.to_ne_bytes());
        assert_eq!(&m[40..44], &1u32.to_ne_bytes());
    }

    #[test]
    fn the_kernel_answer_says_whether_the_route_is_there() {
        let reply = |errno: i32| {
            let mut r = vec![0u8; 36];
            r[4..6].copy_from_slice(&NLMSG_ERROR.to_ne_bytes());
            r[16..20].copy_from_slice(&(-errno).to_ne_bytes());
            r
        };
        assert_eq!(ack(&reply(0)), Ok(()));
        assert_eq!(ack(&reply(EEXIST)), Ok(()));
        assert_eq!(ack(&reply(1)), Err(1), "EPERM: no NET_ADMIN");
        assert_eq!(ack(&[0; 8]), Err(0));
    }
}
