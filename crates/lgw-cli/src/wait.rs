//! Waiting for a service: polls until it answers or the time is up.

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::thread::sleep;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::redirect::Policy;

const STEP: Duration = Duration::from_millis(500);

/// Calls `ready` until it says yes or `timeout` has passed; true if it said yes.
pub fn until(timeout: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if ready() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(STEP);
    }
}

/// Whether `GET http://127.0.0.1:{port}{path}` answers 200.
pub fn http_ok(port: u16, path: &str) -> bool {
    let Ok(client) = Client::builder()
        .timeout(Duration::from_secs(2))
        .redirect(Policy::none())
        .no_proxy()
        .build()
    else {
        return false;
    };
    client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .is_ok_and(|r| r.status().as_u16() == 200)
}

/// Whether something accepts TCP connections at `host:port`.
pub fn tcp_open(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    let addrs: Vec<SocketAddr> = addrs.collect();
    addrs
        .iter()
        .any(|a| TcpStream::connect_timeout(a, Duration::from_secs(3)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn until_stops_at_the_first_yes_or_at_the_deadline() {
        let mut calls = 0;
        assert!(until(Duration::from_secs(5), || {
            calls += 1;
            calls == 2
        }));
        assert_eq!(calls, 2);
        assert!(!until(Duration::ZERO, || false));
    }

    #[test]
    fn tcp_open_sees_a_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(tcp_open("127.0.0.1", port));
        drop(listener);
        // Not at once: a test spawning a process in another thread holds a copy of the
        // socket in the child until its exec, and the port still accepts until then.
        let closed = || !tcp_open("127.0.0.1", port);
        assert!(until(Duration::from_secs(5), closed));
    }
}
