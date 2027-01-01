//! `lgw reconfigure` (ADR-0048): another public URL or TLS for an installation. First a
//! plan, which the person approves (H5). With `--confirm` the control plane starts again
//! with the new URL while the nodes serve, Caddy reloads, and `gateway_url` follows the URL
//! if it held the old one. `state.json` is written last: a run cut off is resumed by
//! running it again.

use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};

use crate::api;
use crate::caddy;
use crate::check;
use crate::cli::{InstallArgs, ReconfigureArgs, Tls};
use crate::dir::{InstallDir, Options, State, write_file};
use crate::docker::Compose;
use crate::host::Probe;
use crate::install::{self, Keys, Run};
use crate::plan::{Plan, tls_name};
use crate::render;
use crate::report::{Code, Command, Failure, Report, Warning, WarningCode};

/// The options of `install` that `reconfigure` changes.
pub const OPTIONS: &[&str] = &[
    "--public-url",
    "--tls",
    "--tls-cert",
    "--tls-key",
    "--acme-email",
];

/// The services of an installation with a port of their own on the host.
const SERVICES: &[&str] = &[
    "control-plane",
    "gateway-a",
    "gateway-b",
    "bifrost-a",
    "bifrost-b",
    "postgres",
    "valkey",
];

const COMMAND: &str = "lgw reconfigure";

fn say(message: &str) {
    eprintln!("· {message}");
}

pub fn run(
    dir: &InstallDir,
    args: &ReconfigureArgs,
    confirm: bool,
    probe: &dyn Probe,
    timeout: Duration,
) -> Report {
    reconfigure(dir, args, confirm, probe, timeout)
        .unwrap_or_else(|f| Report::failure(Command::Reconfigure, f))
}

fn reconfigure(
    dir: &InstallDir,
    args: &ReconfigureArgs,
    confirm: bool,
    probe: &dyn Probe,
    timeout: Duration,
) -> Result<Report, Failure> {
    let state = dir.load_state()?;
    let _lock = dir.lock()?;
    let target = target(&state, args)?;
    // With the options in use there is nothing to approve: the files go back to them.
    let same = install::differing(&state.options, &target.options).is_empty();
    if !same && !confirm {
        return Err(confirmation(dir, &state, &target));
    }

    let compose = Compose::new(dir, &state.project);
    if !same {
        // Before anything changes.
        checks(dir, &state, &target, probe)?;
        caddy::ensure_running(&compose)?;
    }
    let mut run = Run::new(dir, probe, timeout, None, None);
    let keys = run.keys(&target)?;
    // The control plane first: Admin API and console stop for a few seconds, the nodes
    // serve with their last snapshot (invariant 5).
    // A stopped one starts only for new options: the steps after need the Admin API.
    let control_plane_changed = control_plane(dir, &mut run, &target, &keys, &compose, !same)?;
    let before = caddy::served(dir);
    let certificates = caddy::copy_certificates(dir, &target.options)?;
    let caddyfile = caddy::write_caddyfile(dir, &target)?;
    // Always with new options: a run cut off between the Caddyfile and the reload left
    // the file new and Caddy with the old one.
    if !same || certificates || caddyfile {
        caddy::ensure_running(&compose)?;
        say("ricarico Caddy");
        if let Err(refused) = caddy::reload_or_restore(dir, &compose, &before) {
            if !same {
                say("Caddy rifiuta la configurazione nuova: rimetto il piano di controllo com'era");
                control_plane(dir, &mut run, &state, &keys, &compose, true)?;
            }
            return Err(refused);
        }
    }

    let url_changed = state.options.public_url != target.options.public_url;
    let mut warnings = Vec::new();
    let gateway_url_updated = url_changed && follow_url(dir, &state, &target)?;
    let redirect_uri = redirect_uri(&target.options.public_url);
    if url_changed && !surely_without_identity_providers(&target) {
        warnings.push(Warning {
            code: WarningCode::OidcRedirectUriChanged,
            message: format!(
                "L'URL pubblico è cambiato: registra nell'identity provider il redirect URI {redirect_uri}, altrimenti l'accesso alla console fallisce."
            ),
        });
    }
    if !same {
        dir.save_state(&target)?;
    }

    let changed = !same || control_plane_changed || certificates || caddyfile || run.changed;
    let options = &target.options;
    let ports = list(&target.ports.public);
    let text = if !same {
        format!(
            "Il gateway risponde su {}; Caddy ascolta sulle porte {ports}.\n{}",
            options.public_url,
            if gateway_url_updated {
                format!(
                    "L'indirizzo del gateway (gateway_url) è ora {}.\n",
                    options.public_url
                )
            } else {
                String::new()
            }
        )
    } else if changed {
        "URL pubblico e TLS erano già questi: i file sono tornati come li registra l'installazione.\n".to_string()
    } else {
        "Nulla da fare: URL pubblico e TLS sono già questi.\n".to_string()
    };
    let result = json!({
        "public_url": options.public_url,
        "tls": tls_name(options.tls),
        "public_ports": target.ports.public,
        "gateway_url_updated": gateway_url_updated,
        "oidc_redirect_uri": redirect_uri,
    });
    let mut report = Report::success(Command::Reconfigure, changed, result, text);
    if options.tls == Tls::Off {
        warnings.push(Warning {
            code: WarningCode::TlsOff,
            message: "Installazione senza TLS: va bene dietro un proxy che fa il TLS, da dichiarare fra i proxy fidati, o per una prova.".into(),
        });
    }
    report.warnings = warnings;
    Ok(report)
}

/// The options of `install` for the installation `args` ask for: those given, and the
/// recorded ones for the rest. Certificate and key stay while the TLS stays `files`, the
/// email of ACME while it stays `acme`.
fn wanted(old: &Options, args: &ReconfigureArgs) -> InstallArgs {
    let tls = args.tls.unwrap_or(old.tls);
    let files = tls == Tls::Files && old.tls == Tls::Files;
    let acme = tls == Tls::Acme && old.tls == Tls::Acme;
    InstallArgs {
        public_url: Some(
            args.public_url
                .clone()
                .unwrap_or_else(|| old.public_url.clone()),
        ),
        admin_email: Some(old.admin_email.clone()),
        tls: Some(tls),
        tls_cert: args
            .tls_cert
            .clone()
            .or_else(|| old.tls_cert.clone().filter(|_| files)),
        tls_key: args
            .tls_key
            .clone()
            .or_else(|| old.tls_key.clone().filter(|_| files)),
        acme_email: args
            .acme_email
            .clone()
            .or_else(|| old.acme_email.clone().filter(|_| acme)),
        ..InstallArgs::default()
    }
}

/// The installation `args` ask for: the recorded one with the new options, checked with
/// the rules of `install`, and the ports of Caddy they decide.
fn target(state: &State, args: &ReconfigureArgs) -> Result<State, Failure> {
    let plan = Plan::from_args(&wanted(&state.options, args))?;
    let mut options = plan.options()?;
    // A public URL or TLS change never changes storage, tracing or the way out.
    options.outbound = state.options.outbound.clone();
    options.otel_traces_endpoint = state.options.otel_traces_endpoint.clone();
    options.external_database = state.options.external_database;
    options.valkey = state.options.valkey;
    let mut target = state.clone();
    target.options = options;
    target.ports.public = plan.public_ports();
    Ok(target)
}

fn list(ports: &[u16]) -> String {
    ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The URL the identity providers send the browser back to, as the control plane builds
/// it.
fn redirect_uri(public_url: &str) -> String {
    format!(
        "{}/admin/v1/auth/callback",
        public_url.trim_end_matches('/')
    )
}

/// `confirmation.required`, with what `--confirm` would do.
fn confirmation(dir: &InstallDir, state: &State, target: &State) -> Failure {
    let (old, new) = (&state.options, &target.options);
    let mut plan = Vec::new();
    if old.public_url != new.public_url {
        plan.push(format!(
            "URL pubblico: {} → {}",
            old.public_url, new.public_url
        ));
    }
    if old.tls != new.tls {
        plan.push(format!(
            "TLS: {} → {}",
            tls_name(old.tls),
            tls_name(new.tls)
        ));
    }
    if let (Some(cert), Some(key)) = (&new.tls_cert, &new.tls_key)
        && (old.tls_cert != new.tls_cert || old.tls_key != new.tls_key)
    {
        plan.push(format!(
            "certificato {} e chiave {}, copiati in {}",
            cert.display(),
            key.display(),
            dir.secrets().join(render::TLS_COPIES).display()
        ));
    }
    if new.tls == Tls::Acme && old.acme_email != new.acme_email {
        plan.push(match &new.acme_email {
            Some(email) => format!("email per l'autorità di certificazione: {email}"),
            None => "nessuna email per l'autorità di certificazione".to_string(),
        });
    }
    if state.ports.public != target.ports.public {
        plan.push(format!(
            "porte di Caddy: {} → {}",
            list(&state.ports.public),
            list(&target.ports.public)
        ));
    }
    if old.public_url != new.public_url {
        plan.push(gateway_url_plan(dir, state, target));
        plan.push(format!(
            "redirect URI dell'OIDC: {}, da registrare nell'identity provider",
            redirect_uri(&new.public_url)
        ));
        plan.push(
            "riavvia il piano di controllo: Admin API e console si fermano qualche secondo, il traffico dei nodi continua"
                .to_string(),
        );
    }
    plan.push("ricarica Caddy senza interrompere le richieste in corso".to_string());
    Failure::new(
        Code::ConfirmationRequired,
        "Cambiare URL pubblico o TLS tocca chi sta fuori: i client con l'URL vecchio, l'identity provider, le sessioni della console.",
        "Mostra il piano alla persona; con il suo consenso ripeti lo stesso comando con --confirm.",
    )
    .with_details(json!({ "plan": plan }))
}

/// What happens to `gateway_url`, from the settings if the Admin API answers.
fn gateway_url_plan(dir: &InstallDir, state: &State, target: &State) -> String {
    let (old, new) = (&state.options.public_url, &target.options.public_url);
    match settings(dir, state).map(|(s, _)| gateway_url(&s)) {
        Ok(Some(url)) if url == *new => format!("gateway_url: è già {new}"),
        Ok(Some(url)) if url != *old => {
            format!("gateway_url: resta {url}, scelto dalla console")
        }
        Ok(_) => format!("gateway_url: passa a {new}"),
        Err(_) => format!(
            "gateway_url: passa a {new} se è {old} o vuoto; un valore scelto dalla console resta"
        ),
    }
}

/// The checks of `check` for the new options: the certificate with `files`, and the new
/// ports of Caddy free. A port of Caddy already is not taken: one of the URL in use, or
/// of the new URL after a run cut off past the reload.
fn checks(
    dir: &InstallDir,
    state: &State,
    target: &State,
    probe: &dyn Probe,
) -> Result<(), Failure> {
    if let (Tls::Files, Some(cert), Some(key)) = (
        target.options.tls,
        &target.options.tls_cert,
        &target.options.tls_key,
    ) {
        check::tls_files(cert, key)?;
    }
    for &port in &target.ports.public {
        if let Some(service) = SERVICES
            .iter()
            .find(|s| render::port(state, s) == Some(port))
        {
            return Err(Failure::new(
                Code::PortInUse,
                format!("La porta {port} è di un servizio dell'installazione, {service}."),
                "Indica un'altra porta nell'URL pubblico.",
            )
            .with_details(json!({ "port": port })));
        }
    }
    let listening = probe
        .listening_ports()
        .map_err(|e| Failure::internal(format!("listening ports: {e}")))?;
    let caddy_has_them = caddy::has_caddyfile_of(dir, target);
    for &port in &target.ports.public {
        if listening.contains(&port) && !state.ports.public.contains(&port) && !caddy_has_them {
            return Err(check::port_in_use(port));
        }
    }
    Ok(())
}

/// Brings the environment of the control plane to `state`, and the control plane with it:
/// started again, and waited for, if the environment changed. A stopped one starts only
/// if `needed`; otherwise it reads the file when it starts. Returns whether anything
/// changed.
fn control_plane(
    dir: &InstallDir,
    run: &mut Run,
    state: &State,
    keys: &Keys,
    compose: &Compose,
    needed: bool,
) -> Result<bool, Failure> {
    let env = render::control_plane_env(state, &keys.secrets());
    let changed = write_file(&dir.secret("control-plane.env"), &env, 0o600)?;
    let mut running = run.running(compose)?;
    if !running.contains("control-plane") && !needed {
        return Ok(changed);
    }
    let started = run.start(state, compose, &mut running, &["control-plane"])?;
    if !started && !changed {
        return Ok(false);
    }
    if !started {
        compose.up_fresh(&["control-plane"])?;
    }
    say(&format!(
        "piano di controllo riavviato con l'URL {}",
        state.options.public_url
    ));
    run.control_plane_ready(state, COMMAND)?;
    Ok(true)
}

/// The installation settings, with the etag of the read.
fn settings(dir: &InstallDir, state: &State) -> Result<(Value, String), Failure> {
    let admin = dir.read_admin_token()?;
    let read = api::call(
        state.ports.control_plane,
        &Method::GET,
        "/installation/settings",
        None,
        Some(&admin),
        &[],
    )?;
    if read.status != 200 {
        return Err(install::refused_during(read, COMMAND));
    }
    let etag = read.etag.clone().unwrap_or_default();
    Ok((read.body.unwrap_or_else(|| json!({})), etag))
}

/// `gateway_url` of the settings, if it has one.
fn gateway_url(settings: &Value) -> Option<String> {
    settings["gateway_url"]
        .as_str()
        .filter(|u| !u.is_empty())
        .map(|u| u.trim_end_matches('/').to_string())
}

/// Moves `gateway_url` to the new URL if it holds the old one, or none: another value was
/// chosen from the console and stays. Returns whether it holds the new URL.
fn follow_url(dir: &InstallDir, state: &State, target: &State) -> Result<bool, Failure> {
    let (old, new) = (&state.options.public_url, &target.options.public_url);
    let (mut current, etag) = settings(dir, target)?;
    match gateway_url(&current) {
        Some(url) if url == *new => return Ok(true),
        Some(url) if url != *old => return Ok(false),
        _ => {}
    }
    current["gateway_url"] = json!(new);
    let admin = dir.read_admin_token()?;
    let write = api::call(
        target.ports.control_plane,
        &Method::PUT,
        "/installation/settings",
        Some(&current),
        Some(&admin),
        &[
            ("If-Match", etag.as_str()),
            ("x-gateway-change-reason", COMMAND),
        ],
    )?;
    if write.status != 200 {
        return Err(install::refused_during(write, COMMAND));
    }
    say(&format!("gateway_url ora è {new}"));
    Ok(true)
}

/// Whether the login page surely has no identity provider: without the answer, the
/// warning goes anyway.
fn surely_without_identity_providers(state: &State) -> bool {
    api::call(
        state.ports.control_plane,
        &Method::GET,
        "/auth/identity-providers",
        None,
        None,
        &[],
    )
    .ok()
    .filter(|a| a.status == 200)
    .and_then(|a| a.body)
    .and_then(|b| b["data"].as_array().map(Vec::is_empty))
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use crate::dir::sample_state;
    use crate::testing::Listening;

    fn files_state() -> State {
        let mut state = sample_state(47081);
        let o = &mut state.options;
        o.public_url = "https://gw.example.com".into();
        o.tls = Tls::Files;
        o.tls_cert = Some("/etc/ssl/gw.pem".into());
        o.tls_key = Some("/etc/ssl/gw.key".into());
        state.ports.public = vec![80, 443];
        state
    }

    #[test]
    fn options_not_given_stay_as_recorded() {
        let mut state = files_state();
        state.options.otel_traces_endpoint = Some(
            "https://otel.example.org/v1/traces"
                .to_string()
                .try_into()
                .unwrap(),
        );
        let args = ReconfigureArgs {
            public_url: Some("https://gw.example.com:8443".into()),
            ..ReconfigureArgs::default()
        };
        let target = target(&state, &args).unwrap();
        assert_eq!(target.options.public_url, "https://gw.example.com:8443");
        assert_eq!(target.options.tls, Tls::Files);
        assert_eq!(
            target.options.tls_key,
            Some(PathBuf::from("/etc/ssl/gw.key"))
        );
        assert_eq!(target.ports.public, [80, 8443]);
        assert_eq!(
            install::differing(&state.options, &target.options),
            ["--public-url"]
        );
        let same = super::target(&state, &ReconfigureArgs::default()).unwrap();
        assert_eq!(same, state, "no options, the installation as it is");
    }

    #[test]
    fn another_tls_drops_the_options_of_the_old_one() {
        let state = files_state();
        let acme = ReconfigureArgs {
            tls: Some(Tls::Acme),
            acme_email: Some("ops@example.com".into()),
            ..ReconfigureArgs::default()
        };
        let target = target(&state, &acme).unwrap();
        assert_eq!(
            (&target.options.tls_cert, &target.options.tls_key),
            (&None, &None)
        );
        assert_eq!(
            target.options.acme_email.as_deref(),
            Some("ops@example.com")
        );

        // Back to files: the certificate is needed again, the old one is not assumed.
        let mut acme_state = state.clone();
        acme_state.options = target.options;
        let files = ReconfigureArgs {
            tls: Some(Tls::Files),
            ..ReconfigureArgs::default()
        };
        let f = super::target(&acme_state, &files).unwrap_err();
        assert_eq!(f.details.unwrap()["option"], "--tls-cert");

        // The rules of install: off with an email of ACME is a contradiction.
        let off = ReconfigureArgs {
            tls: Some(Tls::Off),
            acme_email: Some("ops@example.com".into()),
            ..ReconfigureArgs::default()
        };
        assert_eq!(
            super::target(&state, &off).unwrap_err().code,
            Code::UsageInvalid
        );
    }

    #[test]
    fn the_plan_says_what_changes_for_those_outside() {
        let dir = InstallDir::new(std::path::Path::new("/nonexistent/lgw"));
        let state = sample_state(1);
        let args = ReconfigureArgs {
            public_url: Some("https://gw.example.com".into()),
            tls: Some(Tls::Acme),
            ..ReconfigureArgs::default()
        };
        let target = target(&state, &args).unwrap();
        let f = confirmation(&dir, &state, &target);
        assert_eq!(f.code, Code::ConfirmationRequired);
        let details = f.details.unwrap();
        let plan: Vec<&str> = details["plan"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        assert_eq!(
            plan[..3],
            [
                "URL pubblico: http://127.0.0.1:47080 → https://gw.example.com",
                "TLS: off → acme",
                "porte di Caddy: 47080 → 80, 443",
            ]
        );
        // Without an Admin API to ask, the rule itself.
        assert!(plan[3].starts_with("gateway_url: passa a https://gw.example.com se è"));
        assert!(plan[4].contains("https://gw.example.com/admin/v1/auth/callback"));
        assert!(
            plan.iter()
                .any(|l| l.starts_with("riavvia il piano di controllo"))
        );
        assert!(plan.last().unwrap().starts_with("ricarica Caddy"));
    }

    #[test]
    fn the_new_ports_are_free_or_already_of_caddy() {
        let base = std::env::temp_dir().join(format!("lgw-cli-reconfigure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("caddy")).unwrap();
        let dir = InstallDir::new(&base);
        let state = sample_state(47081);
        let to = |port: u16| {
            let args = ReconfigureArgs {
                public_url: Some(format!("http://127.0.0.1:{port}")),
                ..ReconfigureArgs::default()
            };
            target(&state, &args).unwrap()
        };
        let probe = |ports: &[u16]| Listening(ports.iter().copied().collect::<BTreeSet<u16>>());

        assert!(checks(&dir, &state, &to(8080), &probe(&[47080])).is_ok());
        let f = checks(&dir, &state, &to(8080), &probe(&[47080, 8080])).unwrap_err();
        assert_eq!(
            (f.code, f.details.unwrap()["port"].as_u64()),
            (Code::PortInUse, Some(8080))
        );
        // A run cut off after the reload: Caddy has the Caddyfile of the new URL, and the
        // port is its own.
        caddy::write_caddyfile(&dir, &to(8080)).unwrap();
        assert!(checks(&dir, &state, &to(8080), &probe(&[47080, 8080])).is_ok());

        // A port of a service of the installation, even stopped, is not for Caddy.
        let f = checks(&dir, &state, &to(state.ports.gateway_b), &probe(&[])).unwrap_err();
        assert_eq!(f.code, Code::PortInUse);
        assert!(f.message.contains("gateway-b"), "{}", f.message);
        std::fs::remove_dir_all(base).unwrap();
    }
}
