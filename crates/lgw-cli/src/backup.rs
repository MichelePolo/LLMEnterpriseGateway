//! `lgw backup` and `lgw restore` (docs/spec/lgw.md).
//!
//! A restore replaces the whole database in one transaction, then moves the node to a new
//! one in the other slot: the old node holds a snapshot newer than the ones the restored
//! control plane makes, and would refuse them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use crate::cli::{BackupArgs, RestoreArgs};
use crate::database::{self, Database};
use crate::dir::{InstallDir, Slot, State, timestamp};
use crate::docker::Compose;
use crate::host::Probe;
use crate::report::{Code, Command, Failure, Report};
use crate::{services, wait};

fn say(message: &str) {
    eprintln!("· {message}");
}

pub fn backup(dir: &InstallDir, args: &BackupArgs) -> Result<Report, Failure> {
    dir.load_state()?;
    let _lock = dir.lock()?;
    let state = dir.load_state()?;
    let out = match &args.out {
        Some(path) => {
            let path = absolute(path)?;
            if path.exists() {
                return Err(Failure::new(
                    Code::UsageInvalid,
                    format!("Il file {} esiste già: backup non lo sovrascrive.", path.display()),
                    "Indica un file nuovo con --out, oppure togli --out per un nome nuovo in backups/.",
                )
                .with_details(json!({ "file": path.display().to_string() })));
            }
            path
        }
        None => new_backup_file(dir),
    };
    let compose = Compose::new(dir, &state.project);
    let db = Database::new(dir, &state, &compose)?;
    if !db.ready() {
        return Err(database_down());
    }
    say("copio il database");
    let bytes = db.dump(&out)?;
    let file = out.display().to_string();
    let text = format!("Backup del database in {file} ({bytes} byte, permessi 600).\n");
    Ok(Report::success(
        Command::Backup,
        true,
        json!({ "file": file, "bytes": bytes }),
        text,
    ))
}

pub fn restore(
    dir: &InstallDir,
    args: &RestoreArgs,
    confirm: bool,
    probe: &dyn Probe,
    timeout: Duration,
) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let file = absolute(&args.file)?;
    if !database::is_dump(&file) {
        return Err(Failure::new(
            Code::BackupNotFound,
            format!("{} non esiste o non è un backup di lgw.", file.display()),
            format!(
                "Indica un file scritto da lgw backup; quelli dell'installazione sono in {}.",
                dir.backups().display()
            ),
        )
        .with_details(json!({ "file": file.display().to_string() })));
    }
    if !confirm {
        let (old, new) = (state.active_slot, state.active_slot.other());
        let plan = [
            format!(
                "copia di sicurezza del database com'è, in {}",
                dir.backups().display()
            ),
            "ferma il piano di controllo".into(),
            format!("ripristina il database da {}", file.display()),
            "avvia il piano di controllo".into(),
            format!(
                "avvia un nodo nuovo nello slot {} e ritira lo slot {}",
                new.as_str(),
                old.as_str()
            ),
        ];
        return Err(Failure::new(
            Code::ConfirmationRequired,
            format!(
                "Il ripristino sostituisce tutto il database con il contenuto di {}: le modifiche fatte dopo quel backup si perdono.",
                file.display()
            ),
            "Chiedi conferma alla persona; con il suo consenso ripeti il comando con --confirm.",
        )
        .with_details(json!({ "plan": plan })));
    }

    let _lock = dir.lock()?;
    let mut state = dir.load_state()?;
    let project = state.project.clone();
    let compose = Compose::new(dir, &project);
    let db = Database::new(dir, &state, &compose)?;
    if !db.ready() {
        return Err(database_down());
    }
    let safety = new_backup_file(dir);
    say(&format!(
        "copia di sicurezza del database in {}",
        safety.display()
    ));
    db.dump(&safety)?;

    say("fermo il piano di controllo");
    compose.stop(&["control-plane"])?;
    // Until a new node is in service, the one there holds a snapshot newer than the ones
    // the restored control plane makes.
    state.node_stale = true;
    dir.save_state(&state)?;
    say(&format!("ripristino il database da {}", file.display()));
    let restored = db.restore(&file).map_err(|f| match f.code {
        Code::InternalError => Failure::new(
            Code::InternalError,
            "Il ripristino non è riuscito: il database è rimasto com'era, e il piano di controllo riparte con quello.",
            "Controlla che il file sia un backup di questa installazione, fatto da questa versione o da una precedente; i dettagli dicono cosa ha risposto PostgreSQL.",
        )
        .with_details(json!({ "reason": f.details.map(|d| d["reason"].clone()) })),
        _ => f,
    });
    // The control plane starts again in any case: with the old database if the restore
    // did not happen.
    let started = start_control_plane(&state, &compose, probe, timeout);
    if restored.is_err() {
        // The database is the one of before: so is the snapshot of the node in service.
        state.node_stale = false;
        dir.save_state(&state)?;
    }
    restored?;
    started?;

    services::replace_node(
        dir,
        &mut state,
        &compose,
        probe,
        timeout,
        "lgw restore",
        |slot| node_not_ready(slot, timeout),
    )?;
    state.node_stale = false;
    dir.save_state(&state)?;

    let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let result = json!({
        "file": file.display().to_string(),
        "bytes": bytes,
        "safety_backup": safety.display().to_string(),
    });
    let text = format!(
        "Database ripristinato da {}; nodo nuovo in servizio nello slot {}.\nLa copia di prima è in {}.\n",
        file.display(),
        state.active_slot.as_str(),
        safety.display()
    );
    Ok(Report::success(Command::Restore, true, result, text))
}

fn start_control_plane(
    state: &State,
    compose: &Compose,
    probe: &dyn Probe,
    timeout: Duration,
) -> Result<(), Failure> {
    services::ports_free(state, probe, &["control-plane"], "lgw restore")?;
    compose.up(&["control-plane"])?;
    let port = state.ports.control_plane;
    if wait::until(timeout, || wait::http_ok(port, "/healthz")) {
        return Ok(());
    }
    Err(Failure::new(
        Code::ControlPlaneNotReady,
        format!(
            "Il piano di controllo non è pronto dopo {} secondi.",
            timeout.as_secs()
        ),
        "Guarda il log con lgw logs control-plane. Il traffico continua con il nodo in servizio e la configurazione di prima.",
    ))
}

fn node_not_ready(new: Slot, timeout: Duration) -> Failure {
    let (slot, old) = (new.as_str(), new.other().as_str());
    Failure::new(
        Code::NodeNotReady,
        format!(
            "Il database è ripristinato, ma il nodo nuovo dello slot {slot} non è diventato pronto in {} secondi: lo slot {old} resta in servizio, con la configurazione di prima del ripristino.",
            timeout.as_secs()
        ),
        format!(
            "Leggi il log con «lgw logs gateway-{slot}» e correggi; poi ripeti lo stesso lgw restore con --confirm, che dà lo stesso database."
        ),
    )
}

pub fn database_down() -> Failure {
    Failure::new(
        Code::DatabaseNotReady,
        "Il PostgreSQL dell'installazione non è in esecuzione.",
        "Guarda lo stato con lgw status; lgw install avvia i servizi fermi.",
    )
}

/// A new file in `backups/`, named after the time.
pub fn new_backup_file(dir: &InstallDir) -> PathBuf {
    let stamp = timestamp();
    let mut file = dir.backups().join(format!("{stamp}.dump"));
    let mut n = 2;
    while file.exists() {
        file = dir.backups().join(format!("{stamp}-{n}.dump"));
        n += 1;
    }
    file
}

fn absolute(path: &Path) -> Result<PathBuf, Failure> {
    std::path::absolute(path).map_err(|e| Failure::internal(format!("{}: {e}", path.display())))
}
