//! Starting the services of an installation safely, and the switch of the node from one
//! slot to the other (ADR-0043), shared by `install`, `restore`, `upgrade` and
//! `rollback`.

use std::fs;
use std::io::ErrorKind;
use std::time::Duration;

use serde_json::json;

use crate::dir::{InstallDir, Slot, State};
use crate::docker::Compose;
use crate::host::Probe;
use crate::render;
use crate::report::{Code, Failure};
use crate::wait;

/// The files of the node's disk copy of the snapshot, in its data directory: the copy,
/// its signature, the last contact and their temporary files.
const SNAPSHOT_FILES: &[&str] = &[
    "snapshot.json",
    "snapshot.json.sig",
    "snapshot.json.contact",
    "snapshot.tmp",
    "snapshot.json.sig.tmp",
    "snapshot.json.contact.tmp",
];

/// Checks that the ports of `names`, services about to start, are free. A process that
/// took one would get the traffic, and the tokens, of the service. `command` is what to
/// run again once the port is free.
pub fn ports_free(
    state: &State,
    probe: &dyn Probe,
    names: &[&str],
    command: &str,
) -> Result<(), Failure> {
    let listening = probe
        .listening_ports()
        .map_err(|e| Failure::internal(format!("listening ports: {e}")))?;
    for name in names {
        let ports = match *name {
            "caddy" => state.ports.public.clone(),
            other => render::port(state, other).into_iter().collect(),
        };
        if let Some(port) = ports.into_iter().find(|p| listening.contains(p)) {
            return Err(Failure::new(
                Code::PortInUse,
                format!("La porta {port} di {name} è occupata da un processo che non è dell'installazione."),
                format!("Guarda chi la usa (ss -ltnp 'sport = :{port}'), fermalo, poi ripeti {command}."),
            )
            .with_details(json!({ "port": port })));
        }
    }
    Ok(())
}

/// Removes the node's disk copy of the snapshot in `slot`, keeping the events waiting to
/// be sent: the node starts with the snapshot of the control plane. A node takes only
/// snapshots newer than its own, and after a restore the control plane starts again from
/// an older version.
pub fn forget_snapshot(dir: &InstallDir, slot: Slot) -> Result<(), Failure> {
    let data = dir.node_data(slot);
    for name in SNAPSHOT_FILES {
        let path = data.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(Failure::internal(format!("{}: {e}", path.display()))),
        }
    }
    Ok(())
}

/// Moves the node to the other slot: a node started there from scratch, with the
/// snapshot of the control plane, and once it is ready the active one retired. If the new
/// node is not ready within `timeout` it is stopped, the active one stays, and the
/// failure is the one `not_ready` builds for the slot of the new node.
pub fn replace_node(
    dir: &InstallDir,
    state: &mut State,
    compose: &Compose,
    probe: &dyn Probe,
    timeout: Duration,
    command: &str,
    not_ready: impl Fn(Slot) -> Failure,
) -> Result<(), Failure> {
    let old = state.active_slot;
    let new = old.other();
    let (gateway, bifrost) = (render::gateway_service(new), render::bifrost_service(new));
    let names = [bifrost, gateway];
    // What an earlier attempt left there starts again from scratch.
    compose.stop(&names)?;
    forget_snapshot(dir, new)?;
    ports_free(state, probe, &names, command)?;
    say(&format!("avvio un nodo nuovo nello slot {}", new.as_str()));
    compose.up_fresh(&names)?;
    let port = state.ports.gateway(new);
    if !wait::until(timeout, || wait::http_ok(port, "/readyz")) {
        compose.stop(&names)?;
        return Err(not_ready(new).with_details(json!({ "slot": new.as_str() })));
    }
    state.active_slot = new;
    dir.save_state(state)?;
    say(&format!(
        "slot {} in servizio; ritiro lo slot {}",
        new.as_str(),
        old.as_str()
    ));
    // The node first: it finishes the requests in progress, which use its Bifrost.
    compose.stop(&[render::gateway_service(old)])?;
    compose.stop(&[render::bifrost_service(old)])?;
    Ok(())
}

fn say(message: &str) {
    eprintln!("· {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::sample_state;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    struct Listening(BTreeSet<u16>);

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

    #[test]
    fn a_service_starts_only_on_free_ports() {
        let state = sample_state(47081);
        let probe = Listening(BTreeSet::from([47085]));
        assert!(ports_free(&state, &probe, &["gateway-a", "bifrost-a"], "x").is_ok());
        let taken =
            ports_free(&state, &probe, &["gateway-b", "bifrost-b"], "lgw restore").unwrap_err();
        assert_eq!(taken.code, Code::PortInUse);
        assert_eq!(taken.details.unwrap()["port"], 47085);
        assert!(taken.remedy.contains("lgw restore"), "{}", taken.remedy);
        let caddy = Listening(BTreeSet::from([47080]));
        assert!(ports_free(&state, &caddy, &["caddy"], "x").is_err());
    }

    #[test]
    fn a_fresh_node_keeps_its_events_and_forgets_its_snapshot() {
        let root = std::env::temp_dir().join(format!("lgw-cli-fresh-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = InstallDir::new(&root);
        let data = dir.node_data(Slot::B);
        fs::create_dir_all(data.join("events")).unwrap();
        for name in [
            "snapshot.json",
            "snapshot.json.sig",
            "snapshot.json.contact",
        ] {
            fs::write(data.join(name), "x").unwrap();
        }
        fs::write(data.join("events/0001.seg"), "event").unwrap();
        forget_snapshot(&dir, Slot::B).unwrap();
        forget_snapshot(&dir, Slot::B).unwrap();
        let left: Vec<String> = fs::read_dir(&data)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["events"]);
        assert!(data.join("events/0001.seg").is_file());
        fs::remove_dir_all(&root).unwrap();
    }
}
