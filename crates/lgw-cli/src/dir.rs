//! The installation directory (ADR-0044): `state.json`, `secrets/` and what `lgw` writes
//! there. Secrets live only in files with mode 600 and in [`Secret`], which never prints
//! its value.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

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
    pub version: String,
    pub ports: Ports,
}

/// Ports on 127.0.0.1, chosen by `lgw` among the free ones at installation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ports {
    pub control_plane: u16,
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
    use std::os::unix::fs::PermissionsExt;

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
        fs::write(
            install.state_file(),
            r#"{"version":"0.1.0","ports":{"control_plane":9173},"later":1}"#,
        )
        .unwrap();
        let state = install.load_state().unwrap();
        assert_eq!(state.ports.control_plane, 9173);
        assert_eq!(
            install.read_admin_token().unwrap_err().code,
            Code::InstallNotFound
        );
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
