//! The relay of `lgw confine`, on the host (docs/spec/lgw.md, "La sentinella"). The
//! sentinel has no way out: it passes the connections towards the gateway and the allowed
//! destinations to this relay through a Unix socket, and the relay opens the real ones.
//! The same socket carries what the sentinel sees.
//!
//! Every connection to the socket starts with one JSON line with the token of the run:
//! `{"token", "kind": "connect", "target": "gateway"}`, `{"token", "kind": "connect",
//! "target": "allow", "name", "port"}`, then the bytes of the connection; or `{"token",
//! "kind": "events"}`, then one event per line. The relay decides what to open: the
//! sentinel names a target, never an address.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::Permissions;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::wire::printable_name;

/// The variable that brings the token of the run to the sentinel.
pub const TOKEN_ENV: &str = "LGW_SENTINEL_TOKEN";
/// The longest first line of a connection to the socket.
const MAX_LINE: usize = 4096;
/// At most this many names and blocked entries are kept: the report shows fewer.
const MAX_KEPT: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        }
    }
}

/// A destination of `--allow`: the name and port the application uses, and where the
/// relay connects on the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    pub name: String,
    pub port: u16,
    pub host: String,
    pub host_port: u16,
}

/// What the relay may open.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The gateway as the host reaches it.
    pub gateway: (String, u16),
    /// `--gateway-unavailable`: the connections to the gateway are closed.
    pub unavailable: bool,
    pub allowed: Vec<Allowed>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    pub attempts: u64,
    pub sni: Option<String>,
}

/// What the proof saw so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    /// The sentinel is listening.
    pub ready: bool,
    /// Why the sentinel could not start.
    pub failure: Option<String>,
    pub names: BTreeSet<String>,
    pub blocked: BTreeMap<(String, u16, Protocol), Blocked>,
    pub gateway_connections: u64,
    /// One counter per destination of `--allow`, in the same order.
    pub allowed_connections: Vec<u64>,
}

struct Shared {
    observed: Mutex<Observed>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Observed> {
        self.observed.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Relay {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    accept: Option<thread::JoinHandle<()>>,
}

impl Relay {
    /// Listens on `socket`, which the sentinel reaches through a bind mount. The socket
    /// is writable by everyone, because root in the sentinel has no capability to bypass
    /// permissions: the token is what keeps others out.
    pub fn start(socket: &Path, token: String, plan: Plan) -> io::Result<Relay> {
        let listener = UnixListener::bind(socket)?;
        std::fs::set_permissions(socket, Permissions::from_mode(0o666))?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared {
            observed: Mutex::new(Observed {
                allowed_connections: vec![0; plan.allowed.len()],
                ..Observed::default()
            }),
            changed: Condvar::new(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (plan, token) = (Arc::new(plan), Arc::new(token));
        let accept = thread::spawn({
            let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
            move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (shared, plan, token) =
                                (Arc::clone(&shared), Arc::clone(&plan), Arc::clone(&token));
                            thread::spawn(move || serve(stream, &token, &plan, &shared));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(20)),
                    }
                }
            }
        });
        Ok(Relay {
            shared,
            stop,
            accept: Some(accept),
        })
    }

    /// Waits until the sentinel says it is listening, or why it could not.
    pub fn wait_ready(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut observed = self.shared.lock();
        loop {
            if let Some(failure) = &observed.failure {
                return Err(failure.clone());
            }
            if observed.ready {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!(
                    "la sentinella non si è annunciata entro {} secondi",
                    timeout.as_secs()
                ));
            }
            observed = self
                .shared
                .changed
                .wait_timeout(observed, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    pub fn observed(&self) -> Observed {
        self.shared.lock().clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

/// Whether two tokens are equal, in a time that does not depend on where they differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The first line of a connection, read one byte at a time so that nothing after it is
/// consumed.
pub fn read_line(stream: &mut impl Read) -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < MAX_LINE {
        match stream.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return String::from_utf8(line).ok(),
            Ok(1) => line.push(byte[0]),
            _ => return None,
        }
    }
    None
}

fn serve(mut stream: UnixStream, token: &str, plan: &Plan, shared: &Shared) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Some(header) = read_line(&mut stream).and_then(|l| serde_json::from_str::<Value>(&l).ok())
    else {
        return;
    };
    if !same(
        header["token"].as_str().unwrap_or("").as_bytes(),
        token.as_bytes(),
    ) {
        return;
    }
    let _ = stream.set_read_timeout(None);
    match (header["kind"].as_str(), header["target"].as_str()) {
        (Some("events"), _) => {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let mut observed = shared.lock();
                event(&line, &mut observed);
                drop(observed);
                shared.changed.notify_all();
            }
        }
        (Some("connect"), Some("gateway")) => {
            shared.lock().gateway_connections += 1;
            if !plan.unavailable {
                forward(stream, &plan.gateway.0, plan.gateway.1);
            }
        }
        (Some("connect"), Some("allow")) => {
            let name = header["name"].as_str().unwrap_or("");
            let port = header["port"].as_u64().and_then(|p| u16::try_from(p).ok());
            let Some(i) = plan
                .allowed
                .iter()
                .position(|a| a.name == name && Some(a.port) == port)
            else {
                return;
            };
            if let Some(count) = shared.lock().allowed_connections.get_mut(i) {
                *count += 1;
            }
            let a = &plan.allowed[i];
            forward(stream, &a.host, a.host_port);
        }
        _ => {}
    }
}

/// One event of the sentinel.
fn event(line: &str, observed: &mut Observed) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return;
    };
    match v["type"].as_str() {
        Some("ready") => observed.ready = true,
        Some("failed") => {
            let message: String = v["message"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(500)
                .collect();
            observed.failure = Some(message);
        }
        Some("name") => {
            let name = printable_name(v["name"].as_str().unwrap_or("").as_bytes());
            if observed.names.len() < MAX_KEPT {
                observed.names.insert(name);
            }
        }
        Some("blocked") => {
            // Whatever the name, the attempt counts: a name the report cannot carry is
            // recorded in a printable form, never dropped.
            let name = Some(printable_name(v["name"].as_str().unwrap_or("").as_bytes()));
            // No socket reaches port 0.
            let port = v["port"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|p| *p != 0);
            let protocol = match v["protocol"].as_str() {
                Some("tcp") => Protocol::Tcp,
                Some("udp") => Protocol::Udp,
                _ => return,
            };
            let (Some(name), Some(port)) = (name, port) else {
                return;
            };
            let key = (name, port, protocol);
            if !observed.blocked.contains_key(&key) && observed.blocked.len() >= MAX_KEPT {
                return;
            }
            let entry = observed.blocked.entry(key).or_default();
            entry.attempts += 1;
            if entry.sni.is_none() {
                entry.sni = v["sni"].as_str().map(|s| printable_name(s.as_bytes()));
            }
        }
        _ => {}
    }
}

/// Opens the real connection and copies the bytes both ways; a destination that does not
/// answer closes the connection of the application.
fn forward(stream: UnixStream, host: &str, port: u16) {
    let Ok(addresses) = (host, port).to_socket_addrs() else {
        return;
    };
    let Some(upstream) = addresses
        .into_iter()
        .find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(10)).ok())
    else {
        return;
    };
    pipe(stream, upstream);
}

/// Copies `a` to `b` and `b` to `a` until both sides are done.
pub fn pipe<A, B>(a: A, b: B)
where
    A: Read + Write + HalfClose + TryCloneStream + Send + 'static,
    B: Read + Write + HalfClose + TryCloneStream + Send + 'static,
{
    let (Ok(mut a_reader), Ok(mut b_writer)) = (a.try_clone_stream(), b.try_clone_stream()) else {
        return;
    };
    let up = thread::spawn(move || {
        let _ = io::copy(&mut a_reader, &mut b_writer);
        b_writer.close_write();
    });
    let (mut b, mut a) = (b, a);
    let _ = io::copy(&mut b, &mut a);
    a.close_write();
    let _ = up.join();
}

/// Half of a connection can be closed: the other side reads the end.
pub trait HalfClose {
    fn close_write(&self);
}

pub trait TryCloneStream: Sized {
    fn try_clone_stream(&self) -> io::Result<Self>;
}

impl HalfClose for TcpStream {
    fn close_write(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

impl HalfClose for UnixStream {
    fn close_write(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

impl TryCloneStream for TcpStream {
    fn try_clone_stream(&self) -> io::Result<Self> {
        self.try_clone()
    }
}

impl TryCloneStream for UnixStream {
    fn try_clone_stream(&self) -> io::Result<Self> {
        self.try_clone()
    }
}

/// Writes the first line of a connection to the relay.
pub fn write_header(stream: &mut UnixStream, header: &Value) -> io::Result<()> {
    let mut line = header.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::TcpListener;

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let p = std::env::temp_dir().join(format!("lgw-relay-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Folder(p)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A TCP server that answers every connection with what it reads, upper case.
    fn shouting_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                thread::spawn(move || {
                    let mut stream = stream;
                    let mut buf = [0u8; 64];
                    if let Ok(n) = stream.read(&mut buf) {
                        let _ = stream.write_all(&buf[..n].to_ascii_uppercase());
                    }
                });
            }
        });
        port
    }

    fn plan(port: u16, unavailable: bool) -> Plan {
        Plan {
            gateway: ("127.0.0.1".into(), port),
            unavailable,
            allowed: vec![Allowed {
                name: "db".into(),
                port: 5432,
                host: "127.0.0.1".into(),
                host_port: port,
            }],
        }
    }

    fn connect(socket: &Path, header: Value) -> UnixStream {
        let mut s = UnixStream::connect(socket).unwrap();
        write_header(&mut s, &header).unwrap();
        s
    }

    fn exchange(mut s: UnixStream, text: &[u8]) -> Vec<u8> {
        s.write_all(text).unwrap();
        s.shutdown(Shutdown::Write).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        out
    }

    fn wait_for(relay: &Relay, what: impl Fn(&Observed) -> bool) -> Observed {
        for _ in 0..200 {
            let o = relay.observed();
            if what(&o) {
                return o;
            }
            thread::sleep(Duration::from_millis(10));
        }
        relay.observed()
    }

    #[test]
    fn the_relay_opens_the_gateway_and_the_allowed_destinations() {
        let folder = Folder::new("open");
        let socket = folder.0.join("relay.sock");
        let relay = Relay::start(&socket, "t0ken".into(), plan(shouting_server(), false)).unwrap();
        let gateway = connect(
            &socket,
            json!({"token": "t0ken", "kind": "connect", "target": "gateway"}),
        );
        assert_eq!(exchange(gateway, b"hello"), b"HELLO");
        let db = connect(
            &socket,
            json!({"token": "t0ken", "kind": "connect", "target": "allow", "name": "db", "port": 5432}),
        );
        assert_eq!(exchange(db, b"select"), b"SELECT");
        let o = wait_for(&relay, |o| {
            o.gateway_connections == 1 && o.allowed_connections == [1]
        });
        assert_eq!((o.gateway_connections, o.allowed_connections), (1, vec![1]));
    }

    #[test]
    fn a_wrong_token_or_an_unknown_target_opens_nothing() {
        let folder = Folder::new("refuse");
        let socket = folder.0.join("relay.sock");
        let relay = Relay::start(&socket, "t0ken".into(), plan(shouting_server(), false)).unwrap();
        let forged = connect(
            &socket,
            json!({"token": "guess", "kind": "connect", "target": "gateway"}),
        );
        assert_eq!(exchange(forged, b"hello"), b"");
        let elsewhere = connect(
            &socket,
            json!({"token": "t0ken", "kind": "connect", "target": "allow", "name": "db", "port": 22}),
        );
        assert_eq!(exchange(elsewhere, b"hello"), b"");
        let address = connect(
            &socket,
            json!({"token": "t0ken", "kind": "connect", "target": "api.openai.com:443"}),
        );
        assert_eq!(exchange(address, b"hello"), b"");
        let o = relay.observed();
        assert_eq!((o.gateway_connections, o.allowed_connections), (0, vec![0]));
        assert_eq!(
            std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o666
        );
    }

    #[test]
    fn an_unavailable_gateway_closes_the_connection_and_counts_it() {
        let folder = Folder::new("unavailable");
        let socket = folder.0.join("relay.sock");
        let relay = Relay::start(&socket, "t0ken".into(), plan(shouting_server(), true)).unwrap();
        let gateway = connect(
            &socket,
            json!({"token": "t0ken", "kind": "connect", "target": "gateway"}),
        );
        assert_eq!(exchange(gateway, b"hello"), b"");
        assert_eq!(
            wait_for(&relay, |o| o.gateway_connections == 1).gateway_connections,
            1
        );
    }

    #[test]
    fn the_events_of_the_sentinel_become_the_report() {
        let folder = Folder::new("events");
        let socket = folder.0.join("relay.sock");
        let relay = Relay::start(&socket, "t0ken".into(), plan(shouting_server(), false)).unwrap();
        let mut events = connect(&socket, json!({"token": "t0ken", "kind": "events"}));
        for e in [
            json!({"type": "name", "name": "API.openai.com"}),
            json!({"type": "blocked", "name": "api.openai.com", "port": 443, "protocol": "tcp"}),
            json!({"type": "blocked", "name": "api.openai.com", "port": 443, "protocol": "tcp", "sni": "api.openai.com"}),
            json!({"type": "blocked", "name": "statsd.local", "port": 8125, "protocol": "udp"}),
            json!({"type": "blocked", "name": "bad name", "port": 1, "protocol": "tcp"}),
            json!({"type": "blocked", "name": "zero.example", "port": 0, "protocol": "udp"}),
            json!({"type": "name", "name": "we\u{0}ird"}),
            json!({"type": "ready"}),
        ] {
            write_header(&mut events, &e).unwrap();
        }
        assert_eq!(relay.wait_ready(Duration::from_secs(5)), Ok(()));
        let o = wait_for(&relay, |o| o.blocked.len() == 3);
        assert_eq!(
            o.names.iter().collect::<Vec<_>>(),
            ["api.openai.com", "we?ird"]
        );
        assert_eq!(
            o.blocked[&("bad?name".to_string(), 1, Protocol::Tcp)].attempts,
            1,
            "an attempt counts whatever its name"
        );
        assert_eq!(
            o.blocked[&("api.openai.com".to_string(), 443, Protocol::Tcp)],
            Blocked {
                attempts: 2,
                sni: Some("api.openai.com".into())
            }
        );
        assert_eq!(
            o.blocked[&("statsd.local".to_string(), 8125, Protocol::Udp)].attempts,
            1
        );
    }

    #[test]
    fn a_sentinel_that_cannot_start_says_why() {
        let folder = Folder::new("failed");
        let socket = folder.0.join("relay.sock");
        let relay = Relay::start(&socket, "t0ken".into(), plan(1, false)).unwrap();
        let mut events = connect(&socket, json!({"token": "t0ken", "kind": "events"}));
        write_header(
            &mut events,
            &json!({"type": "failed", "message": "manca la capability NET_ADMIN"}),
        )
        .unwrap();
        assert_eq!(
            relay.wait_ready(Duration::from_secs(5)),
            Err("manca la capability NET_ADMIN".into())
        );
        let silent =
            Relay::start(&folder.0.join("silent.sock"), "x".into(), plan(1, false)).unwrap();
        assert!(silent.wait_ready(Duration::from_millis(50)).is_err());
    }
}
