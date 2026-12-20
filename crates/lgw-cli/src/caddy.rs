//! Caddy without restarts (ADR-0048): the copies of the certificates it reads, and its
//! reload through the admin socket in its container. `lgw reload` is the command; install
//! and upgrade use the same pieces.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::check;
use crate::cli::Tls;
use crate::dir::State;
use crate::dir::{InstallDir, Options, Secret, private_dir, write_file};
use crate::docker::{self, Compose};
use crate::render;
use crate::report::{Code, Command, Failure, Report};

/// The Caddyfile in the container of Caddy.
const CADDYFILE: &str = "/etc/caddy/Caddyfile";

/// What the directory of the copies holds: certificate and key, or nothing.
#[derive(PartialEq)]
pub struct Copies {
    cert: Option<String>,
    key: Option<Secret>,
}

fn copies_dir(dir: &InstallDir) -> PathBuf {
    dir.secrets().join(render::TLS_COPIES)
}

fn fail(path: &Path, e: std::io::Error) -> Failure {
    Failure::internal(format!("{}: {e}", path.display()))
}

/// The copies Caddy reads now.
fn current(dir: &InstallDir) -> Copies {
    let d = copies_dir(dir);
    Copies {
        cert: fs::read_to_string(d.join("cert.pem")).ok(),
        key: fs::read_to_string(d.join("key.pem")).ok().map(Secret::new),
    }
}

/// The files of the configuration Caddy serves: its Caddyfile and the copies of the
/// certificates. Taken before writing new ones, to put back if Caddy refuses them.
pub struct Served {
    caddyfile: Option<String>,
    copies: Copies,
}

fn caddyfile_path(dir: &InstallDir) -> PathBuf {
    dir.root().join("caddy/Caddyfile")
}

pub fn served(dir: &InstallDir) -> Served {
    Served {
        caddyfile: fs::read_to_string(caddyfile_path(dir)).ok(),
        copies: current(dir),
    }
}

/// Writes the Caddyfile of `state`; true if it changed.
pub fn write_caddyfile(dir: &InstallDir, state: &State) -> Result<bool, Failure> {
    write_file(&caddyfile_path(dir), &render::caddyfile(state), 0o644)
}

/// Whether the Caddyfile on disk is the one of `state`. A reload Caddy refuses puts the
/// files back, so the Caddyfile on disk is the one Caddy serves, but for a command cut
/// off between writing it and the reload.
pub fn has_caddyfile_of(dir: &InstallDir, state: &State) -> bool {
    fs::read_to_string(caddyfile_path(dir)).is_ok_and(|text| text == render::caddyfile(state))
}

/// Brings the copies to `options`: with `files`, the certificate and the key of the
/// person, checked first; otherwise none. Returns whether they changed. Creates the
/// directory in every mode, since the compose mounts it.
pub fn copy_certificates(dir: &InstallDir, options: &Options) -> Result<bool, Failure> {
    let d = copies_dir(dir);
    private_dir(&d).map_err(|e| fail(&d, e))?;
    let wanted = match (options.tls, &options.tls_cert, &options.tls_key) {
        (Tls::Files, Some(cert), Some(key)) => {
            check::tls_files(cert, key)?;
            let read = |file: &Path| {
                fs::read_to_string(file).map_err(|_| {
                    Failure::new(
                        Code::TlsFilesInvalid,
                        format!("{} non si legge.", file.display()),
                        "Controlla che il file ci sia e sia leggibile da questo utente.",
                    )
                })
            };
            Copies {
                cert: Some(read(cert)?),
                key: Some(Secret::new(read(key)?)),
            }
        }
        _ => Copies {
            cert: None,
            key: None,
        },
    };
    put(dir, &wanted)
}

/// Writes `copies`, each file through a new one and a rename, or removes them.
pub fn put(dir: &InstallDir, copies: &Copies) -> Result<bool, Failure> {
    let d = copies_dir(dir);
    let mut changed = false;
    for (name, text, mode) in [
        ("cert.pem", copies.cert.as_deref(), 0o644),
        ("key.pem", copies.key.as_ref().map(Secret::expose), 0o600),
    ] {
        let file = d.join(name);
        match text {
            Some(text) => changed |= write_file(&file, text, mode)?,
            None if file.exists() => {
                fs::remove_file(&file).map_err(|e| fail(&file, e))?;
                changed = true;
            }
            None => {}
        }
    }
    Ok(changed)
}

/// Asks the running Caddy to read its Caddyfile and certificates again. Connections in
/// progress finish with the configuration they had. `Err` carries what Caddy answered,
/// which holds no secret: paths and the reason.
pub fn reload_caddy(compose: &Compose) -> Result<(), Failure> {
    let out = compose.exec(
        "caddy",
        &[
            "caddy",
            "reload",
            "--config",
            CADDYFILE,
            "--address",
            &format!("unix/{}", render::CADDY_ADMIN_SOCKET),
            "--force",
        ],
    )?;
    if out.status.success() {
        return Ok(());
    }
    Err(Failure::new(
        Code::CaddyNotReady,
        "Caddy non ha accettato la ricarica.",
        "Guarda lo stato con lgw status e il log con lgw logs caddy; lgw install riavvia i servizi fermi.",
    )
    .with_details(json!({ "caddy": docker::last_lines(&out.stderr) })))
}

/// Whether the running Caddy listens on the admin socket. One from a version before
/// ADR-0048 has `admin off`, and reads a new configuration only when it starts.
pub fn reloadable(compose: &Compose) -> bool {
    compose.exec_ok("caddy", &["test", "-S", render::CADDY_ADMIN_SOCKET])
}

/// Reloads Caddy after its Caddyfile or the copies of the certificates changed; `before`
/// is what it served. If Caddy refuses, the files go back to `before`: Caddy keeps the
/// configuration it had, and a restart finds the files that go with it. Refused new
/// copies are `tls.files_invalid`; anything else Caddy refuses, `caddy.not_ready`.
pub fn reload_or_restore(
    dir: &InstallDir,
    compose: &Compose,
    before: &Served,
) -> Result<(), Failure> {
    let Err(refused) = reload_caddy(compose) else {
        return Ok(());
    };
    let certificates = current(dir) != before.copies;
    put(dir, &before.copies)?;
    if let Some(text) = &before.caddyfile {
        write_file(&caddyfile_path(dir), text, 0o644)?;
    }
    if !certificates {
        return Err(refused);
    }
    let mut failure = Failure::new(
        Code::TlsFilesInvalid,
        "Caddy rifiuta il certificato nuovo: resta in uso quello di prima.",
        "Controlla che certificato e chiave combacino e non siano scaduti, poi ripeti il comando.",
    );
    failure.details = refused.details;
    Err(failure)
}

/// Caddy must run for a reload: stopped, `caddy.not_ready`.
pub fn ensure_running(compose: &Compose) -> Result<(), Failure> {
    let running = compose
        .ps()?
        .iter()
        .any(|c| c.service == "caddy" && c.status() == "running");
    if running {
        return Ok(());
    }
    Err(Failure::new(
        Code::CaddyNotReady,
        "Caddy non è in esecuzione.",
        "Avvia i servizi fermi con lgw install, con le opzioni dell'installazione; lgw status dice quali sono.",
    ))
}

/// `lgw reload`.
pub fn reload(dir: &InstallDir) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let _lock = dir.lock()?;
    let compose = Compose::new(dir, &state.project);
    ensure_running(&compose)?;
    let before = served(dir);
    let certificate_changed = copy_certificates(dir, &state.options)?;
    let caddyfile = write_caddyfile(dir, &state)?;
    reload_or_restore(dir, &compose, &before)?;
    let text = if certificate_changed {
        "Caddy usa il certificato nuovo; le richieste in corso hanno finito con quello di prima.\n"
    } else {
        "Caddy ha riletto la configurazione: il certificato non è cambiato.\n"
    };
    Ok(Report::success(
        Command::Reload,
        certificate_changed || caddyfile,
        json!({ "certificate_changed": certificate_changed }),
        text.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::sample_state;

    fn fresh(name: &str) -> (InstallDir, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("lgw-cli-caddy-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("person")).unwrap();
        (InstallDir::new(&base.join("lgw")), base)
    }

    const CERT: &str = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    const KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n";

    #[test]
    fn the_copies_follow_the_files_of_the_person_even_renamed_into_place() {
        let (dir, base) = fresh("copies");
        let (cert, key) = (base.join("person/cert.pem"), base.join("person/key.pem"));
        fs::write(&cert, CERT).unwrap();
        fs::write(&key, KEY).unwrap();
        let mut options = sample_state(47081).options;
        options.tls = Tls::Files;
        options.tls_cert = Some(cert.clone());
        options.tls_key = Some(key.clone());

        assert!(copy_certificates(&dir, &options).unwrap());
        let copies = copies_dir(&dir);
        assert_eq!(fs::read_to_string(copies.join("cert.pem")).unwrap(), CERT);
        let mode = |f: &str| {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(copies.join(f)).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode("cert.pem"), mode("key.pem")), (0o644, 0o600));
        assert!(
            !copy_certificates(&dir, &options).unwrap(),
            "same files, nothing to do"
        );

        // A renewal that writes a new file and renames it over the old one, as certbot
        // and most tools do: a new inode at the same path.
        let renewed = CERT.replace("MIIB", "MIIC");
        let aside = base.join("person/cert.pem.new");
        fs::write(&aside, &renewed).unwrap();
        fs::rename(&aside, &cert).unwrap();
        let before = current(&dir);
        assert!(copy_certificates(&dir, &options).unwrap());
        assert_eq!(
            fs::read_to_string(copies.join("cert.pem")).unwrap(),
            renewed
        );

        // Refused by Caddy: the copies go back to what it had.
        assert!(put(&dir, &before).unwrap());
        assert_eq!(fs::read_to_string(copies.join("cert.pem")).unwrap(), CERT);

        // Another mode: no copies, the directory stays for the compose.
        options.tls = Tls::Acme;
        assert!(copy_certificates(&dir, &options).unwrap());
        assert!(copies.is_dir() && !copies.join("key.pem").exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn files_that_do_not_pass_the_check_never_reach_the_copies() {
        let (dir, base) = fresh("invalid");
        let (cert, key) = (base.join("person/cert.pem"), base.join("person/key.pem"));
        fs::write(&cert, CERT).unwrap();
        fs::write(&key, "not a key").unwrap();
        let mut options = sample_state(47081).options;
        options.tls = Tls::Files;
        options.tls_cert = Some(cert);
        options.tls_key = Some(key);
        let e = copy_certificates(&dir, &options).unwrap_err();
        assert_eq!(e.code, Code::TlsFilesInvalid);
        assert!(!e.message.contains("not a key"));
        assert!(!copies_dir(&dir).join("key.pem").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
