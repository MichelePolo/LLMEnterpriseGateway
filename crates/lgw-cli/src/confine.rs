//! `lgw confine`: runs a command in a container whose only way out is the gateway, and
//! reports every attempt to reach anything else (docs/spec/lgw.md, ADR-0055).
//!
//! The container sits on an internal Docker network made for the run. The only other
//! machine there is the sentinel, a hidden subcommand of this same executable: it is the
//! DNS of the network, receives every connection, and passes those towards the gateway and
//! the allowed destinations to the relay that `lgw` runs on the host. Everything Docker
//! gets carries a label with the host and the pid of this `lgw`, so that a run that was
//! killed is cleaned up by the next one.

mod dns;
mod receipts;
mod relay;
pub mod sentinel;
mod wire;

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use time::OffsetDateTime;
use url::{Host, Url};

use self::receipts::{POLLING, REQUIRE_LOCAL, Reader, Summary};
use self::relay::{Allowed, Observed, Plan, Relay, TOKEN_ENV};
use self::wire::Net;
use crate::cli::ConfineArgs;
use crate::client;
use crate::dir::{InstallDir, Secret, random_secret};
use crate::docker;
use crate::images;
use crate::report::{Code, Command, Failure, Report, Warning, WarningCode};

/// The label on the networks and containers of a run: `<host>:<pid>` of its `lgw`.
const OWNER_LABEL: &str = "org.lgw.confine.owner";
/// The gateway's name in the container when `--url` has an address or `localhost`.
const GATEWAY_ALIAS: &str = "lgw-gateway";
/// Overrides the sentinel's image, for a development build linked to the glibc.
pub const SENTINEL_BASE_ENV: &str = "LGW_CONFINE_SENTINEL_BASE";
/// The variables of the container that `lgw` sets.
const RESERVED_PREFIX: &str = "LGW_CONFINE_";
/// How long the sentinel may take to listen.
const SENTINEL_READY: Duration = Duration::from_secs(30);
/// The private networks the runs take, one /20 each: Docker picks the containers'
/// addresses from the first /24, the sentinel gives the upper /21 to names.
const SUBNETS: std::ops::RangeInclusive<u8> = 0..=15;
const MAX_BLOCKED: usize = 100;
const MAX_NAMES: usize = 200;

fn progress(message: &str) {
    eprintln!("· {message}");
}

/// The options, checked before anything starts. No secret: the key stays apart.
#[derive(Debug)]
struct Setup {
    image: String,
    /// The gateway as `lgw` reaches it, without `/v1`.
    url: String,
    /// The gateway as the container sees it.
    container_url: String,
    /// The gateway's name and port in the container.
    gateway_name: String,
    gateway_port: u16,
    /// Where the relay connects for the gateway.
    gateway_host: String,
    plain: bool,
    env: Vec<(String, String)>,
    allowed: Vec<Allowed>,
    unavailable: bool,
    command: Vec<String>,
    /// With `--token-file`: where and what to read at the end.
    receipts: Option<ReceiptSetup>,
}

/// The options of the receipts. The token stays apart, like the key.
#[derive(Debug)]
struct ReceiptSetup {
    token_file: PathBuf,
    key_id: String,
    /// The Admin API, without `/admin/v1`.
    admin_url: String,
    /// Plain HTTP towards another host.
    plain: bool,
    require_local: bool,
}

pub fn run(dir: &InstallDir, args: &ConfineArgs, timeout: Duration) -> Report {
    let mut warnings = Vec::new();
    let mut report = match prove(dir, args, timeout, &mut warnings) {
        Ok(report) => report,
        Err(f) => Report::failure(Command::Confine, f),
    };
    report.warnings = warnings;
    report
}

fn prove(
    dir: &InstallDir,
    args: &ConfineArgs,
    timeout: Duration,
    warnings: &mut Vec<Warning>,
) -> Result<Report, Failure> {
    platform()?;
    let setup = setup(dir, args)?;
    let (_, key) = client::key_file(&args.key_file)?;
    let reader = match &setup.receipts {
        Some(r) => {
            let (_, token) = client::private_file(&r.token_file, "--token-file")?;
            Some((Reader::new(&r.admin_url, token, &r.key_id)?, r))
        }
        None => None,
    };
    warnings.extend(plain_http(&setup));
    let env = container_env(&setup, &key)?;
    preflight(&setup.url, &key)?;
    if let Some((reader, _)) = &reader {
        reader.check()?;
    }
    let base = sentinel_base()?;
    image(&setup.image)?;
    image(&base)?;
    sweep();

    let owner = owner();
    let mut run = Run::new()?;
    let (network, subnet) = network(&owner, &run.id)?;
    run.network = Some(network.clone());
    let sentinel_ip = subnet
        .nth(2)
        .ok_or_else(|| Failure::internal("subnet too small"))?;
    let names = Net::parse(&format!("{}/21", subnet.nth(2048).unwrap_or(subnet.base)))
        .ok_or_else(|| Failure::internal("names network"))?;
    progress(&format!(
        "Rete interna {network} ({subnet}), nomi in {names}."
    ));

    let token = random_secret()?;
    let relay_dir = run.dir.join("relay");
    DirBuilder::new()
        .mode(0o711)
        .create(&relay_dir)
        .map_err(Failure::internal)?;
    // The mode of a new directory is cut by the umask: 711 lets the sentinel, root
    // without capabilities on files, reach the socket.
    fs::set_permissions(&relay_dir, Permissions::from_mode(0o711)).map_err(Failure::internal)?;
    let relay = Relay::start(
        &relay_dir.join("relay.sock"),
        token.expose().to_string(),
        Plan {
            gateway: (setup.gateway_host.clone(), setup.gateway_port),
            unavailable: setup.unavailable,
            allowed: setup.allowed.clone(),
        },
    )
    .map_err(|e| Failure::internal(format!("relay socket: {e}")))?;

    let sentinel = start_sentinel(
        &mut run,
        &setup,
        &owner,
        &network,
        sentinel_ip,
        names,
        &base,
        &token,
        &relay_dir,
    )?;
    if let Err(why) = relay.wait_ready(SENTINEL_READY) {
        let logs = docker_out(&["logs", "--tail", "20", &sentinel])
            .map(|o| docker::last_lines(&[o.stdout, o.stderr].concat()))
            .unwrap_or_default();
        return Err(Failure::new(
            Code::ConfineNetworkUnavailable,
            format!("La sentinella della prova non parte: {why}."),
            "La sentinella ha bisogno delle capability NET_ADMIN, NET_RAW e NET_BIND_SERVICE nella sua rete: controlla che Docker le conceda (con Docker rootless o un profilo di sicurezza restrittivo possono mancare).",
        )
        .with_details(json!({ "sentinel": why, "docker": logs })));
    }
    progress("Sentinella pronta.");

    let app = create_app(&run, &setup, &owner, &network, sentinel_ip, &env)?;
    progress(&format!(
        "Avvio di {} in {}.",
        setup.command.join(" "),
        setup.image
    ));
    let started = Instant::now();
    let from = OffsetDateTime::now_utc() - receipts::MARGIN;
    let exit = attach(&app)?;
    let duration = started.elapsed();
    progress(&format!("Il comando è uscito con {exit}."));
    let observed = settle(&relay);
    drop(run);
    drop(relay);

    let mut result = result(&setup, &observed, exit, duration);
    let mut read = None;
    if let Some((reader, r)) = &reader {
        let polling = if r.require_local {
            progress(
                "Lettura delle ricevute dal ledger: con --require-local, fino a che l'elenco resta uguale per un minuto.",
            );
            &REQUIRE_LOCAL
        } else {
            progress("Lettura delle ricevute dal ledger.");
            &POLLING
        };
        read = Some(
            reader
                .settle(from, polling, Instant::now() + timeout)
                .and_then(|settled| settled.ok_or_else(|| not_ready(&r.key_id, timeout))),
        );
    }
    let mut failure = None;
    if let (Some((_, r)), Some(read)) = (&reader, &read) {
        match read {
            Ok(summary) => {
                result["receipts"] = summary.to_json(&r.key_id);
                // With --gateway-unavailable no request reaches the gateway.
                if summary.requests == 0 && !setup.unavailable {
                    if r.require_local {
                        failure = Some(no_receipts(&r.key_id, summary));
                    } else {
                        warnings.push(no_requests(&r.key_id, summary));
                    }
                } else if r.require_local {
                    failure = summary.not_local_failure();
                }
            }
            Err(f) => failure = Some(f.clone()),
        }
    }
    // A way out is the first thing to fix, whatever the receipts say.
    if !observed.blocked.is_empty() {
        failure = Some(escaped(&observed));
    }
    let key_id = setup.receipts.as_ref().map(|r| r.key_id.as_str());
    let text = text(
        &setup,
        &observed,
        exit,
        key_id,
        read.as_ref(),
        failure.as_ref(),
    );
    match failure {
        Some(f) => {
            let mut report = Report::failure(Command::Confine, f);
            report.result = Some(result);
            report.text = text;
            Ok(report)
        }
        None => Ok(Report::success(Command::Confine, false, result, text).with_exit(exit)),
    }
}

/// `client.plain_http` for the gateway, and for an Admin API elsewhere.
fn plain_http(setup: &Setup) -> Vec<Warning> {
    let mut warnings = Vec::new();
    let receipts = setup.receipts.as_ref();
    let same = receipts.is_some_and(|r| r.admin_url == setup.url);
    if setup.plain {
        let what = if same {
            "la chiave e il token dell'Admin API viaggiano"
        } else {
            "la chiave viaggia"
        };
        warnings.push(Warning {
            code: WarningCode::ClientPlainHttp,
            message: format!(
                "{} è http:// verso un altro host: {what} in chiaro.",
                setup.url
            ),
        });
    }
    if let Some(r) = receipts.filter(|r| r.plain && !same) {
        warnings.push(Warning {
            code: WarningCode::ClientPlainHttp,
            message: format!(
                "{} è http:// verso un altro host: il token dell'Admin API viaggia in chiaro.",
                r.admin_url
            ),
        });
    }
    warnings
}

fn not_ready(key_id: &str, timeout: Duration) -> Failure {
    Failure::new(
        Code::ConfineReceiptsNotReady,
        format!(
            "Le ricevute della chiave {key_id} non si sono stabilizzate in {} secondi: il nodo non ha ancora consegnato tutti gli eventi di consumo.",
            timeout.as_secs()
        ),
        "Ripeti la prova con un --timeout più lungo; se si ripete, controlla che il nodo del gateway consegni gli eventi al piano di controllo.",
    )
}

/// With `--require-local`, a proof without receipts proves nothing: most often `--key-id`
/// is another key's.
fn no_receipts(key_id: &str, summary: &Summary) -> Failure {
    Failure::new(
        Code::ConfineNoReceipts,
        format!(
            "Nessuna ricevuta della chiave {key_id} da {}: la prova non può dire dove sono andate le richieste.",
            receipts::rfc3339(summary.from)
        ),
        "Controlla che --key-id sia l'id della chiave di --key-file e che l'applicazione usi quella chiave ({key} in --env). Un'applicazione che non chiede inferenze al gateway non ha bisogno di --require-local.",
    )
}

fn no_requests(key_id: &str, summary: &Summary) -> Warning {
    Warning {
        code: WarningCode::ConfineNoRequests,
        message: format!(
            "Nessuna ricevuta della chiave {key_id} da {}: l'applicazione non ha usato il gateway con quella chiave, o --key-id è di un'altra chiave.",
            receipts::rfc3339(summary.from)
        ),
    }
}

/// Linux on amd64, like `lgw` itself (docs/spec/lgw.md).
fn platform() -> Result<(), Failure> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    if os == "linux" && arch == "x86_64" {
        return Ok(());
    }
    Err(Failure::new(
        Code::OsUnsupported,
        format!("Il sistema è {os} su {arch}: lgw confine gira solo su Linux amd64."),
        "Esegui la prova su Linux amd64, per esempio in un runner Linux di GitHub Actions.",
    ))
}

fn invalid(message: String, remedy: &str) -> Failure {
    Failure::new(Code::UsageInvalid, message, remedy)
}

fn setup(dir: &InstallDir, args: &ConfineArgs) -> Result<Setup, Failure> {
    let raw_url = match &args.url {
        Some(url) => url.clone(),
        None if dir.has_state() => dir.load_state()?.options.public_url,
        None => {
            return Err(Failure::new(
                Code::UsageOptionMissing,
                format!(
                    "Manca --url, e in {} non c'è un'installazione da cui prenderlo.",
                    dir.root().display()
                ),
                "Indica l'URL del gateway con --url.",
            )
            .with_details(json!({ "option": "--url" })));
        }
    };
    // After the options of `docker`, an image that starts with a dash would be one more.
    if args.image.is_empty()
        || args.image.starts_with('-')
        || args.image.contains(char::is_whitespace)
    {
        return Err(invalid(
            format!("--image {} non è il nome di un'immagine.", args.image),
            "Indica un'immagine come node:22 o ghcr.io/org/app:1.2.",
        ));
    }
    let (url, plain) = client::gateway_url(&raw_url)?;
    let parsed = Url::parse(&url).map_err(Failure::internal)?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| Failure::internal("the gateway URL has no port"))?;
    let (gateway_host, alias) = match parsed.host() {
        Some(Host::Domain(name)) if name == "localhost" => (name.to_string(), true),
        Some(Host::Domain(name)) => (name.to_string(), false),
        Some(Host::Ipv4(ip)) => (ip.to_string(), true),
        Some(Host::Ipv6(ip)) => (ip.to_string(), true),
        None => return Err(Failure::internal("the gateway URL has no host")),
    };
    if alias && parsed.scheme() == "https" {
        return Err(invalid(
            format!(
                "{url} è https:// verso un indirizzo: nel container il gateway si chiama {GATEWAY_ALIAS}, e il certificato non varrebbe."
            ),
            "Indica il gateway con il nome del suo certificato, o con http:// se è su questo computer.",
        ));
    }
    let gateway_name = if alias {
        GATEWAY_ALIAS.to_string()
    } else {
        wire::host_name(gateway_host.as_bytes()).ok_or_else(|| {
            invalid(
                format!("Il nome {gateway_host} non si può risolvere nella rete della prova."),
                "Indica il gateway con un nome fatto di lettere, cifre, punti e trattini.",
            )
        })?
    };
    let container_url = if alias {
        let mut inside = parsed.clone();
        inside
            .set_host(Some(GATEWAY_ALIAS))
            .map_err(Failure::internal)?;
        inside.as_str().trim_end_matches('/').to_string()
    } else {
        url.clone()
    };
    if port == 53 {
        return Err(invalid(
            format!("Il gateway {url} è sulla porta 53, che nella rete della prova è il DNS."),
            "Esponi il gateway su un'altra porta.",
        ));
    }

    let mut env = Vec::new();
    for item in &args.env {
        let Some((name, value)) = item.split_once('=') else {
            return Err(invalid(
                format!("--env {} non ha la forma NOME=valore.", name_only(item)),
                "Scrivi ogni variabile come --env NOME=valore.",
            ));
        };
        if !valid_env_name(name) {
            return Err(invalid(
                format!("--env {name}: il nome non è valido."),
                "Usa un nome di lettere, cifre e trattini bassi, che non cominci con una cifra.",
            ));
        }
        if name.starts_with(RESERVED_PREFIX) {
            return Err(invalid(
                format!("--env {name}: i nomi che cominciano con {RESERVED_PREFIX} sono di lgw."),
                "Scegli un altro nome; l'indirizzo del gateway c'è già in LGW_CONFINE_GATEWAY_URL.",
            ));
        }
        if value.contains(['\n', '\r', '\0']) {
            return Err(invalid(
                format!("--env {name}: il valore contiene un a capo."),
                "Passa un valore su una sola riga.",
            ));
        }
        env.push((name.to_string(), value.to_string()));
    }

    let mut allowed: Vec<Allowed> = Vec::new();
    for item in &args.allow {
        let a = allow(item)?;
        if a.name == gateway_name && a.port == port {
            return Err(invalid(
                format!("--allow {item} è il gateway, che è già ammesso."),
                "Togli questa --allow.",
            ));
        }
        if allowed.iter().any(|b| b.name == a.name && b.port == a.port) {
            return Err(invalid(
                format!("--allow {}:{} compare due volte.", a.name, a.port),
                "Lascia una sola --allow per nome e porta.",
            ));
        }
        allowed.push(a);
    }
    let receipts = receipt_setup(args, &url)?;

    Ok(Setup {
        image: args.image.clone(),
        url,
        container_url,
        gateway_name,
        gateway_port: port,
        gateway_host,
        plain,
        env,
        allowed,
        unavailable: args.gateway_unavailable,
        command: args.command.clone(),
        receipts,
    })
}

/// The options of the receipts: each of them needs `--token-file`, which needs `--key-id`.
fn receipt_setup(args: &ConfineArgs, gateway: &str) -> Result<Option<ReceiptSetup>, Failure> {
    let missing = |option: &str, message: String, remedy: &str| {
        Failure::new(Code::UsageOptionMissing, message, remedy)
            .with_details(json!({ "option": option }))
    };
    let Some(token_file) = &args.token_file else {
        let given = [
            ("--key-id", args.key_id.is_some()),
            ("--admin-url", args.admin_url.is_some()),
            ("--require-local", args.require_local),
        ];
        return match given.iter().find(|(_, given)| *given) {
            Some((option, _)) => Err(missing(
                "--token-file",
                format!("{option} riguarda le ricevute, che si leggono solo con --token-file."),
                "Aggiungi --token-file con un token dell'Admin API che legga le ricevute della chiave, o togli l'opzione.",
            )),
            None => Ok(None),
        };
    };
    let Some(key_id) = &args.key_id else {
        return Err(missing(
            "--key-id",
            "Con --token-file serve --key-id, l'id della chiave di --key-file.".into(),
            "Aggiungi --key-id con l'id della chiave (key_…), che l'Admin API dà quando la crea.",
        ));
    };
    let cwd = std::env::current_dir().map_err(Failure::internal)?;
    if inside(token_file, &cwd) {
        return Err(invalid(
            format!(
                "Il file di --token-file è nella cartella corrente, {}, che il container vede in /work: l'applicazione potrebbe leggere il token.",
                cwd.display()
            ),
            "Tieni il token fuori dalla cartella corrente, per esempio in ~/.config/lgw/ o, in CI, in $RUNNER_TEMP.",
        ));
    }
    // Not repeated in the message: it could be the key itself, pasted in the wrong place.
    if !valid_key_id(key_id) {
        return Err(invalid(
            "--key-id non è l'id di una chiave: key_ seguito da lettere e cifre.".into(),
            "Indica l'id della chiave, non il suo segreto: per esempio key_0193f2a8c1d47e6b9a05f3c2d8e1b4a7.",
        ));
    }
    let (admin_url, plain) = match &args.admin_url {
        Some(raw) => client::admin_url(raw)?,
        None => client::admin_url(gateway)?,
    };
    Ok(Some(ReceiptSetup {
        token_file: token_file.clone(),
        key_id: key_id.clone(),
        admin_url,
        plain,
        require_local: args.require_local,
    }))
}

/// Whether `file`, links resolved, is in `dir`: the container sees `dir`. A file that does
/// not exist is not inside; reading it fails later.
fn inside(file: &Path, dir: &Path) -> bool {
    match (fs::canonicalize(file), fs::canonicalize(dir)) {
        (Ok(file), Ok(dir)) => file.starts_with(dir),
        _ => false,
    }
}

/// `key_` and the rest of an id of the Admin API (`Id` in admin.yaml).
fn valid_key_id(id: &str) -> bool {
    id.strip_prefix("key_").is_some_and(|rest| {
        (8..=40).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// The name of an `--env` without its value, which may be a secret.
fn name_only(item: &str) -> String {
    item.chars().take_while(|c| *c != '=').take(64).collect()
}

fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `--allow <name>:<port>[=<host>:<port>]`.
fn allow(item: &str) -> Result<Allowed, Failure> {
    let bad = || {
        invalid(
            format!("--allow {item} non ha la forma nome:porta o nome:porta=host:porta."),
            "Per esempio --allow db:5432, o --allow db:5432=127.0.0.1:5432.",
        )
    };
    let port = |text: &str| text.parse::<u16>().ok().filter(|p| *p != 0);
    let (inside, outside) = match item.split_once('=') {
        Some((inside, outside)) => (inside, Some(outside)),
        None => (item, None),
    };
    let (name, name_port) = inside.rsplit_once(':').ok_or_else(bad)?;
    let name = wire::host_name(name.as_bytes()).ok_or_else(bad)?;
    let name_port = port(name_port).ok_or_else(bad)?;
    if name_port == 53 {
        return Err(invalid(
            format!("--allow {item}: la porta 53 nella rete della prova è il DNS."),
            "Ammetti il servizio su un'altra porta.",
        ));
    }
    let (host, host_port) = match outside {
        Some(outside) => {
            let (host, host_port) = outside.rsplit_once(':').ok_or_else(bad)?;
            let host = host.trim_start_matches('[').trim_end_matches(']');
            if host.is_empty() || host.contains(char::is_whitespace) {
                return Err(bad());
            }
            (host.to_string(), port(host_port).ok_or_else(bad)?)
        }
        None => (name.clone(), name_port),
    };
    Ok(Allowed {
        name,
        port: name_port,
        host,
        host_port,
    })
}

/// `{gateway}` and `{key}` in one pass, so that neither is read inside the other.
fn substitute(value: &str, gateway: &str, key: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("{gateway}") {
            out.push_str(gateway);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{key}") {
            out.push_str(key);
            rest = after;
        } else {
            out.push('{');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// The variables of the container, for its environment file.
fn container_env(setup: &Setup, key: &Secret) -> Result<Secret, Failure> {
    let mut text = format!("LGW_CONFINE_GATEWAY_URL={}\n", setup.container_url);
    for (name, value) in &setup.env {
        let value = substitute(value, &setup.container_url, key.expose());
        if value.contains(['\n', '\r', '\0']) {
            return Err(invalid(
                format!("--env {name}: con la chiave, il valore conterrebbe un a capo."),
                "Controlla il file della chiave: deve contenere solo la chiave.",
            ));
        }
        text.push_str(&format!("{name}={value}\n"));
    }
    Ok(Secret::new(text))
}

/// `GET <url>/v1/models` with the key, from the host, as `lgw client` does.
fn preflight(url: &str, key: &Secret) -> Result<(), Failure> {
    client::fetch_models(url, key).map(|_| ()).map_err(|f| match f.code {
        Code::ClientUnreachable => Failure {
            code: Code::ConfineGatewayUnreachable,
            ..f
        },
        Code::ClientUnauthorized => Failure {
            code: Code::ConfineKeyRefused,
            remedy: "La chiave è sbagliata, revocata o scaduta, oppure è nuova e i nodi non l'hanno ancora: controlla il file di --key-file, o riprova tra qualche secondo.".into(),
            ..f
        },
        _ => f,
    })
}

/// The sentinel's image: the minimal one of third-party.json for a static `lgw`, or the
/// one of `LGW_CONFINE_SENTINEL_BASE`.
fn sentinel_base() -> Result<String, Failure> {
    if let Some(base) = std::env::var(SENTINEL_BASE_ENV)
        .ok()
        .filter(|b| !b.trim().is_empty())
    {
        return Ok(base);
    }
    let pinned = images::sentinel();
    if cfg!(target_env = "musl") {
        return Ok(pinned.reference);
    }
    Err(Failure::new(
        Code::ConfineImageUnavailable,
        "Questo lgw è una build di sviluppo, collegata alla glibc: la sentinella non gira nell'immagine minima delle release.",
        format!(
            "Usa il lgw di una release, oppure indica in {SENTINEL_BASE_ENV} un'immagine con una glibc recente almeno quanto quella dell'host, per esempio ubuntu:26.04."
        ),
    )
    .with_details(json!({ "image": pinned.reference })))
}

/// Present, or pulled.
fn image(reference: &str) -> Result<(), Failure> {
    if docker::image_present(reference)? {
        return Ok(());
    }
    progress(&format!("Scarico {reference}."));
    docker::pull(reference, None).map_err(|f| match f.code {
        Code::RegistryUnauthorized | Code::RegistryUnreachable => Failure::new(
            Code::ConfineImageUnavailable,
            format!("L'immagine {reference} non c'è in locale e non si scarica."),
            "Controlla il nome dell'immagine e l'accesso al suo registro (docker login), poi riprova.",
        )
        .with_details(json!({
            "image": reference,
            "reason": f.details.as_ref().and_then(|d| d["reason"].as_str()).unwrap_or_default(),
        })),
        _ => f,
    })
}

/// Runs a Docker command and returns its output, whatever its exit status.
fn docker_out(args: &[&str]) -> Result<std::process::Output, Failure> {
    let mut c = Process::new("docker");
    c.args(args);
    docker::run(c, None)
}

fn hostname() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .unwrap_or_default()
}

fn owner() -> String {
    format!("{}:{}", hostname(), std::process::id())
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid).is_none_or(|pid| {
        !matches!(
            rustix::process::test_kill_process(pid),
            Err(rustix::io::Errno::SRCH)
        )
    })
}

/// Removes what runs killed on this host left behind: containers, networks and folders
/// whose `lgw` is gone.
fn sweep() {
    let host = hostname();
    let label = format!("{{{{.Name}}}}\t{{{{.Label \"{OWNER_LABEL}\"}}}}");
    if let Ok(out) = docker_out(&[
        "network",
        "ls",
        "--filter",
        &format!("label={OWNER_LABEL}"),
        "--format",
        &label,
    ]) {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some((network, owner)) = line.split_once('\t') else {
                continue;
            };
            let Some((owner_host, pid)) = owner.rsplit_once(':') else {
                continue;
            };
            let Ok(pid) = pid.parse::<i32>() else {
                continue;
            };
            if owner_host != host || alive(pid) {
                continue;
            }
            remove_containers(owner);
            let _ = docker_out(&["network", "rm", network]);
        }
    }
    let uid = rustix::process::getuid().as_raw();
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name
            .strip_prefix("lgw-confine-")
            .and_then(|rest| rest.split('-').next())
            .and_then(|pid| pid.parse::<i32>().ok())
        else {
            continue;
        };
        let mine = entry.metadata().is_ok_and(|m| m.is_dir() && m.uid() == uid);
        if mine && !alive(pid) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn remove_containers(owner: &str) {
    if let Ok(out) = docker_out(&[
        "ps",
        "--all",
        "--quiet",
        "--filter",
        &format!("label={OWNER_LABEL}={owner}"),
    ]) {
        let ids: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if !ids.is_empty() {
            let mut args = vec!["rm", "--force"];
            args.extend(ids.iter().map(String::as_str));
            let _ = docker_out(&args);
        }
    }
}

/// What a run leaves on the host until it ends: its folder, its network, its containers.
struct Run {
    id: String,
    dir: PathBuf,
    network: Option<String>,
    containers: Vec<String>,
}

impl Run {
    fn new() -> Result<Run, Failure> {
        let id = random_secret()?.expose()[..8].to_string();
        let dir = std::env::temp_dir().join(format!("lgw-confine-{}-{id}", std::process::id()));
        DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| Failure::internal(format!("{}: {e}", dir.display())))?;
        Ok(Run {
            id,
            dir,
            network: None,
            containers: Vec::new(),
        })
    }

    /// A file only the person can read, for Docker to read once.
    fn private_file(&self, name: &str, text: &str) -> Result<PathBuf, Failure> {
        let path = self.dir.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(Failure::internal)?;
        file.write_all(text.as_bytes()).map_err(Failure::internal)?;
        Ok(path)
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if !self.containers.is_empty() {
            let mut args = vec!["rm", "--force"];
            args.extend(self.containers.iter().map(String::as_str));
            let _ = docker_out(&args);
        }
        if let Some(network) = &self.network {
            let _ = docker_out(&["network", "rm", network]);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// An internal network with a free private /20, taken from `10.213.0.0/16`.
fn network(owner: &str, id: &str) -> Result<(String, Net), Failure> {
    let name = format!("lgw-confine-{id}");
    let mut last = String::new();
    for i in SUBNETS {
        let subnet = Net {
            base: Ipv4Addr::new(10, 213, i * 16, 0),
            len: 20,
        };
        let out = docker_out(&[
            "network",
            "create",
            "--internal",
            // No address of the host on the bridge: through it, the containers would reach
            // every service of the host that listens on all its addresses.
            "--opt",
            "com.docker.network.bridge.gateway_mode_ipv4=isolated",
            "--subnet",
            &subnet.to_string(),
            "--ip-range",
            &format!("{}/24", subnet.base),
            "--label",
            &format!("{OWNER_LABEL}={owner}"),
            &name,
        ])?;
        if out.status.success() {
            if let Err(reason) = isolated(&name, subnet) {
                let _ = docker_out(&["network", "rm", &name]);
                return Err(Failure::new(
                    Code::ConfineNetworkUnavailable,
                    format!("La rete della prova non è isolata dall'host: {reason}."),
                    "Aggiorna Docker a una versione che conosca l'opzione com.docker.network.bridge.gateway_mode_ipv4=isolated delle reti interne, poi riprova.",
                )
                .with_details(json!({ "network": subnet.to_string(), "reason": reason })));
            }
            return Ok((name, subnet));
        }
        last = docker::last_lines(&out.stderr);
        if !last.to_lowercase().contains("overlap") {
            break;
        }
    }
    Err(Failure::new(
        Code::ConfineNetworkUnavailable,
        "Docker non crea la rete interna della prova.",
        "Se Docker dice che le sottoreti si sovrappongono, togli le reti che non servono più (docker network prune); altrimenti segui la sua risposta.",
    )
    .with_details(json!({ "docker": last })))
}

/// Whether the network has no address of the host, asked to both sides, and refused when
/// either cannot answer: Docker must not have given it a gateway, and the kernel of this
/// host must have no route to its subnet.
fn isolated(name: &str, subnet: Net) -> Result<(), String> {
    let out = docker_out(&[
        "network",
        "inspect",
        "--format",
        "{{json .IPAM.Config}}",
        name,
    ])
    .map_err(|f| f.message)?;
    match gateway_in(&String::from_utf8_lossy(&out.stdout)) {
        Some(false) if out.status.success() => {}
        Some(true) => return Err("Docker le ha dato un gateway, un indirizzo dell'host".into()),
        _ => return Err("Docker non dice se la rete ha un gateway".into()),
    }
    let routes = fs::read_to_string("/proc/net/route")
        .map_err(|e| format!("la tabella di routing dell'host non si legge ({e})"))?;
    if host_route(&routes, subnet) {
        return Err("l'host ha un indirizzo sul bridge della rete".into());
    }
    Ok(())
}

/// Whether the IPAM configuration of `docker network inspect` has a gateway; `None` when
/// it cannot be read.
fn gateway_in(ipam: &str) -> Option<bool> {
    let config: Value = serde_json::from_str(ipam.trim()).ok()?;
    let pools = config.as_array()?;
    Some(
        pools
            .iter()
            .any(|p| p["Gateway"].as_str().is_some_and(|g| !g.is_empty())),
    )
}

/// Whether the routing table of the host (`/proc/net/route`) reaches `subnet` directly:
/// the sign that the bridge of the network has an address of the host. The table prints
/// addresses in the byte order of the host.
fn host_route(table: &str, subnet: Net) -> bool {
    table.lines().skip(1).any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(dst), Some(mask)) = (fields.get(1), fields.get(7)) else {
            return false;
        };
        let (Ok(dst), Ok(mask)) = (u32::from_str_radix(dst, 16), u32::from_str_radix(mask, 16))
        else {
            return false;
        };
        Ipv4Addr::from(dst.to_ne_bytes()) == subnet.base
            && u32::from_be_bytes(mask.to_ne_bytes()).count_ones() == u32::from(subnet.len)
    })
}

/// `type=bind,source=…,target=…`, with the fields quoted as CSV when a path has a comma.
fn mount(source: &Path, target: &str, readonly: bool) -> String {
    let field = |text: String| {
        if text.contains([',', '"']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    };
    let mut spec = format!(
        "type=bind,{},{}",
        field(format!("source={}", source.display())),
        field(format!("target={target}"))
    );
    if readonly {
        spec.push_str(",readonly");
    }
    spec
}

/// The executable the sentinel runs: this one, or a copy readable by everyone when this
/// one is not, because root in the sentinel has no capability on files.
fn sentinel_executable(run: &Run) -> Result<PathBuf, Failure> {
    let exe = std::env::current_exe().map_err(Failure::internal)?;
    let mode = fs::metadata(&exe).map_err(Failure::internal)?.mode();
    if mode & 0o005 == 0o005 {
        return Ok(exe);
    }
    let copy = run.dir.join("lgw");
    fs::copy(&exe, &copy).map_err(Failure::internal)?;
    fs::set_permissions(&copy, Permissions::from_mode(0o755)).map_err(Failure::internal)?;
    Ok(copy)
}

#[allow(clippy::too_many_arguments, reason = "the pieces of one docker run")]
fn start_sentinel(
    run: &mut Run,
    setup: &Setup,
    owner: &str,
    network: &str,
    ip: Ipv4Addr,
    names: Net,
    base: &str,
    token: &Secret,
    relay_dir: &Path,
) -> Result<String, Failure> {
    let exe = sentinel_executable(run)?;
    let env_file =
        run.private_file("sentinel.env", &format!("{TOKEN_ENV}={}\n", token.expose()))?;
    let name = format!("lgw-confine-{}-sentinel", run.id);
    let mut args: Vec<String> = [
        "run",
        "--detach",
        "--name",
        &name,
        "--label",
        &format!("{OWNER_LABEL}={owner}"),
        "--network",
        network,
        "--ip",
        &ip.to_string(),
        "--user",
        "0:0",
        "--cap-drop",
        "ALL",
        "--cap-add",
        "NET_ADMIN",
        "--cap-add",
        "NET_RAW",
        "--cap-add",
        "NET_BIND_SERVICE",
        "--read-only",
        "--security-opt",
        "no-new-privileges",
        "--env-file",
        &env_file.display().to_string(),
        "--mount",
        &mount(&exe, "/lgw", true),
        "--mount",
        &mount(relay_dir, "/run/lgw", false),
        "--entrypoint",
        "/lgw",
        base,
        "sentinel",
        "--socket",
        "/run/lgw/relay.sock",
        "--names",
        &names.to_string(),
        "--address",
        &ip.to_string(),
        "--gateway",
        &format!("{}:{}", setup.gateway_name, setup.gateway_port),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for a in &setup.allowed {
        args.push("--allow".into());
        args.push(format!("{}:{}", a.name, a.port));
    }
    let out = docker_out(&args.iter().map(String::as_str).collect::<Vec<_>>());
    // Docker has read the token: the file goes now, whatever happens next.
    let _ = fs::remove_file(&env_file);
    let out = out?;
    if !out.status.success() {
        return Err(Failure::new(
            Code::ConfineNetworkUnavailable,
            "Docker non avvia la sentinella della prova.",
            "Segui la risposta di Docker nei dettagli.",
        )
        .with_details(json!({ "docker": docker::last_lines(&out.stderr) })));
    }
    run.containers.push(name.clone());
    Ok(name)
}

fn create_app(
    run: &Run,
    setup: &Setup,
    owner: &str,
    network: &str,
    sentinel_ip: Ipv4Addr,
    env: &Secret,
) -> Result<String, Failure> {
    let cwd = std::env::current_dir().map_err(Failure::internal)?;
    let resolv = run.dir.join("resolv.conf");
    fs::write(&resolv, format!("nameserver {sentinel_ip}\n")).map_err(Failure::internal)?;
    fs::set_permissions(&resolv, Permissions::from_mode(0o644)).map_err(Failure::internal)?;
    let env_file = run.private_file("app.env", env.expose())?;
    let mut args: Vec<String> = [
        "create",
        "--rm",
        "--label",
        &format!("{OWNER_LABEL}={owner}"),
        "--network",
        network,
        "--env-file",
        &env_file.display().to_string(),
        "--mount",
        &mount(&cwd, "/work", false),
        "--workdir",
        "/work",
        "--mount",
        &mount(&resolv, "/etc/resolv.conf", true),
        &setup.image,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.extend(setup.command.iter().cloned());
    let out = docker_out(&args.iter().map(String::as_str).collect::<Vec<_>>());
    let _ = fs::remove_file(&env_file);
    let out = out?;
    if !out.status.success() {
        return Err(Failure::new(
            Code::ConfineImageUnavailable,
            format!("Docker non crea il container di {}.", setup.image),
            "Segui la risposta di Docker nei dettagli.",
        )
        .with_details(json!({
            "image": setup.image,
            "docker": docker::last_lines(&out.stderr),
        })));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Runs the application's container to its end, its output on the stderr of `lgw`: the
/// stdout is the report's. The exit code, or 128 plus the signal.
fn attach(id: &str) -> Result<u8, Failure> {
    let stderr = std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map_err(Failure::internal)?;
    let mut c = Process::new("docker");
    c.args(["start", "--attach", id])
        .stdin(Stdio::null())
        .stdout(Stdio::from(stderr));
    let status = docker::spawn(&mut c)?
        .wait()
        .map_err(|e| Failure::internal(format!("docker start: {e}")))?;
    Ok(match (status.code(), status.signal()) {
        (Some(code), _) => u8::try_from(code & 0xff).unwrap_or(u8::MAX),
        (None, Some(signal)) => u8::try_from(128 + signal).unwrap_or(u8::MAX),
        (None, None) => u8::MAX,
    })
}

/// What the sentinel saw, once its last events have arrived: two equal readings a
/// quarter of a second apart, at most three seconds after the end of the command.
fn settle(relay: &Relay) -> Observed {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut last = relay.observed();
    loop {
        thread::sleep(Duration::from_millis(250));
        let now = relay.observed();
        if now == last || Instant::now() >= deadline {
            return now;
        }
        last = now;
    }
}

fn result(setup: &Setup, observed: &Observed, exit: u8, duration: Duration) -> Value {
    let allowed: Vec<Value> = setup
        .allowed
        .iter()
        .enumerate()
        .map(|(i, a)| {
            json!({
                "name": a.name,
                "port": a.port,
                "destination": format!("{}:{}", a.host, a.host_port),
                "connections": observed.allowed_connections.get(i).copied().unwrap_or(0),
            })
        })
        .collect();
    let blocked: Vec<Value> = observed
        .blocked
        .iter()
        .take(MAX_BLOCKED)
        .map(|((name, port, protocol), b)| {
            let mut entry = json!({
                "name": name,
                "port": port,
                "protocol": protocol.as_str(),
                "attempts": b.attempts,
            });
            if let Some(sni) = &b.sni {
                entry["sni"] = sni.clone().into();
            }
            entry
        })
        .collect();
    json!({
        "image": setup.image,
        "command": {
            "exit_code": exit,
            "duration_ms": u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        },
        "gateway": {
            "url": setup.url,
            "container_url": setup.container_url,
            "connections": observed.gateway_connections,
            "unavailable": setup.unavailable,
        },
        "allowed": allowed,
        "blocked": blocked,
        "blocked_omitted": observed.blocked.len().saturating_sub(MAX_BLOCKED),
        "names": observed.names.iter().take(MAX_NAMES).collect::<Vec<_>>(),
        "names_omitted": observed.names.len().saturating_sub(MAX_NAMES),
        "receipts": Value::Null,
    })
}

fn attempts(n: u64) -> String {
    if n == 1 {
        "1 tentativo".into()
    } else {
        format!("{n} tentativi")
    }
}

fn connections(n: u64) -> String {
    if n == 1 {
        "1 connessione".into()
    } else {
        format!("{n} connessioni")
    }
}

fn escaped(observed: &Observed) -> Failure {
    let mut listed: Vec<String> = observed
        .blocked
        .iter()
        .take(3)
        .map(|((name, port, protocol), b)| {
            let udp = if *protocol == relay::Protocol::Udp {
                "/udp"
            } else {
                ""
            };
            format!("{name}:{port}{udp} ({})", attempts(b.attempts))
        })
        .collect();
    if observed.blocked.len() > 3 {
        listed.push(format!(
            "e altre {} destinazioni",
            observed.blocked.len() - 3
        ));
    }
    Failure::new(
        Code::ConfineEscaped,
        format!(
            "L'applicazione ha cercato una strada diversa dal gateway: {}.",
            listed.join(", ")
        ),
        "Trova nel codice o nella configurazione dell'applicazione chi apre quella connessione: di solito un ripiego verso il provider, o un SDK che prende l'URL da un'altra variabile. Se è una dipendenza voluta, ammettila con --allow.",
    )
}

fn text(
    setup: &Setup,
    observed: &Observed,
    exit: u8,
    key_id: Option<&str>,
    read: Option<&Result<Summary, Failure>>,
    failure: Option<&Failure>,
) -> String {
    let mut lines = vec![match failure.map(|f| f.code) {
        None => format!("Prova di confinamento passata: il comando è uscito con {exit}."),
        Some(Code::ConfineEscaped) => format!(
            "Prova di confinamento fallita: l'applicazione ha cercato altre strade (il comando è uscito con {exit})."
        ),
        Some(Code::ConfineNotLocal) => format!(
            "Prova di confinamento fallita: non tutte le richieste risultano rimaste in locale (il comando è uscito con {exit})."
        ),
        Some(Code::ConfineNoReceipts) => format!(
            "Prova di confinamento fallita: nessuna ricevuta prova che le richieste siano rimaste in locale (il comando è uscito con {exit})."
        ),
        Some(_) => format!(
            "Prova di confinamento non conclusa: nessun'altra strada in rete, ma le ricevute non si sono lette (il comando è uscito con {exit})."
        ),
    }];
    if !observed.blocked.is_empty() {
        for ((name, port, protocol), b) in observed.blocked.iter().take(MAX_BLOCKED) {
            let sni = b
                .sni
                .as_ref()
                .map(|s| format!(", SNI {s}"))
                .unwrap_or_default();
            lines.push(format!(
                "  bloccato {name}:{port} {} ({}{sni})",
                protocol.as_str(),
                attempts(b.attempts)
            ));
        }
    }
    let closed = match (setup.unavailable, observed.gateway_connections) {
        (false, _) | (true, 0) => "",
        (true, 1) => ", chiusa",
        (true, _) => ", chiuse",
    };
    lines.push(format!(
        "Gateway {} (nel container {}): {}{closed}.",
        setup.url,
        setup.container_url,
        connections(observed.gateway_connections)
    ));
    for (i, a) in setup.allowed.iter().enumerate() {
        lines.push(format!(
            "Ammessa {}:{} verso {}:{}: {}.",
            a.name,
            a.port,
            a.host,
            a.host_port,
            connections(observed.allowed_connections.get(i).copied().unwrap_or(0))
        ));
    }
    if !observed.names.is_empty() {
        let names: Vec<&str> = observed.names.iter().take(20).map(String::as_str).collect();
        let more = observed.names.len().saturating_sub(20);
        let more = if more > 0 {
            format!(" e altri {more}")
        } else {
            String::new()
        };
        lines.push(format!("Nomi risolti: {}{more}.", names.join(", ")));
    }
    match (key_id, read) {
        (Some(key_id), Some(Ok(summary))) => lines.push(summary.text(key_id)),
        (Some(key_id), Some(Err(f))) => lines.push(format!(
            "Ricevute della chiave {key_id} non lette: {}",
            f.message
        )),
        _ => {}
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn args(line: &str) -> ConfineArgs {
        let words: Vec<&str> = line.split_whitespace().collect();
        let cli = Cli::try_parse_from(["lgw", "confine"].iter().chain(&words)).unwrap();
        match cli.command {
            crate::cli::Cmd::Confine(a) => a,
            _ => unreachable!(),
        }
    }

    fn no_install() -> InstallDir {
        InstallDir::new(Path::new("/nonexistent/lgw-confine-test"))
    }

    fn setup_of(line: &str) -> Result<Setup, Failure> {
        setup(&no_install(), &args(line))
    }

    #[test]
    fn a_gateway_by_name_keeps_its_url_and_an_address_becomes_lgw_gateway() {
        let s =
            setup_of("--image i --key-file k --url https://gw.example.com/v1/ -- true").unwrap();
        assert_eq!(s.url, "https://gw.example.com");
        assert_eq!(s.container_url, "https://gw.example.com");
        assert_eq!(
            (s.gateway_name.as_str(), s.gateway_port),
            ("gw.example.com", 443)
        );
        assert_eq!(s.gateway_host, "gw.example.com");

        let s = setup_of("--image i --key-file k --url http://127.0.0.1:9088 -- true").unwrap();
        assert_eq!(s.container_url, "http://lgw-gateway:9088");
        assert_eq!(
            (s.gateway_name.as_str(), s.gateway_port),
            ("lgw-gateway", 9088)
        );
        assert_eq!(s.gateway_host, "127.0.0.1");

        let s =
            setup_of("--image i --key-file k --url http://localhost:8080/base -- true").unwrap();
        assert_eq!(s.container_url, "http://lgw-gateway:8080/base");
        assert_eq!(s.gateway_host, "localhost");

        let e = setup_of("--image i --key-file k --url https://10.0.0.5 -- true").unwrap_err();
        assert_eq!(e.code, Code::UsageInvalid);
    }

    #[test]
    fn an_image_that_looks_like_an_option_is_refused() {
        let e = setup_of("--image=--privileged --key-file k --url http://h:1 -- true").unwrap_err();
        assert_eq!(e.code, Code::UsageInvalid);
    }

    #[test]
    fn without_url_and_without_an_installation_the_option_is_missing() {
        let e = setup_of("--image i --key-file k -- true").unwrap_err();
        assert_eq!(e.code, Code::UsageOptionMissing);
    }

    #[test]
    fn variables_have_valid_names_and_none_of_lgw() {
        let ok = setup_of(
            "--image i --key-file k --url http://h:1 --env OPENAI_BASE_URL={gateway}/v1 --env _X=a=b -- true",
        )
        .unwrap();
        assert_eq!(
            ok.env,
            [
                ("OPENAI_BASE_URL".to_string(), "{gateway}/v1".to_string()),
                ("_X".to_string(), "a=b".to_string())
            ]
        );
        for bad in ["1X=a", "X-Y=a", "LGW_CONFINE_GATEWAY_URL=x", "NOVALUE"] {
            let e = setup_of(&format!(
                "--image i --key-file k --url http://h:1 --env {bad} -- true"
            ))
            .unwrap_err();
            assert_eq!(e.code, Code::UsageInvalid, "{bad}");
        }
    }

    #[test]
    fn allowed_destinations_name_a_port_and_maybe_another_host() {
        let s = setup_of(
            "--image i --key-file k --url http://h:1 --allow db:5432=127.0.0.1:15432 --allow Cache:6379 -- true",
        )
        .unwrap();
        assert_eq!(
            s.allowed,
            [
                Allowed {
                    name: "db".into(),
                    port: 5432,
                    host: "127.0.0.1".into(),
                    host_port: 15432
                },
                Allowed {
                    name: "cache".into(),
                    port: 6379,
                    host: "cache".into(),
                    host_port: 6379
                }
            ]
        );
        for bad in [
            "db",
            "db:0",
            "db:53",
            "db:5432=",
            "db:5432=h",
            "h:1",
            "a/b:1",
        ] {
            let e = setup_of(&format!(
                "--image i --key-file k --url http://h:1 --allow {bad} -- true"
            ))
            .unwrap_err();
            assert_eq!(e.code, Code::UsageInvalid, "{bad}");
        }
        let e =
            setup_of("--image i --key-file k --url http://h:1 --allow db:1 --allow DB:1 -- true")
                .unwrap_err();
        assert_eq!(e.code, Code::UsageInvalid);
    }

    #[test]
    fn a_route_of_the_host_to_the_subnet_means_the_bridge_has_its_address() {
        let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                     wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
                     br-d7830ccc0267\t00F0D50A\t00000000\t0001\t0\t0\t0\t00F0FFFF\t0\t0\t0\n";
        let at = |third| Net {
            base: Ipv4Addr::new(10, 213, third, 0),
            len: 20,
        };
        assert!(host_route(table, at(240)));
        assert!(!host_route(table, at(0)), "another subnet");
        assert!(!host_route("", at(240)));
    }

    #[test]
    fn a_network_with_a_gateway_is_not_isolated() {
        let plain = r#"[{"Subnet":"10.213.240.0/20","IPRange":"10.213.240.0/24","Gateway":"10.213.240.1"}]"#;
        let isolated = r#"[{"Subnet":"10.213.240.0/20","IPRange":"10.213.240.0/24"}]"#;
        assert_eq!(gateway_in(plain), Some(true));
        assert_eq!(gateway_in(isolated), Some(false));
        assert_eq!(gateway_in("null"), None, "no answer is no isolation");
        assert_eq!(gateway_in(""), None);
    }

    #[test]
    fn placeholders_are_replaced_once() {
        assert_eq!(
            substitute("{gateway}/v1 {key} {other} {", "http://g", "k{gateway}"),
            "http://g/v1 k{gateway} {other} {"
        );
    }

    #[test]
    fn mounts_quote_paths_with_commas() {
        assert_eq!(
            mount(Path::new("/a,b"), "/work", false),
            "type=bind,\"source=/a,b\",target=/work"
        );
        assert_eq!(
            mount(Path::new("/x"), "/lgw", true),
            "type=bind,source=/x,target=/lgw,readonly"
        );
    }

    #[test]
    fn the_report_names_what_was_blocked_and_counts_the_rest() {
        let setup = setup_of(
            "--image node:22 --key-file k --url http://127.0.0.1:9 --allow db:5432 -- true",
        )
        .unwrap();
        let mut observed = Observed {
            allowed_connections: vec![3],
            gateway_connections: 2,
            ..Observed::default()
        };
        for i in 0..105u16 {
            observed.blocked.insert(
                (format!("n{i:03}.example"), 443, relay::Protocol::Tcp),
                relay::Blocked {
                    attempts: 1,
                    sni: None,
                },
            );
        }
        observed.names.insert("lgw-gateway".into());
        let r = result(&setup, &observed, 0, Duration::from_millis(1500));
        assert_eq!(r["blocked"].as_array().unwrap().len(), 100);
        assert_eq!(r["blocked_omitted"], 5);
        assert_eq!(r["allowed"][0]["destination"], "db:5432");
        assert_eq!(r["allowed"][0]["connections"], 3);
        assert_eq!(r["command"]["duration_ms"], 1500);
        assert_eq!(r["receipts"], Value::Null);
        let f = escaped(&observed);
        assert_eq!(f.code, Code::ConfineEscaped);
        assert!(
            f.message.contains("n000.example:443 (1 tentativo)"),
            "{}",
            f.message
        );
        assert!(
            f.message.contains("e altre 102 destinazioni"),
            "{}",
            f.message
        );
    }

    const KEY_ID: &str = "key_0193f2a8c1d47e6b9a05f3c2d8e1b4a7";

    #[test]
    fn receipt_options_need_a_token_and_the_token_a_key_id() {
        let base = "--image i --key-file k --url https://gw.example.com";
        for extra in [
            "--require-local".to_string(),
            format!("--key-id {KEY_ID}"),
            "--admin-url https://cp.example.com".to_string(),
        ] {
            let e = setup_of(&format!("{base} {extra} -- true")).unwrap_err();
            assert_eq!(e.code, Code::UsageOptionMissing, "{extra}");
            assert_eq!(e.details.unwrap()["option"], "--token-file", "{extra}");
        }
        let e = setup_of(&format!("{base} --token-file t -- true")).unwrap_err();
        assert_eq!(e.code, Code::UsageOptionMissing);
        assert_eq!(e.details.unwrap()["option"], "--key-id");

        // A secret pasted in the wrong place does not come back in the output.
        for bad in [
            "lgw_secretvalue0123456789",
            "key_short",
            "key_0123456789-abcdef",
        ] {
            let e = setup_of(&format!("{base} --token-file t --key-id {bad} -- true")).unwrap_err();
            assert_eq!(e.code, Code::UsageInvalid, "{bad}");
            assert!(!e.message.contains(bad) && !e.remedy.contains(bad));
        }

        let s = setup_of(&format!(
            "{base} --token-file t --key-id {KEY_ID} --require-local -- true"
        ))
        .unwrap();
        let r = s.receipts.unwrap();
        assert_eq!(
            (r.admin_url.as_str(), r.plain, r.require_local),
            ("https://gw.example.com", false, true),
            "the Admin API defaults to the gateway's URL"
        );
        let s = setup_of(&format!(
            "{base} --token-file t --key-id {KEY_ID} --admin-url https://cp.example.com/admin/v1 -- true"
        ))
        .unwrap();
        assert_eq!(s.receipts.unwrap().admin_url, "https://cp.example.com");
        assert!(
            setup_of(&format!("{base} -- true"))
                .unwrap()
                .receipts
                .is_none()
        );
    }

    #[test]
    fn a_token_in_the_folder_the_container_sees_is_refused() {
        let root = std::env::temp_dir().join(format!("lgw-confine-inside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let work = root.join("work");
        fs::create_dir_all(work.join("sub")).unwrap();
        fs::write(work.join("sub/token"), "t").unwrap();
        fs::write(root.join("token"), "t").unwrap();
        std::os::unix::fs::symlink(work.join("sub/token"), root.join("link")).unwrap();
        assert!(inside(&work.join("sub/token"), &work));
        assert!(
            inside(&root.join("link"), &work),
            "a link outside to a file inside"
        );
        assert!(!inside(&root.join("token"), &work));
        assert!(!inside(&root.join("missing"), &work));
        // `work2` starts like `work`, and is another folder.
        fs::create_dir_all(root.join("work2")).unwrap();
        fs::write(root.join("work2/token"), "t").unwrap();
        assert!(!inside(&root.join("work2/token"), &work));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plain_http_warns_for_the_key_and_for_the_token() {
        let codes = |line: &str| -> Vec<String> {
            plain_http(&setup_of(line).unwrap())
                .into_iter()
                .map(|w| w.message)
                .collect()
        };
        let one = codes(&format!(
            "--image i --key-file k --url http://gw.lan:8080 --token-file t --key-id {KEY_ID} -- true"
        ));
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one[0].contains("la chiave e il token"), "{one:?}");

        let two = codes(&format!(
            "--image i --key-file k --url http://gw.lan:8080 --token-file t --key-id {KEY_ID} --admin-url http://cp.lan:9173 -- true"
        ));
        assert_eq!(two.len(), 2, "{two:?}");
        assert!(two[1].starts_with("http://cp.lan:9173"), "{two:?}");

        let none = codes(&format!(
            "--image i --key-file k --url http://127.0.0.1:9088 --token-file t --key-id {KEY_ID} -- true"
        ));
        assert!(none.is_empty(), "{none:?}");
    }

    #[test]
    fn the_text_says_why_the_proof_did_not_pass() {
        let setup = setup_of(&format!(
            "--image i --key-file k --url http://127.0.0.1:9 --token-file t --key-id {KEY_ID} --require-local -- true"
        ))
        .unwrap();
        let now = OffsetDateTime::now_utc();
        let summary = Summary::of(now, now, &[json!({"request_id": "req_a", "local": false})]);
        let failure = summary.not_local_failure();
        let read = Ok(summary);
        let t = text(
            &setup,
            &Observed::default(),
            0,
            Some(KEY_ID),
            Some(&read),
            failure.as_ref(),
        );
        assert!(
            t.starts_with("Prova di confinamento fallita: non tutte le richieste"),
            "{t}"
        );
        assert!(t.ends_with("1 richiesta, 1 non locale."), "{t}");

        let not_ready = Err(not_ready(KEY_ID, Duration::from_secs(300)));
        let failure = not_ready.as_ref().err().cloned();
        let t = text(
            &setup,
            &Observed::default(),
            4,
            Some(KEY_ID),
            Some(&not_ready),
            failure.as_ref(),
        );
        assert!(t.starts_with("Prova di confinamento non conclusa"), "{t}");
        assert!(t.contains("uscito con 4"), "{t}");
        assert!(
            t.contains(&format!("Ricevute della chiave {KEY_ID} non lette")),
            "{t}"
        );

        let empty = Summary::of(now, now, &[]);
        let failure = no_receipts(KEY_ID, &empty);
        assert_eq!(failure.code, Code::ConfineNoReceipts);
        assert_eq!(failure.code.exit(), 7);
        let t = text(
            &setup,
            &Observed::default(),
            0,
            Some(KEY_ID),
            Some(&Ok(empty)),
            Some(&failure),
        );
        assert!(
            t.starts_with("Prova di confinamento fallita: nessuna ricevuta"),
            "{t}"
        );
    }
}
