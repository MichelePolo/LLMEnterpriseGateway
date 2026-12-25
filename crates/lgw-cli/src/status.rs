//! `lgw status`, `lgw logs` and `lgw uninstall`: what runs, what it says, and taking it
//! away.

use std::fs;

use serde_json::{Map, Value, json};

use crate::cli::{LogsArgs, Service, Tls, UninstallArgs};
use crate::dir::{InstallDir, LOCK, State};
use crate::docker::{Compose, Container};
use crate::render;
use crate::report::{Code, Command, Failure, Report};
use crate::wait;

/// The readiness check of a service: the path on its port.
fn readiness(service: &str) -> Option<&'static str> {
    match service {
        "control-plane" => Some("/healthz"),
        "gateway-a" | "gateway-b" => Some("/readyz"),
        _ => None,
    }
}

/// One entry of `services`, from the containers compose knows.
fn service(
    state: &State,
    name: &str,
    containers: &[Container],
    ready: &dyn Fn(u16, &str) -> bool,
) -> Value {
    let status = containers
        .iter()
        .find(|c| c.service == name)
        .map_or("missing", Container::status);
    let mut entry = Map::new();
    entry.insert("name".into(), json!(name));
    entry.insert("state".into(), json!(status));
    if let (Some(path), Some(port), "running" | "starting") =
        (readiness(name), render::port(state, name), status)
    {
        entry.insert("ready".into(), json!(ready(port, path)));
    }
    if let Some(port) = render::port(state, name) {
        entry.insert("port".into(), json!(port));
    }
    Value::Object(entry)
}

fn tls_name(tls: Tls) -> &'static str {
    match tls {
        Tls::Acme => "acme",
        Tls::Files => "files",
        Tls::Off => "off",
    }
}

pub fn status(dir: &InstallDir) -> Result<Report, Failure> {
    let (_, result, text) = snapshot(dir)?;
    Ok(Report::success(Command::Status, false, result, text))
}

/// What `status` shows: the state of the installation, the `result` of the contract and
/// the text for people. `diagnose` starts from the same.
pub fn snapshot(dir: &InstallDir) -> Result<(State, Value, String), Failure> {
    let state = dir.load_state()?;
    let containers = Compose::new(dir, &state.project).ps()?;
    let services: Vec<Value> = render::services(&state)
        .into_iter()
        .map(|name| service(&state, name, &containers, &wait::http_ok))
        .collect();
    let mut text = format!(
        "Versione {}, slot attivo {}, {}\n",
        state.version,
        state.active_slot.as_str(),
        state.options.public_url
    );
    for s in &services {
        let ready = match s["ready"].as_bool() {
            Some(true) => ", pronto",
            Some(false) => ", NON pronto",
            None => "",
        };
        let port = s["port"]
            .as_u64()
            .map(|p| format!(" (127.0.0.1:{p})"))
            .unwrap_or_default();
        text.push_str(&format!(
            "  {:<14} {}{ready}{port}\n",
            s["name"].as_str().unwrap_or_default(),
            s["state"].as_str().unwrap_or_default()
        ));
    }
    let result = json!({
        "version": state.version,
        "public_url": state.options.public_url,
        "tls": tls_name(state.options.tls),
        "active_slot": state.active_slot.as_str(),
        "setup_completed": state.setup_completed,
        "services": services,
    });
    Ok((state, result, text))
}

impl Service {
    pub fn as_str(self) -> &'static str {
        match self {
            Service::ControlPlane => "control-plane",
            Service::Gateway => "gateway",
            Service::GatewayA => "gateway-a",
            Service::GatewayB => "gateway-b",
            Service::Bifrost => "bifrost",
            Service::BifrostA => "bifrost-a",
            Service::BifrostB => "bifrost-b",
            Service::Caddy => "caddy",
            Service::Postgres => "postgres",
            Service::Valkey => "valkey",
        }
    }
}

/// `10m`, `2h`, `1h30m`, `45s`: what `docker compose logs --since` reads as a duration.
fn is_duration(text: &str) -> bool {
    duration_seconds(text).is_some()
}

/// A duration with the syntax of `--since`, in seconds; `None` if it is not one.
pub fn duration_seconds(text: &str) -> Option<u64> {
    let mut total: u64 = 0;
    let mut number: Option<u64> = None;
    let mut parts = 0;
    for c in text.chars() {
        match c {
            '0'..='9' => {
                let digit = u64::from(c.to_digit(10)?);
                number = Some(number.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
            }
            'h' | 'm' | 's' => {
                let unit = match c {
                    'h' => 3600,
                    'm' => 60,
                    _ => 1,
                };
                total = total.checked_add(number.take()?.checked_mul(unit)?)?;
                parts += 1;
            }
            _ => return None,
        }
    }
    (number.is_none() && parts > 0).then_some(total)
}

pub fn logs(dir: &InstallDir, args: &LogsArgs) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let name = match args.service {
        Service::Gateway => render::gateway_service(state.active_slot),
        Service::Bifrost => render::bifrost_service(state.active_slot),
        other => other.as_str(),
    };
    if !render::services(&state).contains(&name) {
        return Err(Failure::new(
            Code::UsageInvalid,
            format!(
                "Questa installazione non ha il servizio {}.",
                args.service.as_str()
            ),
            "Guarda i servizi con lgw status.",
        ));
    }
    if let Some(since) = &args.since
        && !is_duration(since)
    {
        return Err(Failure::new(
            Code::UsageInvalid,
            format!("--since «{since}» non è una durata."),
            "Indica una durata come 10m, 2h o 1h30m.",
        ));
    }
    let lines = Compose::new(dir, &state.project).logs(name, args.lines, args.since.as_deref())?;
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    let result = json!({ "service": args.service.as_str(), "lines": lines });
    Ok(Report::success(Command::Logs, false, result, text))
}

pub fn uninstall(dir: &InstallDir, args: &UninstallArgs, confirm: bool) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let lock = dir.lock()?;
    let compose = Compose::new(dir, &state.project);
    if !args.purge_data {
        let present = !compose.ps()?.is_empty();
        if present {
            compose.down(false)?;
        }
        let text = format!(
            "{}Dati, segreti e backup restano in {}: lgw install con le stesse opzioni riporta tutto com'era.\n",
            if present {
                "Container fermati e tolti.\n"
            } else {
                "Nessun container da togliere.\n"
            },
            dir.root().display()
        );
        return Ok(Report::success(
            Command::Uninstall,
            present,
            json!({ "data_removed": false }),
            text,
        ));
    }

    let mut plan = vec![
        "ferma e toglie i container".to_string(),
        "cancella i volumi Docker dell'installazione: certificati di Caddy e dati di Valkey"
            .to_string(),
    ];
    if state.options.external_database {
        plan.push("non tocca il database esterno".into());
    } else {
        plan[1] = "cancella i volumi Docker dell'installazione: database, certificati di Caddy e dati di Valkey".into();
    }
    plan.push(format!(
        "cancella il contenuto di {}: segreti, backup e stato dei nodi",
        dir.root().display()
    ));
    if !confirm {
        return Err(Failure::new(
            Code::ConfirmationRequired,
            format!(
                "Disinstallare con --purge-data cancella per sempre i dati dell'installazione in {}, backup compresi.",
                dir.root().display()
            ),
            "Chiedi conferma alla persona; con il suo consenso ripeti il comando con --confirm.",
        )
        .with_details(json!({ "plan": plan })));
    }
    compose.down(true)?;
    let entries = fs::read_dir(dir.root())
        .map_err(|e| Failure::internal(format!("{}: {e}", dir.root().display())))?;
    for entry in entries.flatten() {
        if entry.file_name() == LOCK {
            continue;
        }
        let path = entry.path();
        let removed = if path.is_dir() && !path.is_symlink() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        removed.map_err(|e| Failure::internal(format!("{}: {e}", path.display())))?;
    }
    let _ = fs::remove_file(dir.root().join(LOCK));
    drop(lock);
    let text = format!(
        "Installazione tolta: container, volumi e contenuto di {} cancellati.\n",
        dir.root().display()
    );
    Ok(Report::success(
        Command::Uninstall,
        true,
        json!({ "data_removed": true }),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::sample_state;

    fn container(service: &str, state: &str) -> Container {
        Container {
            service: service.into(),
            state: state.into(),
            health: String::new(),
        }
    }

    #[test]
    fn a_service_shows_state_port_and_readiness_when_it_runs() {
        let state = sample_state(47081);
        let containers = [
            container("control-plane", "running"),
            container("gateway-b", "exited"),
        ];
        let ready = |port: u16, path: &str| port == 47081 && path == "/healthz";
        assert_eq!(
            service(&state, "control-plane", &containers, &ready),
            json!({"name": "control-plane", "state": "running", "ready": true, "port": 47081})
        );
        assert_eq!(
            service(&state, "gateway-b", &containers, &ready),
            json!({"name": "gateway-b", "state": "stopped", "port": 47083})
        );
        assert_eq!(
            service(&state, "caddy", &containers, &ready),
            json!({"name": "caddy", "state": "missing"})
        );
    }

    #[test]
    fn logs_of_a_service_the_installation_lacks_are_a_usage_error() {
        let root = std::env::temp_dir().join(format!("lgw-cli-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = InstallDir::new(&root);
        let mut state = sample_state(47081);
        state.options.external_database = true;
        state.ports.postgres = None;
        dir.save_state(&state).unwrap();
        for service in [Service::Valkey, Service::Postgres] {
            let args = LogsArgs {
                service,
                lines: 10,
                since: None,
            };
            assert_eq!(logs(&dir, &args).unwrap_err().code, Code::UsageInvalid);
        }
        let args = LogsArgs {
            service: Service::Caddy,
            lines: 10,
            since: Some("2d".into()),
        };
        assert_eq!(logs(&dir, &args).unwrap_err().code, Code::UsageInvalid);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_service_of_status_can_be_named_in_logs() {
        use clap::ValueEnum;
        let mut state = sample_state(47081);
        state.options.valkey = true;
        for name in render::services(&state) {
            let service = Service::from_str(name, false).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(service.as_str(), name);
        }
    }

    #[test]
    fn since_takes_durations_only() {
        for good in ["10m", "2h", "1h30m", "45s"] {
            assert!(is_duration(good), "{good}");
        }
        for bad in ["", "10", "m", "2d", "-1h", "1h 2m", "2026-12-19"] {
            assert!(!is_duration(bad), "{bad}");
        }
    }

    #[test]
    fn a_duration_counts_its_seconds() {
        assert_eq!(duration_seconds("45s"), Some(45));
        assert_eq!(duration_seconds("10m"), Some(600));
        assert_eq!(duration_seconds("1h30m"), Some(5400));
        assert_eq!(duration_seconds("2h5s"), Some(7205));
        assert_eq!(duration_seconds("99999999999999999999h"), None);
    }
}
