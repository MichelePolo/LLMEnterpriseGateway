//! `lgw install` (ADR-0043, ADR-0044): writes compose and secrets, starts everything and
//! completes the first start through the Admin API.
//!
//! Every step looks first at what is already there, so that a run again resumes a half
//! installation and does nothing on a complete one but start the services that are
//! stopped. The state is written before anything else and after each step that changes
//! it, so that a crash leaves an installation `install` can resume.

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, DirBuilder};
use std::ops::RangeInclusive;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};

use crate::api::{self, Answer};
use crate::caddy;
use crate::check;
use crate::cli::{InstallArgs, Tls};
use crate::dir::{
    Images, InstallDir, Options, Ports, Secret, Slot, Slots, State, private_dir, random_secret,
    write_file, write_new_secret,
};
use crate::docker::{self, Compose};
use crate::host::{self, Probe};
use crate::images;
use crate::outbound::{self, Values};
use crate::plan::Plan;
use crate::reconfigure;
use crate::registry;
use crate::release;
use crate::render;
use crate::report::{Code, Command, Failure, LGW_VERSION, Report, Warning, WarningCode};
use crate::wait;

/// The first internal port `lgw` tries; the next free ones follow. Below the ephemeral
/// range of Linux (32768-60999 by default), where it can stay.
const FIRST_PORT: u16 = 17081;
/// The user of the control plane and the nodes when `lgw` runs as root: the `nonroot`
/// user of their images.
const IMAGE_USER: u32 = 65532;
/// How long Caddy may take to listen once started.
const CADDY_START: Duration = Duration::from_secs(30);

fn say(message: &str) {
    eprintln!("· {message}");
}

pub fn run(dir: &InstallDir, args: &InstallArgs, probe: &dyn Probe, timeout: Duration) -> Report {
    install(dir, args, probe, timeout).unwrap_or_else(|f| Report::failure(Command::Install, f))
}

fn install(
    dir: &InstallDir,
    args: &InstallArgs,
    probe: &dyn Probe,
    timeout: Duration,
) -> Result<Report, Failure> {
    let plan = Plan::from_args(args)?;
    let options = plan.options()?;
    if let Some(url) = &plan.database_url
        && !render::fits_env_file(url.expose())
    {
        return Err(Failure::new(
            Code::UsageInvalid,
            "L'URL del database contiene un apice o un a capo, che compose non può passare.",
            "Codifica il carattere nell'URL (un apice è %27) e riprova.",
        ));
    }
    // Checks first: a failure leaves the host as it was.
    let resuming = recorded(dir, &options, &plan.outbound)?.is_some();
    plan.outbound.use_here();
    if !resuming {
        // A new installation takes the images of this lgw; an existing one keeps its own.
        install_images()?;
    }
    let token = plan.registry_token.clone();
    let registry = move |reference: &str| registry::check_pull(reference, token.as_ref());
    let skip = |_: &str| Ok(String::new());
    let skip_proxy = || Ok(String::new());
    let skip_releases = |_: &Secret| Ok(String::new());
    let items = if resuming {
        // The ports may be taken by the installation itself, the images may be here and
        // the releases are not needed to finish it.
        check::items(dir, &plan, probe, &skip_proxy, &skip, &skip_releases)
            .into_iter()
            .filter(|i| {
                !i.name.starts_with("porta")
                    && !["proxy", "registro", "rilasci"].contains(&i.name.as_str())
            })
            .collect()
    } else {
        check::items(
            dir,
            &plan,
            probe,
            &outbound::check,
            &registry,
            &release::check,
        )
    };
    if let Some(failure) = items.into_iter().find_map(|i| i.outcome.err()) {
        return Err(failure);
    }

    DirBuilder::new()
        .recursive(true)
        .mode(0o750)
        .create(dir.root())
        .map_err(|e| Failure::internal(format!("{}: {e}", dir.root().display())))?;
    let _lock = dir.lock()?;
    let mut run = Run::new(
        dir,
        probe,
        timeout,
        plan.database_url.clone(),
        plan.registry_token.clone(),
    )
    .keeping_releases_token(plan.releases_token.clone())
    .leaving_through(plan.outbound.clone());
    let mut state = match recorded(dir, &options, &plan.outbound)? {
        Some(state) => state,
        None => {
            let state = run.new_state(options, install_images()?, plan.public_ports(), probe)?;
            say(&format!("installazione nuova in {}", dir.root().display()));
            state
        }
    };
    run.install(&mut state, probe)?;

    let result = json!({
        "version": state.version,
        "public_url": state.options.public_url,
        "active_slot": state.active_slot.as_str(),
        "setup_completed": state.setup_completed,
        "secrets_dir": dir.secrets().display().to_string(),
    });
    let text = format!(
        "{}Il gateway risponde su {}.\nI segreti sono in {} (permessi 600): lgw non li mostra.\n",
        if run.changed {
            ""
        } else {
            "Nulla da fare: l'installazione era già completa e avviata.\n"
        },
        state.options.public_url,
        dir.secrets().display()
    );
    let mut report = Report::success(Command::Install, run.changed, result, text);
    if !resuming {
        report.warnings = outbound::warnings(&plan.outbound, probe, &lgw_config::ProcessEnv);
    }
    if state.options.tls == Tls::Off {
        report.warnings.push(Warning {
            code: WarningCode::TlsOff,
            message: "Installazione senza TLS: va bene dietro un proxy che fa il TLS, da dichiarare fra i proxy fidati, o per una prova.".into(),
        });
    }
    Ok(report)
}

pub fn install_images() -> Result<Images, Failure> {
    let [control_plane, gateway] = images::ours().ok_or_else(images::development_build)?;
    let third: HashMap<&str, String> = images::third_party()
        .into_iter()
        .map(|i| (i.name, i.reference))
        .collect();
    Ok(Images {
        control_plane: control_plane.reference,
        gateway: gateway.reference,
        caddy: third["caddy"].clone(),
        postgres: third["postgres"].clone(),
        bifrost: third["bifrost"].clone(),
        valkey: third["valkey"].clone(),
    })
}

/// The installation already in `dir`, if any, after checking that `options` are its own,
/// and the credentials of `outbound` too.
fn recorded(
    dir: &InstallDir,
    options: &Options,
    outbound: &Values,
) -> Result<Option<State>, Failure> {
    if !dir.has_state() {
        return Ok(None);
    }
    let state = dir.load_state()?;
    let mut differ = differing(&state.options, options);
    // Without the files an installation stopped before writing them.
    if differ.is_empty()
        && Values::recorded(dir, &state.options.outbound).is_ok_and(|v| v != *outbound)
    {
        differ.push("--outbound-proxy-auth-file");
    }
    if differ.is_empty() {
        return Ok(Some(state));
    }
    Err(options_differ(dir, &differ))
}

/// `install.options_differ`. When only URL and TLS differ, the remedy is `reconfigure`.
fn options_differ(dir: &InstallDir, differ: &[&str]) -> Failure {
    let remedy = if differ == ["--otel-traces-endpoint"] {
        "Ripeti install con le opzioni registrate. Per cambiare le tracce usa lgw upgrade --to con la versione installata e --otel-traces-endpoint o --no-otel-traces.".to_string()
    } else if differ.iter().all(|o| outbound::OPTIONS.contains(o)) {
        "Ripeti install con le opzioni registrate. Per cambiare proxy o CA usa lgw upgrade --to con la versione installata e --outbound-proxy, --outbound-proxy-auth-file o --outbound-ca; per toglierli, --no-outbound-proxy o --no-outbound-ca.".to_string()
    } else if differ.iter().all(|o| reconfigure::OPTIONS.contains(o)) {
        format!(
            "Per cambiare URL pubblico o TLS usa lgw reconfigure, con un piano da far approvare alla persona; per tenerli, ripeti install con le opzioni registrate in {}.",
            dir.state_file().display()
        )
    } else {
        format!(
            "Ripeti install con le opzioni registrate in {} (non contiene segreti), oppure installa in un'altra cartella.",
            dir.state_file().display()
        )
    };
    Failure::new(
        Code::InstallOptionsDiffer,
        format!(
            "In {} c'è un'installazione fatta con opzioni diverse: {}.",
            dir.root().display(),
            differ.join(", ")
        ),
        remedy,
    )
    .with_details(json!({ "options": differ }))
}

/// The options, by name, whose values differ.
pub fn differing(old: &Options, new: &Options) -> Vec<&'static str> {
    let mut names = Vec::new();
    let mut compare = |same: bool, name| {
        if !same {
            names.push(name);
        }
    };
    compare(old.public_url == new.public_url, "--public-url");
    compare(old.admin_email == new.admin_email, "--admin-email");
    compare(old.tls == new.tls, "--tls");
    compare(old.tls_cert == new.tls_cert, "--tls-cert");
    compare(old.tls_key == new.tls_key, "--tls-key");
    compare(old.acme_email == new.acme_email, "--acme-email");
    compare(
        old.external_database == new.external_database,
        "--database-url-file",
    );
    compare(old.valkey == new.valkey, "--valkey");
    compare(
        old.otel_traces_endpoint == new.otel_traces_endpoint,
        "--otel-traces-endpoint",
    );
    let (old, new) = (&old.outbound, &new.outbound);
    compare(old.proxy == new.proxy, "--outbound-proxy");
    compare(old.auth == new.auth, "--outbound-proxy-auth-file");
    compare(old.ca_sha256 == new.ca_sha256, "--outbound-ca");
    names
}

/// The compose project of a new installation: the name of the directory, when Docker has
/// no project by that name yet.
fn project_name(
    root: &Path,
    taken: &dyn Fn(&str) -> Result<bool, Failure>,
) -> Result<String, Failure> {
    let base: String = root
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let base = base.trim_start_matches(['-', '_']);
    let base = if base.is_empty() { "lgw" } else { base };
    if !taken(base)? {
        return Ok(base.to_string());
    }
    loop {
        let random = random_secret()?;
        let name = format!("{base}-{}", &random.expose()[..6]);
        if !taken(&name)? {
            return Ok(name);
        }
    }
}

/// The first `count` ports from [`FIRST_PORT`] that nobody listens on and that are not in
/// `avoid`, outside the `ephemeral` range when there are enough. The kernel gives the
/// ports of that range to outgoing connections: one of them, say from the pool of the
/// control plane to PostgreSQL, would keep a node from listening on its port, at
/// install or at the switch of an upgrade, for as long as the connection lasts.
fn free_ports(
    listening: &BTreeSet<u16>,
    avoid: &[u16],
    ephemeral: &RangeInclusive<u16>,
    count: usize,
) -> Result<Vec<u16>, Failure> {
    let free = |p: &u16| !listening.contains(p) && !avoid.contains(p);
    let outside: Vec<u16> = (FIRST_PORT..=u16::MAX)
        .filter(|p| free(p) && !ephemeral.contains(p))
        .take(count)
        .collect();
    if outside.len() == count {
        return Ok(outside);
    }
    let any: Vec<u16> = (FIRST_PORT..=u16::MAX).filter(free).take(count).collect();
    if any.len() == count {
        Ok(any)
    } else {
        Err(Failure::internal(format!(
            "no free ports above {FIRST_PORT}"
        )))
    }
}

/// The user of the control plane and of the nodes, and whether `lgw` must give them their
/// directories: as root, the user of the images; otherwise this user, who owns them.
fn container_user() -> (String, bool) {
    let uid = rustix::process::geteuid();
    if uid.is_root() {
        (format!("{IMAGE_USER}:{IMAGE_USER}"), true)
    } else {
        let gid = rustix::process::getegid();
        (format!("{}:{}", uid.as_raw(), gid.as_raw()), false)
    }
}

/// The secrets the files of the installation carry, read from `secrets/` or made there
/// the first time.
pub struct Keys {
    master_key: Secret,
    database_url: Secret,
    bifrost_admin_password: Secret,
    bifrost_setup_token: Secret,
    postgres_password: Option<Secret>,
    valkey_password: Option<Secret>,
    outbound: Values,
}

impl Keys {
    pub fn secrets(&self) -> render::Secrets<'_> {
        render::Secrets {
            master_key: &self.master_key,
            database_url: &self.database_url,
            bifrost_admin_password: &self.bifrost_admin_password,
            bifrost_setup_token: &self.bifrost_setup_token,
            valkey_password: self.valkey_password.as_ref(),
            outbound_auth: self.outbound.auth.as_ref(),
        }
    }
}

/// The steps of `install`, which `upgrade` and `rollback` reuse.
pub struct Run<'a> {
    dir: &'a InstallDir,
    probe: &'a dyn Probe,
    timeout: Duration,
    /// From `--database-url-file`: written once, at the first install.
    database_url: Option<Secret>,
    /// From `--registry-token-file`: kept in `secrets/registry-token`.
    registry_token: Option<Secret>,
    /// From `--releases-token-file` of `install`: kept in `secrets/releases-token`.
    /// `upgrade` keeps its own before the handover, so it never sets this.
    releases_token: Option<Secret>,
    /// The way out given to `install`: its files go to `secrets/`.
    outbound: Option<Values>,
    pub changed: bool,
}

impl<'a> Run<'a> {
    pub fn new(
        dir: &'a InstallDir,
        probe: &'a dyn Probe,
        timeout: Duration,
        database_url: Option<Secret>,
        registry_token: Option<Secret>,
    ) -> Run<'a> {
        Run {
            dir,
            probe,
            timeout,
            database_url,
            registry_token,
            releases_token: None,
            outbound: None,
            changed: false,
        }
    }

    /// The releases token to keep for the upgrades (ADR-0046).
    pub fn keeping_releases_token(mut self, token: Option<Secret>) -> Run<'a> {
        self.releases_token = token;
        self
    }

    fn leaving_through(mut self, outbound: Values) -> Run<'a> {
        self.outbound = Some(outbound);
        self
    }

    fn new_state(
        &mut self,
        options: Options,
        images: Images,
        public: Vec<u16>,
        probe: &dyn Probe,
    ) -> Result<State, Failure> {
        let project = project_name(self.dir.root(), &docker::project_in_use)?;
        let listening = probe
            .listening_ports()
            .map_err(|e| Failure::internal(format!("listening ports: {e}")))?;
        let count = 5 + usize::from(!options.external_database) + usize::from(options.valkey);
        let mut ports =
            free_ports(&listening, &public, &host::ephemeral_ports(), count)?.into_iter();
        let mut next = || ports.next().expect("counted above");
        let state = State {
            version: LGW_VERSION.to_string(),
            project,
            ports: Ports {
                control_plane: next(),
                gateway_a: next(),
                gateway_b: next(),
                bifrost_a: next(),
                bifrost_b: next(),
                postgres: (!options.external_database).then(&mut next),
                valkey: options.valkey.then(&mut next),
                public,
            },
            options,
            active_slot: Slot::A,
            slots: Slots::both(images.node(LGW_VERSION)),
            images,
            previous: None,
            node_stale: false,
            setup_completed: false,
            container_user: container_user().0,
        };
        self.dir.save_state(&state)?;
        self.changed = true;
        Ok(state)
    }

    /// The directories and the secrets of the installation: made the first time, then
    /// read. The read tokens given now replace the ones kept.
    pub fn keys(&mut self, state: &State) -> Result<Keys, Failure> {
        let dir = self.dir;
        self.layout()?;
        if let Some(token) = &self.registry_token {
            self.changed |= write_file(&dir.registry_token(), token.expose(), 0o600)?;
        }
        if let Some(token) = &self.releases_token {
            self.changed |= write_file(&dir.releases_token(), token.expose(), 0o600)?;
        }
        if let Some(outbound) = &self.outbound {
            self.changed |= outbound.save(dir)?;
        }
        let secret = |run: &mut Run, name: &str| -> Result<Secret, Failure> {
            let (secret, new) = dir.ensure_secret(name)?;
            run.changed |= new;
            Ok(secret)
        };
        let master_key = secret(self, "master-key")?;
        let bifrost_admin_password = secret(self, "bifrost-admin-password")?;
        let bifrost_setup_token = secret(self, "bifrost-setup-token")?;
        let postgres_password = match state.options.external_database {
            false => Some(secret(self, "postgres-password")?),
            true => None,
        };
        let valkey_password = match state.options.valkey {
            true => Some(secret(self, "valkey-password")?),
            false => None,
        };
        let database_url = match (&postgres_password, &self.database_url) {
            (Some(pw), _) => render::internal_database_url(state, pw),
            (None, url) => {
                // The URL of the first install stays: an install again changes nothing.
                let file = dir.secret("database-url");
                if let Some(url) = url
                    && !file.exists()
                {
                    write_new_secret(&file, url)
                        .map_err(|e| Failure::internal(format!("{}: {e}", file.display())))?;
                    self.changed = true;
                }
                crate::dir::read_secret_file(&file, "--database-url-file")?
            }
        };
        Ok(Keys {
            master_key,
            database_url,
            bifrost_admin_password,
            bifrost_setup_token,
            postgres_password,
            valkey_password,
            outbound: Values::recorded(dir, &state.options.outbound)?,
        })
    }

    /// Writes the files of the installation but the env files of the nodes, which need the
    /// control plane. Returns whether the Caddyfile or the copies of the certificates
    /// changed: a running Caddy needs a reload to read them.
    pub fn write_files(&mut self, state: &State, keys: &Keys) -> Result<bool, Failure> {
        let dir = self.dir;
        let secrets = keys.secrets();
        // Before the compose that mounts their directory.
        let certificates = caddy::copy_certificates(dir, &state.options)?;
        self.write(&dir.compose_file(), &render::compose(state), 0o640)?;
        let caddy = write_file(
            &dir.root().join("caddy/Caddyfile"),
            &render::caddyfile(state),
            0o644,
        )? || certificates;
        self.changed |= caddy;
        self.write(
            &dir.root().join("bifrost-config.json"),
            &render::bifrost_config(state),
            0o644,
        )?;
        self.write(
            &dir.secret("control-plane.env"),
            &render::control_plane_env(state, &secrets),
            0o600,
        )?;
        self.write(
            &dir.secret("bifrost.env"),
            &render::bifrost_env(state, &secrets),
            0o600,
        )?;
        if !state.options.outbound.is_default() {
            self.write(
                &dir.secret("caddy.env"),
                &render::caddy_env(state, &secrets),
                0o600,
            )?;
        }
        if let Some(pw) = &keys.postgres_password {
            self.write(
                &dir.secret("postgres.env"),
                &render::postgres_env(pw),
                0o600,
            )?;
        }
        if let Some(pw) = &keys.valkey_password {
            // Read by the valkey user of the container; secrets/ keeps others out.
            self.write(&dir.secret("valkey.conf"), &render::valkey_conf(pw), 0o644)?;
        }
        Ok(caddy)
    }

    /// The env files of the two nodes: their tokens, registered once, and the key that
    /// verifies the snapshots. Call it once the control plane is ready and its own.
    pub fn node_files(
        &mut self,
        state: &State,
        keys: &Keys,
        admin: &Secret,
    ) -> Result<(), Failure> {
        let signing_key = self.signing_key(state.ports.control_plane, admin)?;
        for slot in [Slot::A, Slot::B] {
            let token = self.node_token(state, slot, admin)?;
            let env = render::gateway_env(state, slot, &token, &signing_key, &keys.secrets());
            self.write(
                &self.dir.secret(&format!("gateway-{}.env", slot.as_str())),
                &env,
                0o600,
            )?;
        }
        Ok(())
    }

    /// This `lgw` in `bin/`, and `bin/lgw` pointing to the one of the installation's
    /// version: the `lgw` to manage it with.
    pub fn binaries(&mut self, state: &State) -> Result<(), Failure> {
        let bin = self.dir.bin();
        let fail = |p: &Path, e: std::io::Error| Failure::internal(format!("{}: {e}", p.display()));
        DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&bin)
            .map_err(|e| fail(&bin, e))?;
        let own = self.dir.binary(LGW_VERSION);
        if !own.is_file() {
            let exe = std::env::current_exe().map_err(|e| fail(Path::new("lgw"), e))?;
            let partial = bin.join(format!(".lgw-{LGW_VERSION}.partial"));
            fs::copy(&exe, &partial).map_err(|e| fail(&partial, e))?;
            fs::set_permissions(&partial, fs::Permissions::from_mode(0o755))
                .map_err(|e| fail(&partial, e))?;
            fs::rename(&partial, &own).map_err(|e| fail(&own, e))?;
            self.changed = true;
        }
        self.changed |= self.dir.point_lgw(&state.version)?;
        Ok(())
    }

    /// Brings `names` to the compose file: compose recreates the running ones whose
    /// definition changed, and leaves the others; the stopped ones start once their ports
    /// are free.
    pub fn refresh(
        &mut self,
        state: &State,
        compose: &Compose,
        running: &mut BTreeSet<String>,
        names: &[&str],
    ) -> Result<(), Failure> {
        let up: Vec<&str> = names
            .iter()
            .copied()
            .filter(|n| running.contains(*n))
            .collect();
        if !up.is_empty() {
            compose.up(&up)?;
        }
        self.start(state, compose, running, names)?;
        Ok(())
    }

    /// The services of the compose that are not stopped.
    pub fn running(&self, compose: &Compose) -> Result<BTreeSet<String>, Failure> {
        Ok(compose
            .ps()?
            .into_iter()
            .filter(|c| c.status() != "stopped")
            .map(|c| c.service)
            .collect())
    }

    /// Waits for the control plane, then checks that its port is its own: from here
    /// tokens go to it.
    pub fn control_plane_ready(&self, state: &State, command: &str) -> Result<(), Failure> {
        let cp = state.ports.control_plane;
        if !wait::until(self.timeout, || wait::http_ok(cp, "/healthz")) {
            return Err(Failure::new(
                Code::ControlPlaneNotReady,
                format!(
                    "Il piano di controllo non è pronto dopo {} secondi.",
                    self.timeout.as_secs()
                ),
                format!("Guarda il log con lgw logs control-plane, correggi e ripeti {command}."),
            ));
        }
        crate::host::control_plane_owned(cp, state.container_uid()?)
    }

    fn install(&mut self, state: &mut State, probe: &dyn Probe) -> Result<(), Failure> {
        let dir = self.dir;
        let keys = self.keys(state)?;
        self.binaries(state)?;
        self.write_files(state, &keys)?;
        self.pull_images(state)?;
        let project = state.project.clone();
        let compose = Compose::new(dir, &project);
        let mut running = self.running(&compose)?;

        self.database(state, &compose, &mut running)?;
        if self.start(state, &compose, &mut running, &["control-plane"])? {
            say("piano di controllo avviato");
        }
        self.control_plane_ready(state, "lgw install")?;
        self.setup(state)?;
        let admin = dir.read_admin_token()?;
        self.settings(state, &admin)?;
        self.node_files(state, &keys, &admin)?;

        if let Some(port) = state.ports.valkey {
            self.start(state, &compose, &mut running, &["valkey"])?;
            if !wait::until(self.timeout, || wait::tcp_open("127.0.0.1", port)) {
                return Err(Failure::internal("valkey does not accept connections"));
            }
        }
        let slot = state.active_slot;
        let node = [render::bifrost_service(slot), render::gateway_service(slot)];
        if self.start(state, &compose, &mut running, &node)? {
            say(&format!("nodo avviato nello slot {}", slot.as_str()));
        }
        let gw = state.ports.gateway(slot);
        if !wait::until(self.timeout, || wait::http_ok(gw, "/readyz")) {
            return Err(Failure::new(
                Code::NodeNotReady,
                format!(
                    "Il nodo dello slot {} non è pronto dopo {} secondi.",
                    slot.as_str(),
                    self.timeout.as_secs()
                ),
                format!(
                    "Guarda il log con lgw logs gateway-{}, correggi e ripeti lgw install.",
                    slot.as_str()
                ),
            )
            .with_details(json!({ "slot": slot.as_str() })));
        }
        self.caddy(state, &compose, &mut running, probe)
    }

    fn write(&mut self, path: &Path, text: &str, mode: u32) -> Result<(), Failure> {
        self.changed |= write_file(path, text, mode)?;
        Ok(())
    }

    /// The directories of the installation. As root, those the containers write go to
    /// the user of the images.
    fn layout(&mut self) -> Result<(), Failure> {
        let dir = self.dir;
        let fail = |p: &Path, e: std::io::Error| Failure::internal(format!("{}: {e}", p.display()));
        private_dir(&dir.secrets()).map_err(|e| fail(&dir.secrets(), e))?;
        private_dir(&dir.backups()).map_err(|e| fail(&dir.backups(), e))?;
        let caddy = dir.root().join("caddy");
        DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(&caddy)
            .map_err(|e| fail(&caddy, e))?;
        let (_, give) = container_user();
        for path in [dir.run(), dir.node_data(Slot::A), dir.node_data(Slot::B)] {
            private_dir(&path).map_err(|e| fail(&path, e))?;
            if give {
                let (uid, gid) = (
                    rustix::process::Uid::from_raw(IMAGE_USER),
                    rustix::process::Gid::from_raw(IMAGE_USER),
                );
                rustix::fs::chown(&path, Some(uid), Some(gid))
                    .map_err(|e| Failure::internal(format!("chown {}: {e}", path.display())))?;
            }
        }
        Ok(())
    }

    pub fn pull_images(&mut self, state: &State) -> Result<(), Failure> {
        let i = &state.images;
        let (a, b) = (&state.slots.a, &state.slots.b);
        let mut wanted = vec![
            (&i.control_plane, true),
            (&a.gateway, true),
            (&b.gateway, true),
            (&i.caddy, false),
            (&a.bifrost, false),
            (&b.bifrost, false),
        ];
        if !state.options.external_database {
            wanted.push((&i.postgres, false));
        }
        if state.options.valkey {
            wanted.push((&i.valkey, false));
        }
        let mut seen = BTreeSet::new();
        wanted.retain(|(reference, _)| seen.insert(reference.as_str()));
        let config = self.dir.secret("docker");
        let mut logged_in = false;
        for (reference, ours) in wanted {
            if docker::image_present(reference)? {
                continue;
            }
            if ours
                && !logged_in
                && let Some(token) = &self.registry_token
            {
                let host = registry::Reference::parse(reference)
                    .map(|r| r.host)
                    .unwrap_or_default();
                private_dir(&config)
                    .map_err(|e| Failure::internal(format!("{}: {e}", config.display())))?;
                docker::login(&host, token, &config)?;
                logged_in = true;
            }
            say(&format!("scarico {reference}"));
            let with = (ours && config.join("config.json").is_file()).then_some(config.as_path());
            docker::pull(reference, with)?;
            self.changed = true;
        }
        Ok(())
    }

    /// Starts the services of `names` that are not up, once their ports are free; true if
    /// it started some.
    pub fn start(
        &mut self,
        state: &State,
        compose: &Compose,
        running: &mut BTreeSet<String>,
        names: &[&str],
    ) -> Result<bool, Failure> {
        let missing: Vec<&str> = names
            .iter()
            .copied()
            .filter(|n| !running.contains(*n))
            .collect();
        if missing.is_empty() {
            return Ok(false);
        }
        crate::services::ports_free(state, self.probe, &missing, "lgw install")?;
        compose.up(&missing)?;
        running.extend(missing.iter().map(|n| n.to_string()));
        self.changed = true;
        Ok(true)
    }

    pub fn database(
        &mut self,
        state: &State,
        compose: &Compose,
        running: &mut BTreeSet<String>,
    ) -> Result<(), Failure> {
        if state.options.external_database {
            let url = crate::dir::read_secret_file(
                &self.dir.secret("database-url"),
                "--database-url-file",
            )?;
            let parsed = url::Url::parse(url.expose()).ok();
            let host = parsed
                .as_ref()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default();
            let port = parsed.as_ref().and_then(url::Url::port).unwrap_or(5432);
            if !wait::tcp_open(&host, port) {
                return Err(Failure::new(
                    Code::DatabaseUnreachable,
                    format!("Il database esterno su {host}:{port} non risponde."),
                    "Controlla l'URL nel file di --database-url-file e che il database accetti connessioni da questo host.",
                )
                .with_details(json!({ "host": host, "port": port })));
            }
            return Ok(());
        }
        if self.start(state, compose, running, &["postgres"])? {
            say("PostgreSQL avviato");
        }
        // Over TCP: while the image initializes the database, a first server listens only
        // on the socket, then stops.
        let ready = || {
            compose.exec_ok(
                "postgres",
                &[
                    "pg_isready",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "gateway",
                    "-d",
                    "gateway",
                ],
            )
        };
        if wait::until(self.timeout, ready) {
            Ok(())
        } else {
            Err(Failure::new(
                Code::DatabaseNotReady,
                format!(
                    "PostgreSQL non è pronto dopo {} secondi.",
                    self.timeout.as_secs()
                ),
                "Guarda il log con lgw logs postgres, poi ripeti lgw install.",
            ))
        }
    }

    /// The first start: the administrator from `--admin-email`, its token in
    /// `secrets/admin-token`.
    fn setup(&mut self, state: &mut State) -> Result<(), Failure> {
        let dir = self.dir;
        if state.setup_completed {
            return Ok(());
        }
        if dir.read_admin_token().is_err() {
            let cp = state.ports.control_plane;
            let status = api::call(cp, &Method::GET, "/setup", None, None, &[])?;
            let required = status.body.as_ref().and_then(|b| b["required"].as_bool());
            if required != Some(true) {
                return Err(done_elsewhere());
            }
            let file = dir.run().join("setup-token");
            if !wait::until(self.timeout, || file.is_file()) {
                return Err(Failure::internal(format!(
                    "{} was not written",
                    file.display()
                )));
            }
            let token = crate::dir::read_secret_file(&file, "GATEWAY_SETUP_TOKEN_FILE")?;
            let body = json!({ "administrator": { "email": state.options.admin_email } });
            let answer = api::call(cp, &Method::POST, "/setup", Some(&body), Some(&token), &[])?;
            match answer.status {
                201 => {}
                409 => return Err(done_elsewhere()),
                _ => return Err(refused(answer)),
            }
            let secret = answer
                .body
                .as_ref()
                .and_then(|b| b.pointer("/access_token/secret"))
                .and_then(Value::as_str)
                .ok_or_else(|| Failure::internal("the setup answer has no access token"))?;
            write_new_secret(&dir.admin_token(), &Secret::new(secret.to_string()))
                .map_err(|e| Failure::internal(format!("{}: {e}", dir.admin_token().display())))?;
            let _ = fs::remove_file(&file);
            say(&format!(
                "primo avvio completato: amministratore {}",
                state.options.admin_email
            ));
        }
        state.setup_completed = true;
        dir.save_state(state)?;
        self.changed = true;
        Ok(())
    }

    /// The installation settings an installation needs (see [`settings_to_write`]).
    fn settings(&mut self, state: &State, admin: &Secret) -> Result<(), Failure> {
        let cp = state.ports.control_plane;
        let read = api::call(
            cp,
            &Method::GET,
            "/installation/settings",
            None,
            Some(admin),
            &[],
        )?;
        if read.status != 200 {
            return Err(refused(read));
        }
        let current = read.body.clone().unwrap_or_else(|| json!({}));
        let Some(settings) = settings_to_write(&current, &state.options.public_url) else {
            return Ok(());
        };
        let etag = read.etag.unwrap_or_default();
        let headers = [
            ("If-Match", etag.as_str()),
            ("x-gateway-change-reason", "lgw install"),
        ];
        let write = api::call(
            cp,
            &Method::PUT,
            "/installation/settings",
            Some(&settings),
            Some(admin),
            &headers,
        )?;
        if write.status != 200 {
            return Err(refused(write));
        }
        self.changed = true;
        Ok(())
    }

    fn signing_key(&self, cp: u16, admin: &Secret) -> Result<String, Failure> {
        let answer = api::call(
            cp,
            &Method::GET,
            "/installation/snapshot-signing-key",
            None,
            Some(admin),
            &[],
        )?;
        if answer.status != 200 {
            return Err(refused(answer));
        }
        answer
            .body
            .as_ref()
            .and_then(|b| b["public_key"].as_str())
            .map(str::to_string)
            .ok_or_else(|| Failure::internal("the signing key answer has no public_key"))
    }

    /// The token of the node of `slot`: registered once, kept in `secrets/`.
    fn node_token(&mut self, state: &State, slot: Slot, admin: &Secret) -> Result<Secret, Failure> {
        let file = self.dir.secret(&format!("node-token-{}", slot.as_str()));
        if let Ok(token) = crate::dir::read_secret_file(&file, "node-token") {
            return Ok(token);
        }
        let name = render::gateway_service(slot);
        // The same key on a run again returns the first token, if that run was cut off
        // before saving it.
        let key = format!("lgw-install-{}-{name}", state.project);
        let answer = api::call(
            state.ports.control_plane,
            &Method::POST,
            "/installation/nodes",
            Some(&json!({ "name": name })),
            Some(admin),
            &[("Idempotency-Key", key.as_str())],
        )?;
        if answer.status != 201 {
            return Err(refused(answer));
        }
        let token = answer
            .body
            .as_ref()
            .and_then(|b| b["token"].as_str())
            .ok_or_else(|| Failure::internal("the node answer has no token"))?;
        let token = Secret::new(token.to_string());
        write_new_secret(&file, &token)
            .map_err(|e| Failure::internal(format!("{}: {e}", file.display())))?;
        self.changed = true;
        Ok(token)
    }

    pub fn caddy(
        &mut self,
        state: &State,
        compose: &Compose,
        running: &mut BTreeSet<String>,
        probe: &dyn Probe,
    ) -> Result<(), Failure> {
        if self.start(state, compose, running, &["caddy"])? {
            say("Caddy avviato");
        }
        let ports = state.ports.public.clone();
        let listening = || {
            probe
                .listening_ports()
                .is_ok_and(|l| ports.iter().all(|p| l.contains(p)))
        };
        let up = || {
            compose.ps().is_ok_and(|cs| {
                cs.iter()
                    .any(|c| c.service == "caddy" && c.status() == "running")
            })
        };
        if wait::until(CADDY_START, || listening() && up()) {
            return Ok(());
        }
        if state.options.tls == Tls::Files {
            return Err(Failure::new(
                Code::TlsFilesInvalid,
                "Caddy non parte con il certificato e la chiave indicati.",
                "Controlla che certificato e chiave combacino e non siano scaduti (lgw logs caddy), poi ripeti lgw install.",
            ));
        }
        Err(Failure::internal("Caddy did not start: see lgw logs caddy"))
    }
}

/// The installation settings to write, if any, so that the installation works behind
/// its Caddy:
///
/// - Caddy, on 127.0.0.1, among the trusted proxies (ADR-0040): without it every client
///   would look like 127.0.0.1. Put back if missing.
/// - The public URL as the address of the gateway (ADR-0033), only when there is none: a
///   value set from the console, say for a load balancer in front, stays.
fn settings_to_write(current: &Value, public_url: &str) -> Option<Value> {
    let mut settings = current.clone();
    let mut change = false;
    if settings["gateway_url"].as_str().is_none_or(str::is_empty) {
        settings["gateway_url"] = json!(public_url);
        change = true;
    }
    let caddy = "127.0.0.1/32";
    let mut proxies = settings["trusted_proxies"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !proxies.iter().any(|p| p == caddy) {
        proxies.push(json!(caddy));
        settings["trusted_proxies"] = Value::Array(proxies);
        change = true;
    }
    change.then_some(settings)
}

fn done_elsewhere() -> Failure {
    Failure::new(
        Code::SetupDoneElsewhere,
        "Il primo avvio risulta già completato, ma lgw non ha il token di amministrazione.",
        "Se il database viene da un'altra installazione, installa con un database nuovo; altrimenti chiedi un token a chi ha fatto il primo avvio.",
    )
}

/// An answer of the Admin API that `install` did not expect.
fn refused(answer: Answer) -> Failure {
    refused_during(answer, "lgw install")
}

/// An answer of the Admin API that `command` did not expect: `api.unavailable` for a
/// `5xx`, `api.request_refused` otherwise, with the problem and without secrets.
pub fn refused_during(answer: Answer, command: &str) -> Failure {
    let mut problem = answer.body.unwrap_or(Value::Null);
    api::hide_secrets(&mut problem);
    let code = if answer.status >= 500 {
        Code::ApiUnavailable
    } else {
        Code::ApiRequestRefused
    };
    Failure::new(
        code,
        format!(
            "L'Admin API ha risposto {} durante {command}.",
            answer.status
        ),
        format!("Guarda il log con lgw logs control-plane, poi ripeti {command}."),
    )
    .with_details(json!({ "status": answer.status, "problem": problem }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dir::sample_state;

    #[test]
    fn ports_skip_the_taken_ones_those_of_caddy_and_the_ephemeral_range() {
        let linux = 32768..=60999;
        let listening = BTreeSet::from([17081, 17083]);
        assert_eq!(
            free_ports(&listening, &[17082], &linux, 3).unwrap(),
            [17084, 17085, 17086]
        );
        // The ports an outgoing connection may take are left out while others are free.
        let from_17084 = 17084..=60999;
        assert_eq!(
            free_ports(&listening, &[17082], &from_17084, 2).unwrap(),
            [61000, 61001]
        );
        // A range over everything: free ports anyway, as before.
        let all = 1024..=65535;
        assert_eq!(
            free_ports(&listening, &[17082], &all, 2).unwrap(),
            [17084, 17085]
        );
        let everything: BTreeSet<u16> = (FIRST_PORT..=u16::MAX).collect();
        assert_eq!(
            free_ports(&everything, &[], &linux, 1).unwrap_err().code,
            Code::InternalError
        );
    }

    #[test]
    fn the_project_is_named_after_the_directory_unless_docker_has_it() {
        let free = |_: &str| Ok(false);
        assert_eq!(project_name(Path::new("/opt/lgw"), &free).unwrap(), "lgw");
        assert_eq!(
            project_name(Path::new("/srv/My Gateway.1"), &free).unwrap(),
            "mygateway1"
        );
        assert_eq!(project_name(Path::new("/srv/__"), &free).unwrap(), "lgw");
        let lgw_taken = |name: &str| Ok(name == "lgw");
        let name = project_name(Path::new("/opt/lgw"), &lgw_taken).unwrap();
        assert!(name.starts_with("lgw-") && name.len() == 10, "{name}");
    }

    #[test]
    fn install_renders_trace_metadata_only_in_both_slots_and_preserves_the_base() {
        use crate::testing::{Listening, Reply, serve};
        let root = std::env::temp_dir().join(format!("lgw-traces-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = InstallDir::new(&root);
        let host = Listening(BTreeSet::new());
        let (port, _requests) = serve(vec![
            Reply::json(200, r#"{"public_key":"key"}"#),
            Reply::json(201, r#"{"token":"node-a"}"#),
            Reply::json(201, r#"{"token":"node-b"}"#),
            Reply::json(200, r#"{"public_key":"key"}"#),
            Reply::json(200, r#"{"public_key":"key"}"#),
            Reply::json(200, r#"{"public_key":"key"}"#),
        ]);
        let mut state = sample_state(port);
        let base = include_str!("../../../deploy/local/bifrost-config.json");
        let endpoint = "https://collector.example.test:4318/v1/traces";
        let config = root.join("bifrost-config.json");
        let write = |state: &State| {
            let mut run = Run::new(&dir, &host, Duration::ZERO, None, None);
            let keys = run.keys(state).unwrap();
            run.write_files(state, &keys).unwrap();
            run.node_files(state, &keys, &Secret::new("admin".into()))
                .unwrap();
            run.changed
        };
        assert!(write(&state));
        assert_eq!(fs::read_to_string(&config).unwrap(), base);
        let old = state.options.clone();
        state.options.otel_traces_endpoint = Some(endpoint.to_owned().try_into().unwrap());
        dir.save_state(&state).unwrap();
        assert_eq!(differing(&old, &state.options), ["--otel-traces-endpoint"]);
        assert_eq!(
            recorded(&dir, &old, &Values::default()).unwrap_err().code,
            Code::InstallOptionsDiffer
        );
        let recorded = recorded(&dir, &state.options, &Values::default())
            .unwrap()
            .unwrap();
        assert!(write(&recorded));
        assert!(!write(&recorded), "identical state rewrites nothing");
        let mut cfg: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        let plugins = cfg.as_object_mut().unwrap().remove("plugins").unwrap();
        assert_eq!(cfg, serde_json::from_str::<Value>(base).unwrap());
        assert_eq!(cfg["client"]["allow_direct_keys"], true);
        assert_eq!(cfg["client"]["enable_logging"], false);
        assert_eq!(cfg["client"]["disable_content_logging"], true);
        assert_eq!(cfg["auth_config"]["is_enabled"], true);
        assert_eq!(cfg["logs_store"]["enabled"], false);
        for provider in cfg["providers"].as_object().unwrap().values() {
            assert_eq!(provider["keys"], json!([]));
        }
        assert_eq!(plugins.as_array().unwrap().len(), 1);
        assert_eq!(plugins[0]["name"], "otel");
        assert_eq!(plugins[0]["enabled"], true);
        let profile = &plugins[0]["config"];
        assert_eq!(profile["collector_url"], endpoint);
        assert_eq!(profile["protocol"], "http");
        assert_eq!(profile["insecure"], false);
        assert_eq!(profile["traces_enabled"], true);
        assert_eq!(profile["metrics_enabled"], false);
        assert_eq!(profile["disable_content_logging"], true);
        assert_eq!(profile["export_raw_payloads"], false);
        assert_eq!(profile["request_headers"], json!([]));
        assert!(
            profile["excluded_attributes"]
                .as_array()
                .unwrap()
                .contains(&json!("gen_ai.error"))
        );
        for name in ["headers", "trace_headers", "metrics_headers"] {
            assert!(profile.get(name).is_none());
        }
        for slot in ["a", "b"] {
            let file = dir.secret(&format!("gateway-{slot}.env"));
            let env = fs::read_to_string(&file).unwrap();
            assert_eq!(env.matches("OTEL_").count(), 1);
            assert!(env.contains(&format!(
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT='{endpoint}'\n"
            )));
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        for file in [
            dir.compose_file(),
            dir.secret("control-plane.env"),
            dir.secret("bifrost.env"),
        ] {
            assert!(!fs::read_to_string(file).unwrap().contains(endpoint));
        }
        state.options = old;
        assert!(write(&state));
        assert_eq!(fs::read_to_string(config).unwrap(), base);
        for slot in ["a", "b"] {
            let env = fs::read_to_string(dir.secret(&format!("gateway-{slot}.env"))).unwrap();
            assert!(!env.contains("OTEL_"));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn differing_options_are_named() {
        let old = sample_state(47081).options;
        let mut new = old.clone();
        assert!(differing(&old, &new).is_empty());
        new.public_url = "http://127.0.0.1:47090".into();
        new.valkey = true;
        new.external_database = true;
        assert_eq!(
            differing(&old, &new),
            ["--public-url", "--database-url-file", "--valkey"]
        );
    }

    #[test]
    fn only_another_url_or_tls_points_to_reconfigure() {
        let dir = InstallDir::new(Path::new("/opt/lgw"));
        let f = options_differ(&dir, &["--public-url", "--tls", "--tls-cert"]);
        assert_eq!(f.code, Code::InstallOptionsDiffer);
        assert!(f.remedy.contains("lgw reconfigure"), "{}", f.remedy);
        let f = options_differ(&dir, &["--public-url", "--valkey"]);
        assert!(!f.remedy.contains("reconfigure"), "{}", f.remedy);
    }

    #[test]
    fn settings_add_what_is_missing_and_keep_what_someone_chose() {
        let url = "https://gw.example.com";
        let fresh = json!({"trusted_proxies": [], "ledger_retention_months": 13});
        assert_eq!(
            settings_to_write(&fresh, url).unwrap(),
            json!({"trusted_proxies": ["127.0.0.1/32"], "ledger_retention_months": 13, "gateway_url": url})
        );
        let chosen =
            json!({"gateway_url": "https://lb.example.com/llm", "trusted_proxies": ["10.0.0.0/8"]});
        assert_eq!(
            settings_to_write(&chosen, url).unwrap(),
            json!({"gateway_url": "https://lb.example.com/llm", "trusted_proxies": ["10.0.0.0/8", "127.0.0.1/32"]})
        );
        let done = json!({"gateway_url": url, "trusted_proxies": ["127.0.0.1/32"]});
        assert_eq!(settings_to_write(&done, url), None);
        let null = json!({"gateway_url": null, "trusted_proxies": ["127.0.0.1/32"]});
        assert_eq!(settings_to_write(&null, url).unwrap()["gateway_url"], url);
    }

    #[test]
    fn an_unexpected_answer_names_its_status_without_secrets() {
        let f = refused(Answer {
            status: 422,
            etag: None,
            body: Some(json!({"title": "invalid"})),
        });
        assert_eq!(f.code, Code::ApiRequestRefused);
        assert_eq!(f.details.unwrap()["status"], 422);
        let f = refused(Answer {
            status: 503,
            etag: None,
            body: None,
        });
        assert_eq!(f.code, Code::ApiUnavailable);
    }
}
