//! What `lgw` asks the host: Docker, compose, listening ports, free space. Behind a trait
//! so that the checks can be tested with a host made up by the test.

use std::collections::BTreeSet;
use std::io;
use std::ops::RangeInclusive;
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
    /// The proxy the Docker daemon downloads images through: empty without one, `None`
    /// when the daemon does not say.
    fn docker_proxy(&self) -> Option<String>;
    /// TCP ports someone listens on, on any address.
    fn listening_ports(&self) -> io::Result<BTreeSet<u16>>;
    /// Bytes free for an unprivileged user on the filesystem of `path`.
    fn free_bytes(&self, path: &Path) -> io::Result<u64>;
    /// Whether this user can create files in the directory `path`.
    fn writable(&self, path: &Path) -> bool;
}

pub struct System;

/// The local ports the kernel gives to outgoing connections
/// (`net.ipv4.ip_local_port_range`, also for IPv6); the default of Linux if unreadable.
pub fn ephemeral_ports() -> RangeInclusive<u16> {
    std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|text| port_range(&text))
        .unwrap_or(32768..=60999)
}

fn port_range(text: &str) -> Option<RangeInclusive<u16>> {
    let mut numbers = text.split_whitespace().map(str::parse::<u16>);
    match (numbers.next()?, numbers.next()?) {
        (Ok(low), Ok(high)) if low <= high => Some(low..=high),
        _ => None,
    }
}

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

    fn docker_proxy(&self) -> Option<String> {
        let out = docker_command(&["info", "--format", "{{.HTTPSProxy}}"]).ok()?;
        out.status.success().then(|| first_line(&out.stdout))
    }

    fn listening_ports(&self) -> io::Result<BTreeSet<u16>> {
        Ok(listeners()?.into_iter().map(|(port, _)| port).collect())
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

/// The local port and the owner (uid) of each socket in state LISTEN (`0A`) of a
/// /proc/net/tcp table.
pub fn listeners_in(table: &str) -> Vec<(u16, u32)> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (local, state, uid) = (fields.get(1)?, fields.get(3)?, fields.get(7)?);
            if *state != "0A" {
                return None;
            }
            let port = u16::from_str_radix(local.rsplit_once(':')?.1, 16).ok()?;
            Some((port, uid.parse().ok()?))
        })
        .collect()
}

fn listeners() -> io::Result<Vec<(u16, u32)>> {
    let mut found = Vec::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match std::fs::read_to_string(table) {
            Ok(text) => found.extend(listeners_in(&text)),
            // Without IPv6 there is no tcp6.
            Err(e) if e.kind() == io::ErrorKind::NotFound && table.ends_with('6') => {}
            Err(e) => return Err(e),
        }
    }
    Ok(found)
}

/// Whether what listens on `port` is the service of the installation, before `lgw`
/// sends it a token: every listener there must belong to `uid`, the user of the
/// containers. A process of another user that took the port while the service was
/// stopped would otherwise get the token.
pub fn owned_by(port: u16, uid: u32, found: &[(u16, u32)]) -> Result<(), Failure> {
    let owners: Vec<u32> = found
        .iter()
        .filter(|(p, _)| *p == port)
        .map(|(_, u)| *u)
        .collect();
    if !owners.is_empty() && owners.iter().all(|o| *o == uid) {
        return Ok(());
    }
    Err(Failure::new(
        Code::PortInUse,
        format!(
            "Su 127.0.0.1:{port} non ascolta il piano di controllo dell'installazione: lgw non gli manda il token."
        ),
        format!(
            "Guarda chi usa la porta (ss -ltnp 'sport = :{port}'), fermalo, poi riavvia con lgw install."
        ),
    )
    .with_details(json!({ "port": port })))
}

/// [`owned_by`] on the sockets of this host.
pub fn control_plane_owned(port: u16, uid: u32) -> Result<(), Failure> {
    let found = listeners().map_err(|e| Failure::internal(format!("listening ports: {e}")))?;
    owned_by(port, uid, &found)
}

/// Whether the control plane listens on `port`: `false` when nobody does, and the error of
/// [`owned_by`] when someone else does, so that the token never goes there.
pub fn control_plane_listening(port: u16, uid: u32) -> Result<bool, Failure> {
    let found = listeners().map_err(|e| Failure::internal(format!("listening ports: {e}")))?;
    if !found.iter().any(|(p, _)| *p == port) {
        return Ok(false);
    }
    owned_by(port, uid, &found).map(|()| true)
}

/// [`control_plane_listening`] for the node of a slot, before `lgw verify` sends it a key.
pub fn node_listening(port: u16, uid: u32) -> Result<bool, Failure> {
    control_plane_listening(port, uid).map_err(|f| Failure {
        message: format!(
            "Su 127.0.0.1:{port} non ascolta il nodo dell'installazione: lgw non gli manda la chiave."
        ),
        ..f
    })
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
    fn the_ephemeral_range_comes_from_the_sysctl() {
        assert_eq!(port_range("32768\t60999\n"), Some(32768..=60999));
        assert_eq!(port_range("1024 65535"), Some(1024..=65535));
        assert_eq!(port_range("60999 32768"), None);
        assert_eq!(port_range(""), None);
        assert!(ephemeral_ports().start() <= ephemeral_ports().end());
    }

    #[test]
    fn listening_ports_come_from_the_proc_tables() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1 0000000000000000 100 0 0 10 0
   1: 00000000:01BB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2 1 0000000000000000 100 0 0 10 0
   2: 0100007F:A1B2 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 3 1 0000000000000000 20 4 30 10 -1";
        let tcp6 = "  sl  local_address                         remote_address                        st
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000     0 0 4";
        assert_eq!(
            listeners_in(tcp),
            [(8080, 1000), (443, 0)],
            "an established connection is not a listener"
        );
        assert_eq!(listeners_in(tcp6), [(80, 0)]);
    }

    #[test]
    fn a_token_goes_only_to_a_port_of_the_installation_user() {
        let found = [(47081, 65532), (47082, 1000), (47082, 65532)];
        assert!(owned_by(47081, 65532, &found).is_ok());
        let squatted = owned_by(47081, 1000, &found).unwrap_err();
        assert_eq!(squatted.code, Code::PortInUse);
        assert_eq!(squatted.details.unwrap()["port"], 47081);
        assert!(
            owned_by(47082, 65532, &found).is_err(),
            "one stranger is enough"
        );
        assert!(owned_by(47083, 65532, &found).is_err(), "nobody listens");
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
