//! `lgw upgrade` and `lgw rollback` (ADR-0043, docs/spec/lgw.md).
//!
//! Both bring the installation to the version recorded in the state with the same steps
//! ([`converge`]): the control plane first, then a node of that version in the other
//! slot, which takes the traffic once ready, then the old slot retired. What tells them
//! apart comes before: `upgrade` pulls the images and takes a backup, `rollback` restores
//! that backup when the new control plane migrated the database.
//!
//! The state is saved before each step that changes the installation, so that the same
//! command run again resumes where it stopped. While a rollback is in progress, the
//! previous version is the one recorded: [`converge`] forgets it at the end.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::backup::{database_down, new_backup_file};
use crate::caddy;
use crate::cli::UpgradeArgs;
use crate::database::{self, Database};
use crate::dir::{InstallDir, Previous, Secret, Slot, State, read_secret_file};
use crate::docker::Compose;
use crate::host::Probe;
use crate::install::{self, Run};
use crate::outbound::{self, Values};
use crate::plan::TraceEndpoint;
use crate::release::{self, Version};
use crate::render;
use crate::report::{Code, Command, Failure, LGW_VERSION, Report, Warning, WarningCode};
use crate::{services, wait};

/// The first version whose services read the outbound proxy (ADR-0067).
const FIRST_WITH_PROXY: &str = "0.20.0";

fn say(message: &str) {
    eprintln!("· {message}");
}

/// What a command did so far: a failure reports it too.
struct Outcome {
    changed: bool,
    warnings: Vec<Warning>,
}

impl Outcome {
    fn report(self, command: Command, result: Result<Report, Failure>) -> Report {
        let mut report = result.unwrap_or_else(|f| {
            let mut report = Report::failure(command, f);
            report.changed = self.changed;
            report
        });
        report.warnings.extend(self.warnings);
        report
    }
}

pub fn upgrade(
    dir: &InstallDir,
    args: &UpgradeArgs,
    probe: &dyn Probe,
    timeout: Duration,
) -> Report {
    let mut outcome = Outcome {
        changed: false,
        warnings: Vec::new(),
    };
    let result = upgrade_to(dir, args, probe, timeout, &mut outcome);
    outcome.report(Command::Upgrade, result)
}

pub fn rollback(dir: &InstallDir, confirm: bool, probe: &dyn Probe, timeout: Duration) -> Report {
    let mut outcome = Outcome {
        changed: false,
        warnings: Vec::new(),
    };
    let result = roll_back(dir, confirm, probe, timeout, &mut outcome);
    outcome.report(Command::Rollback, result)
}

fn upgrade_to(
    dir: &InstallDir,
    args: &UpgradeArgs,
    probe: &dyn Probe,
    timeout: Duration,
    outcome: &mut Outcome,
) -> Result<Report, Failure> {
    let target = Version::parse(&args.to).ok_or_else(|| {
        Failure::new(
            Code::UsageInvalid,
            format!("--to {} non è una versione nella forma X.Y.Z.", args.to),
            "Indica la versione di un rilascio, per esempio --to 0.3.0.",
        )
    })?;
    let endpoint = TraceEndpoint::option(args.otel_traces_endpoint.as_deref())?;
    let given_outbound = Values::given(
        args.outbound.outbound_proxy.as_deref(),
        args.outbound.outbound_proxy_auth_file.as_ref(),
        args.outbound.outbound_ca.as_ref(),
    )?;
    let removed = outbound::Removed {
        proxy: args.no_outbound_proxy,
        ca: args.no_outbound_ca,
    };
    let given_registry = args
        .registry_token_file
        .as_ref()
        .map(|file| read_secret_file(file, "--registry-token-file"))
        .transpose()?;
    let given_releases = args
        .releases_token_file
        .as_ref()
        .map(|file| read_secret_file(file, "--releases-token-file"))
        .transpose()?;
    let state = dir.load_state()?;
    let installed = Version::parse(&state.version)
        .ok_or_else(|| Failure::internal(format!("state.json has version {:?}", state.version)))?;
    if target < installed {
        return Err(Failure::new(
            Code::UpgradeOlderVersion,
            format!(
                "L'installazione è alla {}, più recente della {}.",
                state.version, args.to
            ),
            "Per tornare alla versione di prima dell'ultimo aggiornamento usa lgw rollback.",
        )
        .with_details(json!({ "installed": state.version, "requested": args.to })));
    }

    let recorded = Values::recorded(dir, &state.options.outbound)?;
    let outbound = recorded.changed(given_outbound, removed)?;
    let change_outbound = outbound != recorded;
    outbound.use_here();

    if target > installed && LGW_VERSION != args.to {
        // Only the lgw of the new version knows its images.
        if let Ok(expected) = std::env::var(release::HANDOVER) {
            return Err(Failure::internal(format!(
                "the lgw of release {expected} says it is version {LGW_VERSION}"
            )));
        }
        let lock = dir.lock()?;
        // Both kept now: the new lgw reads them from secrets/ (ADR-0046).
        keep(
            &dir.registry_token(),
            given_registry,
            "--registry-token-file",
        )?;
        let releases = keep(
            &dir.releases_token(),
            given_releases,
            "--releases-token-file",
        )?;
        say(&format!(
            "scarico lgw {} dal rilascio v{}",
            args.to, args.to
        ));
        let binary = release::fetch(dir, &args.to, releases.as_ref())?;
        drop(lock);
        say(&format!("passo il comando a {}", binary.display()));
        return Err(release::hand_over(&binary, &args.to));
    }

    let _lock = dir.lock()?;
    let mut state = dir.load_state()?;
    if Version::parse(&state.version) != Some(installed) {
        return Err(Failure::new(
            Code::UsageInvalid,
            "La versione è cambiata durante il comando.",
            "Controlla l'installazione con lgw status e ripeti upgrade con la versione voluta.",
        ));
    }
    let resuming = target == installed;
    let desired = if args.no_otel_traces {
        None
    } else {
        endpoint.or_else(|| state.options.otel_traces_endpoint.clone())
    };
    let change_traces = desired != state.options.otel_traces_endpoint;
    if change_outbound && outbound.proxy.is_some() {
        // Before anything changes: Bifrost would not start behind a proxy that refuses it.
        outbound::check()?;
    }
    if resuming
        && (change_traces || change_outbound)
        && (state.version != LGW_VERSION || !converged(&state))
    {
        return Err(Failure::new(
            Code::UsageInvalid,
            "Cambio delle tracce o del proxy alla stessa versione non disponibile.",
            "Completa il passaggio in corso e usa il binario bin/lgw della versione installata.",
        ));
    }
    let token = keep(
        &dir.registry_token(),
        given_registry,
        "--registry-token-file",
    )?;
    keep(
        &dir.releases_token(),
        given_releases,
        "--releases-token-file",
    )?;
    let mut run = Run::new(dir, probe, timeout, None, token);
    let desired_outbound = if change_outbound || change_traces {
        outbound.options(desired.as_ref())
    } else {
        state.options.outbound.clone()
    };
    // A change of the traces or of the proxy needs a fresh pair even at the same version:
    // neither the running gateway nor a bind-mounted JSON file follows a rename.
    if resuming && (change_traces || change_outbound) {
        // Stale first: a run cut off after the files still gets a new node.
        state.node_stale = true;
        dir.save_state(&state)?;
        outbound.save(dir)?;
        state.options.otel_traces_endpoint = desired.clone();
        state.options.outbound = desired_outbound.clone();
        dir.save_state(&state)?;
        outcome.changed = true;
    }
    let from = match (&state.previous, resuming && !state.node_stale) {
        (Some(previous), true) => previous.version.clone(),
        _ => state.version.clone(),
    };
    if resuming && converged(&state) {
        let result = json!({
            "from": state.version,
            "to": state.version,
            "active_slot": state.active_slot.as_str(),
        });
        let text = format!(
            "Nulla da fare: l'installazione è già alla {}.\n",
            state.version
        );
        return Ok(Report::success(Command::Upgrade, false, result, text));
    }
    if !resuming {
        let images = install::install_images()?;
        let mut next = state.clone();
        next.slots
            .set(state.active_slot.other(), images.node(LGW_VERSION));
        next.images = images.clone();
        run.pull_images(&next)?;

        let project = state.project.clone();
        let compose = Compose::new(dir, &project);
        let db = Database::new(dir, &state, &compose)?;
        if !db.ready() {
            return Err(database_down());
        }
        let backup = new_backup_file(dir);
        say(&format!("backup del database in {}", backup.display()));
        db.dump(&backup)?;
        let migrations = db.migrations()?;
        state.previous = Some(Previous {
            otel_traces_endpoint: state.options.otel_traces_endpoint.clone(),
            version: state.version.clone(),
            images: state.images.clone(),
            backup,
            migrations,
        });
        outbound.save(dir)?;
        state.options.otel_traces_endpoint = desired;
        state.options.outbound = desired_outbound;
        state.version = LGW_VERSION.to_string();
        state.images = images;
        dir.save_state(&state)?;
        outcome.changed = true;
    }

    let to = state.version.clone();
    let old_node = state.slots.get(state.active_slot).version.clone();
    let command = format!("lgw upgrade --to {to}");
    let not_ready = |slot: Slot| {
        Failure::new(
            Code::NodeNotReady,
            format!(
                "Il piano di controllo è già alla {to}, ma il nodo {to} dello slot {} non è diventato pronto in {} secondi: lo slot {} resta in servizio con il nodo {old_node}.",
                slot.as_str(),
                timeout.as_secs(),
                slot.other().as_str()
            ),
            format!(
                "Leggi il log con «lgw logs gateway-{}» e cerca il motivo nella pagina di diagnosi; poi ripeti «{command}».",
                slot.as_str()
            ),
        )
    };
    let converged = converge(
        dir, &mut state, &mut run, probe, timeout, &command, outcome, not_ready,
    );
    outcome.changed |= run.changed;
    converged?;

    if from == to {
        let text = format!(
            "Nodo e Bifrost aggiornati nello slot {}.\n",
            state.active_slot.as_str()
        );
        let result = json!({"from": from, "to": to, "active_slot": state.active_slot.as_str()});
        return Ok(Report::success(Command::Upgrade, true, result, text));
    }
    let backup = state
        .previous
        .as_ref()
        .map(|p| p.backup.display().to_string());
    let mut result = json!({
        "from": from,
        "to": to,
        "active_slot": state.active_slot.as_str(),
    });
    if let Some(backup) = &backup {
        result["backup"] = json!(backup);
    }
    let text = format!(
        "Aggiornato dalla {from} alla {to}: nodo in servizio nello slot {}.\nIl backup di prima è in {}; lgw rollback torna indietro.\n",
        state.active_slot.as_str(),
        backup.as_deref().unwrap_or("-")
    );
    Ok(Report::success(Command::Upgrade, true, result, text))
}

fn roll_back(
    dir: &InstallDir,
    confirm: bool,
    probe: &dyn Probe,
    timeout: Duration,
    outcome: &mut Outcome,
) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let Some(previous) = state.previous.clone() else {
        return Err(Failure::new(
            Code::RollbackNoPrevious,
            format!(
                "Non c'è una versione di prima a cui tornare: l'installazione è alla {} dall'installazione o dall'ultimo rollback.",
                state.version
            ),
            "Per cambiare versione usa lgw upgrade --to <versione>.",
        ));
    };
    let project = state.project.clone();
    let compose = Compose::new(dir, &project);
    let db = Database::new(dir, &state, &compose)?;
    if !db.ready() {
        return Err(database_down());
    }
    // More migrations than at the backup: the new control plane migrated, and the old
    // one would not start on that database.
    let restore = db.migrations()? > previous.migrations;
    let active = state.active_slot;
    let leaving = if state.version != previous.version {
        state.version.clone()
    } else {
        state.slots.get(active).version.clone()
    };
    let switch = restore || state.node_stale || state.slots.get(active).version != previous.version;
    let mut plan = Vec::new();
    if state.options.otel_traces_endpoint != previous.otel_traces_endpoint {
        plan.push(match &previous.otel_traces_endpoint {
            Some(url) => format!(
                "ripristina le tracce del nodo e di Bifrost verso {}",
                url.as_str()
            ),
            None => "spegne le tracce del nodo e di Bifrost".into(),
        });
    }
    if state.options.outbound.proxy.is_some()
        && Version::parse(&previous.version) < Version::parse(FIRST_WITH_PROXY)
    {
        plan.push(format!(
            "nodo e piano di controllo {} non conoscono il proxy in uscita: proveranno a uscire direttamente",
            previous.version
        ));
    }
    if restore {
        plan.push(format!("ferma il piano di controllo {}", state.version));
        plan.push(format!(
            "ripristina il database da {}",
            previous.backup.display()
        ));
    }
    plan.push(format!("avvia il piano di controllo {}", previous.version));
    if switch {
        plan.push(format!(
            "avvia il nodo {} nello slot {} e ritira lo slot {}",
            previous.version,
            active.other().as_str(),
            active.as_str()
        ));
    }
    if !confirm {
        let message = if restore {
            format!(
                "Il ritorno alla {} ripristina il database dal backup {}: le modifiche fatte dopo si perdono.",
                previous.version,
                previous.backup.display()
            )
        } else {
            format!(
                "Il ritorno alla {} riavvia piano di controllo e nodo con la versione di prima; il database resta com'è.",
                previous.version
            )
        };
        return Err(Failure::new(
            Code::ConfirmationRequired,
            message,
            "Chiedi conferma alla persona; con il suo consenso ripeti il comando con --confirm.",
        )
        .with_details(json!({ "plan": plan })));
    }

    let _lock = dir.lock()?;
    let mut state = dir.load_state()?;
    let token = keep(&dir.registry_token(), None, "--registry-token-file")?;
    let mut run = Run::new(dir, probe, timeout, None, token);
    if restore {
        if !database::is_dump(&previous.backup) {
            return Err(Failure::new(
                Code::BackupNotFound,
                format!(
                    "Il backup fatto prima dell'aggiornamento, {}, non c'è più o non è un backup di lgw.",
                    previous.backup.display()
                ),
                "Senza quel backup il ritorno indietro non è possibile: rimettilo al suo posto, oppure ripristina un altro backup della versione di prima con lgw restore.",
            )
            .with_details(json!({ "file": previous.backup.display().to_string() })));
        }
        say("fermo il piano di controllo");
        compose.stop(&["control-plane"])?;
        state.node_stale = true;
        dir.save_state(&state)?;
        outcome.changed = true;
        say(&format!(
            "ripristino il database da {}",
            previous.backup.display()
        ));
        if let Err(failure) = db.restore(&previous.backup) {
            // The control plane of before starts again, on the database of before.
            let _ = compose.up(&["control-plane"]);
            return Err(failure);
        }
    }
    state.options.otel_traces_endpoint = previous.otel_traces_endpoint.clone();
    state.version = previous.version.clone();
    state.images = previous.images.clone();
    dir.save_state(&state)?;
    outcome.changed = true;

    let to = previous.version.clone();
    let command = "lgw rollback --confirm".to_string();
    let not_ready = |slot: Slot| {
        Failure::new(
            Code::NodeNotReady,
            format!(
                "Il piano di controllo è tornato alla {to}, ma il nodo {to} dello slot {} non è diventato pronto in {} secondi: lo slot {} resta in servizio.",
                slot.as_str(),
                timeout.as_secs(),
                slot.other().as_str()
            ),
            format!(
                "Leggi il log con «lgw logs gateway-{}»; poi ripeti «lgw rollback --confirm», che non ripristina una seconda volta.",
                slot.as_str()
            ),
        )
    };
    let converged = converge(
        dir, &mut state, &mut run, probe, timeout, &command, outcome, not_ready,
    );
    outcome.changed |= run.changed;
    converged?;

    let result = json!({
        "from": leaving,
        "to": to,
        "active_slot": state.active_slot.as_str(),
        "backup": previous.backup.display().to_string(),
        "database_restored": restore,
    });
    let text = format!(
        "Tornato dalla {leaving} alla {to}: nodo in servizio nello slot {}.{}\n",
        state.active_slot.as_str(),
        if restore {
            format!(" Database ripristinato da {}.", previous.backup.display())
        } else {
            String::new()
        }
    );
    Ok(Report::success(Command::Rollback, true, result, text))
}

/// Whether the installation runs its version everywhere: nothing for `upgrade` to do.
fn converged(state: &State) -> bool {
    !state.node_stale
        && state.slots.get(state.active_slot).version == state.version
        && state
            .previous
            .as_ref()
            .is_none_or(|p| p.version != state.version)
}

/// A read token kept in `file`: the one given now with `option`, which replaces the one
/// kept, or the one kept. Each token has its own file and goes only to its own service
/// (ADR-0046).
fn keep(file: &Path, given: Option<Secret>, option: &str) -> Result<Option<Secret>, Failure> {
    match given {
        Some(token) => {
            crate::dir::write_file(file, token.expose(), 0o600)?;
            Ok(Some(token))
        }
        None if file.is_file() => Ok(Some(read_secret_file(file, option)?)),
        None => Ok(None),
    }
}

/// Brings the installation to `state.version`: files, images, PostgreSQL and Valkey if
/// their image changed, the control plane, then a node of that version in the other slot,
/// the old slot retired, Caddy last. Each step does nothing when already done.
#[allow(clippy::too_many_arguments)]
fn converge(
    dir: &InstallDir,
    state: &mut State,
    run: &mut Run,
    probe: &dyn Probe,
    timeout: Duration,
    command: &str,
    outcome: &mut Outcome,
    not_ready: impl Fn(Slot) -> Failure,
) -> Result<(), Failure> {
    let keys = run.keys(state)?;
    // The Caddyfile and the copies of the certificates Caddy has, to put back if it
    // refuses new ones.
    let served = caddy::served(dir);
    let caddy_changed = run.write_files(state, &keys)?;
    run.pull_images(state)?;
    let project = state.project.clone();
    let compose = Compose::new(dir, &project);
    let mut running = run.running(&compose)?;
    if !state.options.external_database {
        run.refresh(state, &compose, &mut running, &["postgres"])?;
        run.database(state, &compose, &mut running)?;
    }
    say(&format!("piano di controllo {}", state.version));
    run.refresh(state, &compose, &mut running, &["control-plane"])?;
    run.control_plane_ready(state, command)?;
    let admin = dir.read_admin_token()?;
    run.node_files(state, &keys, &admin)?;
    if let Some(port) = state.ports.valkey {
        run.refresh(state, &compose, &mut running, &["valkey"])?;
        if !wait::until(timeout, || wait::tcp_open("127.0.0.1", port)) {
            return Err(Failure::internal("valkey does not accept connections"));
        }
    }

    let active = state.active_slot;
    if state.node_stale || state.slots.get(active).version != state.version {
        let new = active.other();
        state.slots.set(new, state.images.node(&state.version));
        dir.save_state(state)?;
        run.write_files(state, &keys)?;
        if !state.options.valkey {
            outcome.warnings.push(Warning {
                code: WarningCode::LimitsPerNodeDuringUpgrade,
                message:
                    "Senza Valkey, mentre i due slot erano accesi i limiti hanno contato per nodo."
                        .into(),
            });
        }
        services::replace_node(dir, state, &compose, probe, timeout, command, not_ready)?;
        state.node_stale = false;
        dir.save_state(state)?;
        run.changed = true;
    } else {
        let node = [
            render::bifrost_service(active),
            render::gateway_service(active),
        ];
        run.start(state, &compose, &mut running, &node)?;
        let port = state.ports.gateway(active);
        if !wait::until(timeout, || wait::http_ok(port, "/readyz")) {
            return Err(not_ready(active).with_details(json!({ "slot": active.as_str() })));
        }
    }

    // The other slot stays stopped, its node first.
    let other = state.active_slot.other();
    let mut running = run.running(&compose)?;
    for service in [
        render::gateway_service(other),
        render::bifrost_service(other),
    ] {
        if running.remove(service) {
            compose.stop(&[service])?;
        }
    }
    // Caddy last, recreated only if its image or its volumes changed. A new Caddyfile, or
    // new copies of the certificates, it reloads without a restart (ADR-0048): if it
    // refuses them it keeps what it has, and so do the copies. One from before, with
    // `admin off`, cannot reload and starts again.
    run.refresh(state, &compose, &mut running, &["caddy"])?;
    run.caddy(state, &compose, &mut running, probe)?;
    if caddy_changed {
        if caddy::reloadable(&compose) {
            caddy::reload_or_restore(dir, &compose, &served)?;
        } else {
            say("Caddy senza socket di amministrazione: lo riavvio");
            compose.up_fresh(&["caddy"])?;
            run.caddy(state, &compose, &mut running, probe)?;
        }
    }

    if state
        .previous
        .as_ref()
        .is_some_and(|p| p.version == state.version)
    {
        // A rollback is complete: there is nothing before to go back to.
        state.previous = None;
        dir.save_state(state)?;
    }
    run.binaries(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::{sample_images, sample_state};

    #[test]
    fn converged_means_one_version_everywhere_and_no_rollback_in_progress() {
        let mut state = sample_state(47081);
        assert!(converged(&state));

        state.version = "0.2.0".into();
        assert!(!converged(&state), "the node is still at 0.1.0");
        state.slots.set(Slot::A, sample_images().node("0.2.0"));
        assert!(converged(&state));

        state.node_stale = true;
        assert!(!converged(&state), "a restore asks for a new node");
        state.node_stale = false;

        state.previous = Some(Previous {
            otel_traces_endpoint: None,
            version: "0.2.0".into(),
            images: sample_images(),
            backup: "/opt/lgw/backups/x.dump".into(),
            migrations: 13,
        });
        assert!(!converged(&state), "a rollback to 0.2.0 still to finish");
        state.previous.as_mut().unwrap().version = "0.1.0".into();
        assert!(converged(&state), "upgraded from 0.1.0");
    }
}
