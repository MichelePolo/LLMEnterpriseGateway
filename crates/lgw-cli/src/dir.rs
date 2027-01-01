//! The installation directory (ADR-0044): `state.json`, `secrets/` and what `lgw` writes
//! there. Secrets live only in files with mode 600 and in [`Secret`], which never prints
//! its value.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cli::Tls;
use crate::outbound::Outbound;
use crate::plan::TraceEndpoint;
use crate::report::{Code, Failure};

/// A secret value. `Debug` hides it, and there is no `Display`: it reaches a request or a
/// file only through [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Secret {
        Secret(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// What `lgw` remembers of an installation. Written only by `lgw`; fields unknown to an
/// older `lgw` are ignored, so a newer one can add them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// The version installed: the one of the `lgw` that installed or upgraded it.
    pub version: String,
    /// The compose project: containers, volumes and network are named after it.
    pub project: String,
    pub options: Options,
    pub ports: Ports,
    pub active_slot: Slot,
    /// The images of `version`: on an existing installation every command uses these,
    /// whatever `lgw` runs it.
    pub images: Images,
    /// The node each slot runs, or ran last: during an upgrade the two differ.
    pub slots: Slots,
    /// Where `rollback` goes back to: the version before the last upgrade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    /// A restored database, a changed trace destination or proxy requires a new node,
    /// even if the installed version is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub node_stale: bool,
    /// Whether the first-run setup is done and `secrets/admin-token` holds its token.
    pub setup_completed: bool,
    /// `uid:gid` of the control plane and of the nodes.
    pub container_user: String,
}

impl State {
    /// The uid of `container_user`.
    pub fn container_uid(&self) -> Result<u32, Failure> {
        self.container_user
            .split(':')
            .next()
            .and_then(|uid| uid.parse().ok())
            .ok_or_else(|| {
                Failure::internal(format!(
                    "container_user {:?} is not uid:gid",
                    self.container_user
                ))
            })
    }
}

/// The options the installation was made with, without secrets: `install` compares them
/// with the ones it gets again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Options {
    /// The proxy and the authority of the network (ADR-0067).
    #[serde(default, skip_serializing_if = "Outbound::is_default")]
    pub outbound: Outbound,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otel_traces_endpoint: Option<TraceEndpoint>,
    pub public_url: String,
    pub admin_email: String,
    pub tls: Tls,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_cert: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_key: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acme_email: Option<String>,
    pub external_database: bool,
    pub valkey: bool,
}

/// Ports on 127.0.0.1, chosen by `lgw` among the free ones at installation, and the
/// public ones of Caddy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ports {
    pub control_plane: u16,
    pub gateway_a: u16,
    pub gateway_b: u16,
    pub bifrost_a: u16,
    pub bifrost_b: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postgres: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valkey: Option<u16>,
    pub public: Vec<u16>,
}

impl Ports {
    pub fn gateway(&self, slot: Slot) -> u16 {
        match slot {
            Slot::A => self.gateway_a,
            Slot::B => self.gateway_b,
        }
    }

    pub fn bifrost(&self, slot: Slot) -> u16 {
        match slot {
            Slot::A => self.bifrost_a,
            Slot::B => self.bifrost_b,
        }
    }
}

/// The images of an installation, by reference pinned with a digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Images {
    pub control_plane: String,
    pub gateway: String,
    pub caddy: String,
    pub postgres: String,
    pub bifrost: String,
    pub valkey: String,
}

impl Images {
    /// The node of these images.
    pub fn node(&self, version: &str) -> Node {
        Node {
            version: version.to_string(),
            gateway: self.gateway.clone(),
            bifrost: self.bifrost.clone(),
        }
    }
}

/// A node: its version and the images of its gateway and its Bifrost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub version: String,
    pub gateway: String,
    pub bifrost: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slots {
    pub a: Node,
    pub b: Node,
}

impl Slots {
    pub fn both(node: Node) -> Slots {
        Slots {
            a: node.clone(),
            b: node,
        }
    }

    pub fn get(&self, slot: Slot) -> &Node {
        match slot {
            Slot::A => &self.a,
            Slot::B => &self.b,
        }
    }

    pub fn set(&mut self, slot: Slot, node: Node) {
        match slot {
            Slot::A => self.a = node,
            Slot::B => self.b = node,
        }
    }
}

/// The version before the last upgrade, and what `rollback` needs to go back to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Previous {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otel_traces_endpoint: Option<TraceEndpoint>,
    pub version: String,
    pub images: Images,
    /// The backup taken before the upgrade.
    pub backup: PathBuf,
    /// The migrations the database had then: more now means the new control plane
    /// migrated, and going back needs the backup.
    pub migrations: u64,
}

/// One of the two places of the node (ADR-0043).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn as_str(self) -> &'static str {
        match self {
            Slot::A => "a",
            Slot::B => "b",
        }
    }

    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }
}

pub struct InstallDir {
    root: PathBuf,
}

impl InstallDir {
    /// `root` made absolute, so that the paths `lgw` prints can be used from anywhere.
    pub fn new(root: &Path) -> InstallDir {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        InstallDir { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The `lgw` binaries of the versions installed, and `lgw`, the one in service.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// The `lgw` of `version`, kept in `bin/`.
    pub fn binary(&self, version: &str) -> PathBuf {
        self.bin().join(format!("lgw-{version}"))
    }

    /// Points `bin/lgw` to the `lgw` of `version`, if it is in `bin/`; true if it changed.
    /// The link is replaced whole.
    pub fn point_lgw(&self, version: &str) -> Result<bool, Failure> {
        let target = PathBuf::from(format!("lgw-{version}"));
        if !self.bin().join(&target).is_file() {
            return Ok(false);
        }
        let link = self.bin().join("lgw");
        if fs::read_link(&link).ok().as_ref() == Some(&target) {
            return Ok(false);
        }
        let fail = |e: io::Error| Failure::internal(format!("{}: {e}", link.display()));
        let partial = self.bin().join(".lgw.new");
        let _ = fs::remove_file(&partial);
        std::os::unix::fs::symlink(&target, &partial).map_err(fail)?;
        fs::rename(&partial, &link).map_err(fail)?;
        Ok(true)
    }

    /// The read token of the image registry, kept for the upgrades (ADR-0046).
    pub fn registry_token(&self) -> PathBuf {
        self.secret("registry-token")
    }

    /// The read token of the releases API, kept for the upgrades (ADR-0046).
    pub fn releases_token(&self) -> PathBuf {
        self.secret("releases-token")
    }

    pub fn state_file(&self) -> PathBuf {
        self.root.join("state.json")
    }

    pub fn secrets(&self) -> PathBuf {
        self.root.join("secrets")
    }

    /// The access token of the installation administrator, from the first-run setup.
    pub fn admin_token(&self) -> PathBuf {
        self.secrets().join("admin-token")
    }

    /// Where `lgw api` saves the secrets of the responses when no `--secret-out` says.
    pub fn issued(&self) -> PathBuf {
        self.secrets().join("issued")
    }

    pub fn compose_file(&self) -> PathBuf {
        self.root.join("compose.yaml")
    }

    /// Where the control plane writes the setup token (`GATEWAY_SETUP_TOKEN_FILE`).
    pub fn run(&self) -> PathBuf {
        self.root.join("run")
    }

    /// The state of the node of a slot: its snapshot copy and event buffer.
    pub fn node_data(&self, slot: Slot) -> PathBuf {
        self.root
            .join("data")
            .join(format!("gateway-{}", slot.as_str()))
    }

    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }

    pub fn secret(&self, name: &str) -> PathBuf {
        self.secrets().join(name)
    }

    pub fn has_state(&self) -> bool {
        self.state_file().is_file()
    }

    /// Writes `state.json` through a new file and a rename: never half a file.
    pub fn save_state(&self, state: &State) -> Result<(), Failure> {
        let mut text = serde_json::to_string_pretty(state).map_err(Failure::internal)?;
        text.push('\n');
        write_file(&self.state_file(), &text, 0o600).map(|_| ())
    }

    /// Takes the lock of the installation for as long as the returned file lives: two
    /// `lgw` never change the same installation together.
    pub fn lock(&self) -> Result<fs::File, Failure> {
        let file = self.root.join(LOCK);
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&file)
            .map_err(|e| Failure::internal(format!("{}: {e}", file.display())))?;
        match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(lock),
            Err(rustix::io::Errno::WOULDBLOCK) => Err(Failure::new(
                Code::InstallLocked,
                format!("Un altro lgw sta lavorando su {}.", self.root.display()),
                "Aspetta che finisca e riprova.",
            )),
            Err(e) => Err(Failure::internal(format!("lock {}: {e}", file.display()))),
        }
    }

    /// The secret `name` of `secrets/`: the one already there, or a new random one.
    /// Returns it with `true` when it is new.
    pub fn ensure_secret(&self, name: &str) -> Result<(Secret, bool), Failure> {
        let file = self.secret(name);
        match fs::read_to_string(&file) {
            Ok(text) if !text.trim().is_empty() => {
                return Ok((Secret::new(text.trim_end_matches('\n').to_string()), false));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(Failure::internal(format!("{}: {e}", file.display()))),
        }
        let secret = random_secret()?;
        let mut text = secret.expose().to_string();
        text.push('\n');
        write_file(&file, &text, 0o600)?;
        Ok((secret, true))
    }

    pub fn load_state(&self) -> Result<State, Failure> {
        let file = self.state_file();
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(not_found(&self.root)),
            Err(e) => return Err(Failure::internal(format!("{}: {e}", file.display()))),
        };
        serde_json::from_str(&text)
            .map_err(|e| Failure::internal(format!("{} is not an lgw state: {e}", file.display())))
    }

    /// The administrator token, to call the Admin API.
    pub fn read_admin_token(&self) -> Result<Secret, Failure> {
        match fs::read_to_string(self.admin_token()) {
            Ok(text) if !text.trim().is_empty() => Ok(Secret::new(text.trim().to_string())),
            _ => Err(Failure::new(
                Code::InstallNotFound,
                format!(
                    "In {} manca il token di amministrazione: l'installazione non è completa.",
                    self.secrets().display()
                ),
                "Completa l'installazione con lgw install, con le stesse opzioni.",
            )),
        }
    }
}

/// A complete state for the tests, with the control plane on `control_plane`.
#[cfg(test)]
pub fn sample_state(control_plane: u16) -> State {
    State {
        version: "0.1.0".into(),
        project: "lgw".into(),
        options: Options {
            outbound: Outbound::default(),
            otel_traces_endpoint: None,
            public_url: "http://127.0.0.1:47080".into(),
            admin_email: "admin@example.test".into(),
            tls: Tls::Off,
            tls_cert: None,
            tls_key: None,
            acme_email: None,
            external_database: false,
            valkey: false,
        },
        ports: Ports {
            control_plane,
            gateway_a: 47082,
            gateway_b: 47083,
            bifrost_a: 47084,
            bifrost_b: 47085,
            postgres: Some(47086),
            valkey: None,
            public: vec![47080],
        },
        active_slot: Slot::A,
        images: sample_images(),
        slots: Slots::both(sample_images().node("0.1.0")),
        previous: None,
        node_stale: false,
        setup_completed: true,
        container_user: "65532:65532".into(),
    }
}

#[cfg(test)]
pub fn sample_images() -> Images {
    let pinned = |name: &str| format!("example.test/{name}:1@sha256:{}", "a".repeat(64));
    Images {
        control_plane: pinned("control-plane"),
        gateway: pinned("gateway"),
        caddy: pinned("caddy"),
        postgres: pinned("postgres"),
        bifrost: pinned("bifrost"),
        valkey: pinned("valkey"),
    }
}

/// The lock file, the only name `lgw` leaves in a directory without an installation.
pub const LOCK: &str = ".lock";

/// 32 random bytes from the kernel, in hex.
pub fn random_secret() -> Result<Secret, Failure> {
    let mut bytes = [0u8; 32];
    let mut filled = 0;
    while filled < bytes.len() {
        filled +=
            rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty())
                .map_err(|e| Failure::internal(format!("getrandom: {e}")))?;
    }
    Ok(Secret::new(
        bytes.iter().map(|b| format!("{b:02x}")).collect(),
    ))
}

/// Writes `text` to `path` with `mode`, through a new file and a rename: a reader sees
/// the old content or the new one, never half. Returns `false`, and writes nothing, when
/// the content is already that.
pub fn write_file(path: &Path, text: &str, mode: u32) -> Result<bool, Failure> {
    let fail = |e: io::Error| Failure::internal(format!("{}: {e}", path.display()));
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        let current = fs::metadata(path).map_err(fail)?.permissions().mode() & 0o777;
        if current == mode {
            return Ok(false);
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let aside = path.with_file_name(format!(".{name}.new"));
    let write = || -> io::Result<()> {
        let _ = fs::remove_file(&aside);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&aside)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&aside, path)
    };
    write().map_err(fail)?;
    Ok(true)
}

fn not_found(root: &Path) -> Failure {
    Failure::new(
        Code::InstallNotFound,
        format!("In {} non c'è un'installazione di lgw.", root.display()),
        "Indica la cartella giusta con --dir, oppure installa con lgw install.",
    )
    .with_details(json!({ "dir": root.display().to_string() }))
}

/// The value of a secret file written by the person (H2), without the final line break.
/// `option` names the option that gave the file, for the error.
pub fn read_secret_file(path: &Path, option: &str) -> Result<Secret, Failure> {
    let unreadable = |why: &str| {
        Failure::new(
            Code::SecretFileUnreadable,
            format!("Il file {} di {option} {why}.", path.display()),
            "Controlla percorso e permessi del file, e che contenga il valore.",
        )
        .with_details(json!({ "file": path.display().to_string() }))
    };
    let text = fs::read_to_string(path).map_err(|_| unreadable("non si legge"))?;
    let value = text.strip_suffix('\n').unwrap_or(&text);
    let value = value.strip_suffix('\r').unwrap_or(value);
    if value.is_empty() {
        return Err(unreadable("è vuoto"));
    }
    Ok(Secret::new(value.to_string()))
}

/// Creates `dir` and its parents, the last one with mode 700.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Writes `secret` to a new file with mode 600. Never overwrites: an existing file is an
/// error, so a secret is never lost under another one.
pub fn write_new_secret(path: &Path, secret: &Secret) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(secret.expose().as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()
}

/// Now in UTC, `20261219T203000Z`: sortable and valid in a file name.
pub fn timestamp() -> String {
    let t = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lgw-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_secret_does_not_show_in_debug() {
        let s = Secret::new("lgw_adm_not_to_be_seen".into());
        assert_eq!(format!("{s:?}"), "Secret(..)");
        assert_eq!(format!("{:?}", Some(s)), "Some(Secret(..))");
    }

    #[test]
    fn a_secret_file_loses_only_its_final_line_break() {
        let dir = temp_dir("read");
        let file = dir.join("value");
        fs::write(&file, "abc def\r\n").unwrap();
        assert_eq!(read_secret_file(&file, "--x").unwrap().expose(), "abc def");
        fs::write(&file, "two\nlines\n").unwrap();
        assert_eq!(
            read_secret_file(&file, "--x").unwrap().expose(),
            "two\nlines"
        );
        fs::write(&file, "\n").unwrap();
        let empty = read_secret_file(&file, "--x").unwrap_err();
        assert_eq!(empty.code, Code::SecretFileUnreadable);
        let missing = read_secret_file(&dir.join("none"), "--registry-token-file").unwrap_err();
        assert_eq!(missing.code, Code::SecretFileUnreadable);
        assert!(missing.message.contains("--registry-token-file"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_secret_file_is_private_and_never_overwritten() {
        let dir = temp_dir("write");
        let file = dir.join("issued").join("token");
        private_dir(file.parent().unwrap()).unwrap();
        write_new_secret(&file, &Secret::new("first".into())).unwrap();
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(file.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let again = write_new_secret(&file, &Secret::new("second".into())).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&file).unwrap(), "first\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_state_there_is_no_installation() {
        let dir = temp_dir("state");
        let install = InstallDir::new(&dir);
        assert_eq!(
            install.load_state().unwrap_err().code,
            Code::InstallNotFound
        );
        let mut text = serde_json::to_value(sample_state(9173)).unwrap();
        text["later"] = json!(1);
        fs::write(install.state_file(), text.to_string()).unwrap();
        let state = install.load_state().unwrap();
        assert_eq!(state.ports.control_plane, 9173);
        let mut moved = state.clone();
        moved.active_slot = Slot::B;
        install.save_state(&moved).unwrap();
        assert_eq!(install.load_state().unwrap(), moved);
        let mode = fs::metadata(install.state_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!dir.join(".state.json.new").exists());
        assert_eq!(
            install.read_admin_token().unwrap_err().code,
            Code::InstallNotFound
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_lock_is_refused_until_the_first_is_gone() {
        let dir = temp_dir("lock");
        let install = InstallDir::new(&dir);
        let first = install.lock().unwrap();
        assert_eq!(install.lock().unwrap_err().code, Code::InstallLocked);
        drop(first);
        // The lock belongs to the open file, not to the descriptor. A process that another
        // test spawns right now holds a copy of the descriptor, and so the lock, until its
        // exec closes it: the lock comes back within an instant, not at once.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let again = loop {
            match install.lock() {
                Ok(lock) => break lock,
                Err(e) if e.code == Code::InstallLocked && std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => panic!("the lock never came back: {:?}", e.code),
            }
        };
        drop(again);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_secret_is_made_once_and_then_kept() {
        let dir = temp_dir("ensure");
        let install = InstallDir::new(&dir);
        private_dir(&install.secrets()).unwrap();
        let (first, new) = install.ensure_secret("master-key").unwrap();
        assert!(new);
        assert_eq!(first.expose().len(), 64);
        assert!(first.expose().bytes().all(|b| b.is_ascii_hexdigit()));
        let (again, new) = install.ensure_secret("master-key").unwrap();
        assert!(!new);
        assert_eq!(again, first);
        assert_ne!(random_secret().unwrap(), first);
        let mode = fs::metadata(install.secret("master-key"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_is_rewritten_only_when_it_changes() {
        let dir = temp_dir("writefile");
        let file = dir.join("compose.yaml");
        assert!(write_file(&file, "a\n", 0o644).unwrap());
        assert!(!write_file(&file, "a\n", 0o644).unwrap());
        assert!(
            write_file(&file, "a\n", 0o600).unwrap(),
            "a new mode is a change"
        );
        assert!(write_file(&file, "b\n", 0o600).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), "b\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no file left aside");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_timestamp_sorts_and_fits_a_file_name() {
        let t = timestamp();
        assert_eq!(t.len(), 16);
        assert!(t.ends_with('Z') && t.as_bytes()[8] == b'T');
        assert!(t.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
