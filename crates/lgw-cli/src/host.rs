//! What `lgw` asks the host: Docker, compose, listening ports, free space. Behind a trait
//! so that the checks can be tested with a host made up by the test.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use crate::report::{Code, Failure};

/// The oldest compose `lgw` works with.
pub const MIN_COMPOSE: (u32, u32, u32) = (2, 20, 0);

pub trait Probe {
    /// `std::env::consts::OS` and `ARCH`.
    fn platform(&self) -> (&'static str, &'static str);
    /// The version of the Docker daemon.
    fn docker(&self) -> Result<String, Failure>;
    /// The version of the compose plugin, as printed by `docker compose version --short`.
    fn compose(&self) -> Result<String, Failure>;
    /// Where Docker keeps images and volumes.
    fn docker_root(&self) -> Option<PathBuf>;
    /// TCP ports someone listens on, on any address.
    fn listening_ports(&self) -> io::Result<BTreeSet<u16>>;
    /// Bytes free for an unprivileged user on the filesystem of `path`.
    fn free_bytes(&self, path: &Path) -> io::Result<u64>;
    /// Whether this user can create files in the directory `path`.
    fn writable(&self, path: &Path) -> bool;
}

pub struct System;

fn docker_command(args: &[&str]) -> io::Result<std::process::Output> {
    Command::new("docker").args(args).output()
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

impl Probe for System {
    fn platform(&self) -> (&'static str, &'static str) {
        (std::env::consts::OS, std::env::consts::ARCH)
    }

    fn docker(&self) -> Result<String, Failure> {
        match docker_command(&["version", "--format", "{{.Server.Version}}"]) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Failure::new(
                Code::DockerMissing,
                "Docker non è installato.",
                "Installa Docker Engine con il plugin compose (https://docs.docker.com/engine/install/).",
            )),
            Err(e) => Err(Failure::internal(format!("docker: {e}"))),
            Ok(out) if out.status.success() => Ok(first_line(&out.stdout)),
            Ok(out) => Err(Failure::new(
                Code::DockerUnreachable,
                "Il demone Docker non risponde, oppure questo utente non ha il permesso di usarlo.",
                "Avvia Docker (sudo systemctl start docker) e aggiungi l'utente al gruppo docker, oppure usa lgw come root.",
            )
            .with_details(json!({ "reason": first_line(&out.stderr) }))),
        }
    }

    fn compose(&self) -> Result<String, Failure> {
        match docker_command(&["compose", "version", "--short"]) {
            Ok(out) if out.status.success() => Ok(first_line(&out.stdout)),
            _ => Err(compose_missing(None)),
        }
    }

    fn docker_root(&self) -> Option<PathBuf> {
        let out = docker_command(&["info", "--format", "{{.DockerRootDir}}"]).ok()?;
        let root = first_line(&out.stdout);
        (out.status.success() && !root.is_empty()).then(|| PathBuf::from(root))
    }

    fn listening_ports(&self) -> io::Result<BTreeSet<u16>> {
        let mut ports = BTreeSet::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            match std::fs::read_to_string(table) {
                Ok(text) => ports.extend(listening_in(&text)),
                // Without IPv6 there is no tcp6.
                Err(e) if e.kind() == io::ErrorKind::NotFound && table.ends_with('6') => {}
                Err(e) => return Err(e),
            }
        }
        Ok(ports)
    }

    fn free_bytes(&self, path: &Path) -> io::Result<u64> {
        let stat = rustix::fs::statvfs(path)?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    fn writable(&self, path: &Path) -> bool {
        use rustix::fs::Access;
        rustix::fs::access(path, Access::WRITE_OK | Access::EXEC_OK).is_ok()
    }
}

/// The local ports in state LISTEN (`0A`) of a /proc/net/tcp table.
pub fn listening_in(table: &str) -> BTreeSet<u16> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (local, state) = (fields.get(1)?, fields.get(3)?);
            if *state != "0A" {
                return None;
            }
            u16::from_str_radix(local.rsplit_once(':')?.1, 16).ok()
        })
        .collect()
}

/// `2.40.3`, `v2.40.3` or `2.40.3-desktop.1` as numbers.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let text = text.trim().trim_start_matches('v');
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

pub fn compose_missing(found: Option<&str>) -> Failure {
    let (major, minor, patch) = MIN_COMPOSE;
    let message = match found {
        Some(v) => {
            format!("Il plugin compose {v} è troppo vecchio: serve almeno {major}.{minor}.{patch}.")
        }
        None => format!("Manca il plugin compose di Docker, almeno {major}.{minor}.{patch}."),
    };
    Failure::new(
        Code::ComposeMissing,
        message,
        "Installa o aggiorna il pacchetto docker-compose-plugin (https://docs.docker.com/compose/install/linux/).",
    )
}

/// The directory itself if it exists, otherwise its nearest existing ancestor: where a new
/// directory would be created.
pub fn nearest_existing(path: &Path) -> PathBuf {
    let mut p = path;
    loop {
        if p.exists() {
            return p.to_path_buf();
        }
        match p.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => p = parent,
            _ => return PathBuf::from("."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_ports_come_from_the_proc_tables() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1 0000000000000000 100 0 0 10 0
   1: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2 1 0000000000000000 100 0 0 10 0
   2: 0100007F:A1B2 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 3 1 0000000000000000 20 4 30 10 -1";
        let tcp6 = "  sl  local_address                         remote_address                        st
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000     0 0 4";
        assert_eq!(
            listening_in(tcp),
            BTreeSet::from([8080, 443]),
            "an established connection is not a listener"
        );
        assert_eq!(listening_in(tcp6), BTreeSet::from([80]));
    }

    #[test]
    fn compose_versions_parse_in_every_form() {
        assert_eq!(parse_version("2.40.3"), Some((2, 40, 3)));
        assert_eq!(parse_version("v2.24.6-desktop.1\n"), Some((2, 24, 6)));
        assert_eq!(parse_version("2.20"), Some((2, 20, 0)));
        assert_eq!(parse_version("dev"), None);
        assert!(parse_version("2.19.1").unwrap() < MIN_COMPOSE);
    }

    #[test]
    fn a_new_directory_is_created_under_its_nearest_existing_ancestor() {
        let tmp = std::env::temp_dir();
        assert_eq!(nearest_existing(&tmp.join("lgw-none/a/b")), tmp);
        assert_eq!(nearest_existing(&tmp), tmp);
        assert_eq!(
            nearest_existing(Path::new("lgw-none-relative/x")),
            PathBuf::from(".")
        );
    }
}
