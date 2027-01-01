//! Fakes for the tests: a host that only says which ports are taken, and an HTTP server
//! with one reply per connection, in order, that sends what it received back to the test.
//! `{port}` in a reply becomes the port of the server, for replies that point back to it.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use crate::host::Probe;
use crate::report::Failure;

/// A host where someone listens on these ports, and nothing else is asked.
pub struct Listening(pub BTreeSet<u16>);

impl Probe for Listening {
    fn platform(&self) -> (&'static str, &'static str) {
        ("linux", "x86_64")
    }
    fn docker(&self) -> Result<String, Failure> {
        unimplemented!()
    }
    fn compose(&self) -> Result<String, Failure> {
        unimplemented!()
    }
    fn docker_root(&self) -> Option<PathBuf> {
        None
    }
    fn docker_proxy(&self) -> Option<String> {
        Some(String::new())
    }
    fn listening_ports(&self) -> std::io::Result<BTreeSet<u16>> {
        Ok(self.0.clone())
    }
    fn free_bytes(&self, _: &Path) -> std::io::Result<u64> {
        unimplemented!()
    }
    fn writable(&self, _: &Path) -> bool {
        true
    }
}

pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    pub fn status(status: u16) -> Reply {
        Reply {
            status,
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn json(status: u16, body: &str) -> Reply {
        Reply::status(status)
            .header("content-type", "application/json")
            .body(body)
    }

    pub fn header(mut self, name: &str, value: &str) -> Reply {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn body(mut self, body: &str) -> Reply {
        self.body = body.to_string();
        self
    }
}

pub struct Request {
    pub request_line: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("a JSON body")
    }
}

pub fn serve(replies: Vec<Reply>) -> (u16, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                if let Some((k, v)) = line.trim_end().split_once(':') {
                    headers.push((k.trim().to_string(), v.trim().to_string()));
                }
            }
            let length = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, v)| v.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let _ = tx.send(Request {
                request_line: request_line.trim_end().to_string(),
                headers,
                body,
            });

            let fill = |s: &str| s.replace("{port}", &port.to_string());
            let body = fill(&reply.body);
            let mut head = format!(
                "HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n",
                reply.status,
                body.len()
            );
            for (k, v) in &reply.headers {
                head.push_str(&format!("{k}: {}\r\n", fill(v)));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
        }
    });
    (port, rx)
}
