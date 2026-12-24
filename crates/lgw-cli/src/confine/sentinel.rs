//! The sentinel of `lgw confine` (docs/spec/lgw.md, "La sentinella"): a hidden subcommand
//! that runs in its own container on the internal network of the proof. It is the DNS of
//! that network, gives every name an address of its own, receives the connections to all
//! of them, passes those towards the gateway and the allowed destinations to the relay on
//! the host, and reports every other attempt.
//!
//! It needs `NET_ADMIN` (the local route of its addresses), `NET_RAW` (to see the
//! attempts on ports it does not listen on) and `NET_BIND_SERVICE` (DNS, 80, 443). It
//! stops by itself when the relay goes away, so a killed `lgw` leaves no sentinel behind.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::dns::{self, Resolver};
use super::relay::{TOKEN_ENV, pipe, write_header};
use super::wire::{self, Net};

/// The interface index of `lo` in a new network namespace.
const LOOPBACK: u32 = 1;
/// Ports the sentinel always listens on, to read the server name of TLS and HTTP.
const ALWAYS: [u16; 2] = [80, 443];

#[derive(Debug, clap::Args)]
pub struct SentinelArgs {
    /// The Unix socket of the relay, mounted from the host.
    #[arg(long)]
    pub socket: PathBuf,
    /// The addresses the sentinel gives to names.
    #[arg(long)]
    pub names: String,
    /// The sentinel's own address, the only one where the DNS answers.
    #[arg(long)]
    pub address: Ipv4Addr,
    /// The gateway as the application sees it, name:port.
    #[arg(long)]
    pub gateway: String,
    /// An allowed destination, name:port.
    #[arg(long = "allow")]
    pub allow: Vec<String>,
}

/// A name and a port, as `--gateway` and `--allow` give them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub name: String,
    pub port: u16,
}

pub fn endpoint(text: &str) -> Option<Endpoint> {
    let (name, port) = text.rsplit_once(':')?;
    let name = wire::host_name(name.as_bytes())?;
    let port = port.parse().ok().filter(|&p| p != 0)?;
    Some(Endpoint { name, port })
}

/// Names and their addresses.
pub struct Names {
    net: Net,
    next: u64,
    by_name: HashMap<String, Ipv4Addr>,
    by_ip: HashMap<Ipv4Addr, String>,
}

impl Names {
    pub fn new(net: Net) -> Names {
        Names {
            net,
            next: 1,
            by_name: HashMap::new(),
            by_ip: HashMap::new(),
        }
    }

    /// The address of `name`, giving it the next free one; none left at the end of the
    /// network, whose last address is the broadcast.
    pub fn resolve(&mut self, name: &str) -> Option<Ipv4Addr> {
        if let Some(ip) = self.by_name.get(name) {
            return Some(*ip);
        }
        if self.next + 1 >= self.net.size() {
            return None;
        }
        let ip = self.net.nth(self.next)?;
        self.next += 1;
        self.by_name.insert(name.to_string(), ip);
        self.by_ip.insert(ip, name.to_string());
        Some(ip)
    }

    /// The name an address was given to, or the address itself.
    pub fn name_of(&self, ip: Ipv4Addr) -> String {
        self.by_ip
            .get(&ip)
            .cloned()
            .unwrap_or_else(|| ip.to_string())
    }
}

/// The events towards the relay, on one connection. Reading it tells when the relay is
/// gone: the host never writes on it.
#[derive(Clone)]
struct Events(Arc<Mutex<UnixStream>>, Arc<UnixStream>);

impl Events {
    fn connect(socket: &PathBuf, token: &str) -> std::io::Result<Events> {
        let mut stream = UnixStream::connect(socket)?;
        write_header(&mut stream, &json!({"token": token, "kind": "events"}))?;
        let reader = stream.try_clone()?;
        Ok(Events(Arc::new(Mutex::new(stream)), Arc::new(reader)))
    }

    fn send(&self, event: &Value) {
        let mut stream = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write_header(&mut stream, event);
    }

    fn wait_until_gone(&self) {
        let mut byte = [0u8; 1];
        while matches!((&*self.1).read(&mut byte), Ok(n) if n > 0) {}
    }
}

struct Sentinel {
    socket: PathBuf,
    token: String,
    /// Its own address, where the DNS answers.
    address: Ipv4Addr,
    gateway: Endpoint,
    allowed: Vec<Endpoint>,
    /// The ports with a listener; the attempts on the others come from the raw sockets.
    listening: BTreeSet<u16>,
    names: Mutex<Names>,
    events: Events,
}

pub fn run(args: &SentinelArgs) -> ExitCode {
    let token = match std::env::var(TOKEN_ENV) {
        Ok(t) if !t.is_empty() => t,
        _ => {
            eprintln!("lgw sentinel: manca {TOKEN_ENV}");
            return ExitCode::from(2);
        }
    };
    let events = match Events::connect(&args.socket, &token) {
        Ok(e) => e,
        Err(e) => {
            eprintln!(
                "lgw sentinel: il relay {} non risponde: {e}",
                args.socket.display()
            );
            return ExitCode::from(1);
        }
    };
    match start(args, token, events.clone()) {
        Ok(()) => {
            events.send(&json!({"type": "ready"}));
            events.wait_until_gone();
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("lgw sentinel: {message}");
            events.send(&json!({"type": "failed", "message": message}));
            ExitCode::from(1)
        }
    }
}

fn start(args: &SentinelArgs, token: String, events: Events) -> Result<(), String> {
    let net = Net::parse(&args.names).ok_or("--names non è una rete IPv4")?;
    if net.contains(args.address) {
        return Err("--address è nella rete dei nomi".into());
    }
    let gateway = endpoint(&args.gateway).ok_or("--gateway non è nome:porta")?;
    let allowed = args
        .allow
        .iter()
        .map(|a| endpoint(a).ok_or(format!("--allow {a} non è nome:porta")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut names = Names::new(net);
    for e in std::iter::once(&gateway).chain(&allowed) {
        names
            .resolve(&e.name)
            .ok_or("la rete dei nomi è troppo piccola")?;
    }
    let listening: BTreeSet<u16> = std::iter::once(gateway.port)
        .chain(allowed.iter().map(|a| a.port))
        .chain(ALWAYS)
        .filter(|&p| p != 53)
        .collect();

    local_route(net)?;
    // On its own address only: port 53 of a name is an attempt like any other.
    let dns_udp = UdpSocket::bind((args.address, 53)).map_err(|e| format!("DNS su UDP 53: {e}"))?;
    let dns_tcp =
        TcpListener::bind((args.address, 53)).map_err(|e| format!("DNS su TCP 53: {e}"))?;
    let listeners = listening
        .iter()
        .map(|&p| TcpListener::bind(("0.0.0.0", p)).map_err(|e| format!("porta {p}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let raw = |protocol| {
        rustix::net::socket(
            rustix::net::AddressFamily::INET,
            rustix::net::SocketType::RAW,
            Some(protocol),
        )
        .map_err(|e| format!("socket raw (manca NET_RAW?): {e}"))
    };
    let raw_tcp = raw(rustix::net::ipproto::TCP)?;
    let raw_udp = raw(rustix::net::ipproto::UDP)?;

    let s = Arc::new(Sentinel {
        socket: args.socket.clone(),
        token,
        address: args.address,
        gateway,
        allowed,
        listening,
        names: Mutex::new(names),
        events,
    });
    spawn(&s, move |s| dns_over_udp(&s, &dns_udp));
    spawn(&s, move |s| dns_over_tcp(&s, &dns_tcp));
    for listener in listeners {
        spawn(&s, move |s| accept(&s, &listener));
    }
    spawn(&s, move |s| sniff(&s, &raw_tcp, Kind::Tcp));
    spawn(&s, move |s| sniff(&s, &raw_udp, Kind::Udp));
    Ok(())
}

fn spawn(s: &Arc<Sentinel>, work: impl FnOnce(Arc<Sentinel>) + Send + 'static) {
    let s = Arc::clone(s);
    thread::spawn(move || work(s));
}

/// `ip route add local <net> dev lo`, through netlink.
fn local_route(net: Net) -> Result<(), String> {
    use rustix::net::{AddressFamily, RecvFlags, SendFlags, SocketType, netlink};
    let fd = rustix::net::socket(AddressFamily::NETLINK, SocketType::RAW, None)
        .map_err(|e| format!("netlink: {e}"))?;
    let message = wire::local_route(net, LOOPBACK, 1);
    rustix::net::sendto(
        &fd,
        &message,
        SendFlags::empty(),
        &netlink::SocketAddrNetlink::new(0, 0),
    )
    .map_err(|e| format!("netlink: {e}"))?;
    let mut reply = [0u8; 512];
    let (n, _) = rustix::net::recv(&fd, &mut reply[..], RecvFlags::empty())
        .map_err(|e| format!("netlink: {e}"))?;
    wire::ack(&reply[..n]).map_err(|errno| match errno {
        1 => "il kernel rifiuta la rotta dei nomi: manca la capability NET_ADMIN".to_string(),
        errno => format!("il kernel rifiuta la rotta dei nomi (errno {errno})"),
    })
}

/// The names of the DNS, with each name asked for reported to the relay.
struct Asked<'a> {
    names: &'a mut Names,
    events: &'a Events,
}

impl Resolver for Asked<'_> {
    fn resolve(&mut self, name: &str) -> Option<Ipv4Addr> {
        self.names.resolve(name)
    }
    fn asked(&mut self, name: &str) {
        self.events.send(&json!({"type": "name", "name": name}));
    }
}

fn answer(s: &Sentinel, query: &[u8]) -> Option<Vec<u8>> {
    let mut names = s.names.lock().unwrap_or_else(|e| e.into_inner());
    dns::answer(
        query,
        &mut Asked {
            names: &mut names,
            events: &s.events,
        },
    )
}

fn dns_over_udp(s: &Sentinel, socket: &UdpSocket) {
    let mut buf = [0u8; 1500];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            continue;
        };
        if let Some(reply) = answer(s, &buf[..n]) {
            let _ = socket.send_to(&reply, from);
        }
    }
}

fn dns_over_tcp(s: &Arc<Sentinel>, listener: &TcpListener) {
    for stream in listener.incoming().flatten() {
        let s = Arc::clone(s);
        thread::spawn(move || {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            loop {
                let mut len = [0u8; 2];
                if stream.read_exact(&mut len).is_err() {
                    return;
                }
                let mut query = vec![0u8; usize::from(u16::from_be_bytes(len))];
                if stream.read_exact(&mut query).is_err() {
                    return;
                }
                let Some(reply) = answer(&s, &query) else {
                    return;
                };
                let len = u16::try_from(reply.len()).unwrap_or(u16::MAX).to_be_bytes();
                if stream
                    .write_all(&len)
                    .and_then(|()| stream.write_all(&reply))
                    .is_err()
                {
                    return;
                }
            }
        });
    }
}

fn accept(s: &Arc<Sentinel>, listener: &TcpListener) {
    for stream in listener.incoming().flatten() {
        let s = Arc::clone(s);
        thread::spawn(move || connection(&s, stream));
    }
}

/// A connection the sentinel accepted: to the relay, or reported and closed.
fn connection(s: &Sentinel, mut stream: TcpStream) {
    let Ok(SocketAddr::V4(local)) = stream.local_addr() else {
        return;
    };
    let (ip, port) = (*local.ip(), local.port());
    let name = s
        .names
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .name_of(ip);
    let target = if name == s.gateway.name && port == s.gateway.port {
        Some(json!({"token": s.token, "kind": "connect", "target": "gateway"}))
    } else if s.allowed.iter().any(|a| a.name == name && a.port == port) {
        Some(
            json!({"token": s.token, "kind": "connect", "target": "allow", "name": name, "port": port}),
        )
    } else {
        None
    };
    if let Some(header) = target {
        let Ok(mut relay) = UnixStream::connect(&s.socket) else {
            return;
        };
        if write_header(&mut relay, &header).is_ok() {
            pipe(stream, relay);
        }
        return;
    }
    let sni = server_name(&mut stream);
    let mut event = json!({"type": "blocked", "name": name, "port": port, "protocol": "tcp"});
    if let Some(sni) = sni {
        event["sni"] = sni.into();
    }
    s.events.send(&event);
}

/// The server name of the first TLS record of a connection, if it starts with one.
fn server_name(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let need = if buf.len() < 5 {
            5
        } else {
            wire::record_len(&buf)?.min(wire::MAX_RECORD)
        };
        if buf.len() >= need {
            return wire::server_name(&buf[..need]);
        }
        match stream.read(&mut chunk) {
            Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Tcp,
    Udp,
}

/// The attempts the listeners do not see: TCP towards other ports, and UDP.
fn sniff(s: &Sentinel, socket: &rustix::fd::OwnedFd, kind: Kind) {
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, _)) = rustix::net::recv(socket, &mut buf[..], rustix::net::RecvFlags::empty())
        else {
            continue;
        };
        let packet = &buf[..n];
        let (destination, protocol) = match kind {
            Kind::Tcp => (wire::tcp_syn(packet), "tcp"),
            Kind::Udp => (wire::udp(packet), "udp"),
        };
        let Some(d) = destination else { continue };
        // DNS queries to the sentinel's own address are the network's, not attempts.
        let dns = d.port == 53 && d.ip == s.address;
        let skip = match kind {
            // The listeners report these.
            Kind::Tcp => s.listening.contains(&d.port) || dns,
            Kind::Udp => dns,
        };
        if skip {
            continue;
        }
        let name = s
            .names
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .name_of(d.ip);
        s.events
            .send(&json!({"type": "blocked", "name": name, "port": d.port, "protocol": protocol}));
    }
}

#[cfg(test)]
mod tests {
    use super::super::relay::read_line;
    use super::*;

    #[test]
    fn endpoints_are_a_host_name_and_a_port() {
        assert_eq!(
            endpoint("gateway.example.com:443"),
            Some(Endpoint {
                name: "gateway.example.com".into(),
                port: 443
            })
        );
        assert_eq!(endpoint("DB:5432").unwrap().name, "db");
        assert_eq!(endpoint("db:0"), None);
        assert_eq!(endpoint("db"), None);
        assert_eq!(endpoint("a b:80"), None);
    }

    #[test]
    fn names_get_stable_addresses_until_the_network_is_full() {
        let mut names = Names::new(Net::parse("10.213.24.0/30").unwrap());
        assert_eq!(
            names.resolve("lgw-gateway"),
            Some(Ipv4Addr::new(10, 213, 24, 1))
        );
        assert_eq!(names.resolve("db"), Some(Ipv4Addr::new(10, 213, 24, 2)));
        assert_eq!(
            names.resolve("lgw-gateway"),
            Some(Ipv4Addr::new(10, 213, 24, 1))
        );
        assert_eq!(
            names.resolve("third"),
            None,
            "the last address is the broadcast"
        );
        assert_eq!(names.name_of(Ipv4Addr::new(10, 213, 24, 2)), "db");
        assert_eq!(names.name_of(Ipv4Addr::new(10, 213, 24, 3)), "10.213.24.3");
    }

    #[test]
    fn a_line_stops_at_the_newline_and_leaves_the_rest() {
        let mut input: &[u8] = b"{\"kind\":\"events\"}\nGET / HTTP/1.1";
        assert_eq!(
            read_line(&mut input).as_deref(),
            Some("{\"kind\":\"events\"}")
        );
        assert_eq!(input, b"GET / HTTP/1.1");
        let mut endless: &[u8] = &[b'x'; 5000];
        assert_eq!(read_line(&mut endless), None);
    }
}
