//! Secrets written to files, readable only by their owner: the one-time setup token with
//! `GATEWAY_SETUP_TOKEN_FILE` (docs/spec/configuration.md#primo-avvio, ADR-0044) and the
//! receipt key of a node (ADR-0061).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Writes `secret` to `path`, readable only by its owner (`600`). The file is written next
/// to the target and renamed over it, so a reader never sees half a token, and a file that
/// was there before, whatever its permissions, is replaced. The directory must exist.
pub fn write(path: &Path, secret: &str) -> std::io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("the path names no file"))?;
    let aside = dir.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    // Left by a process that died in between: in a container the pid is always the same.
    let _ = std::fs::remove_file(&aside);
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&aside)?;
        f.write_all(secret.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&aside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn scratch() -> std::path::PathBuf {
        let name = format!("lgw-secret-{:032x}", rand::random::<u128>());
        let d = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_token_file_is_private_and_replaced_whole() {
        let dir = scratch();
        let path = dir.join("setup-token");
        // A file left by someone else, readable by everybody.
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let aside = dir.join(format!(".setup-token.{}.tmp", std::process::id()));
        std::fs::write(aside, "half a tok").unwrap();
        write(&path, "lgw_setup_new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "lgw_setup_new\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Nothing left aside.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_directory_is_an_error() {
        let dir = scratch();
        assert!(write(&dir.join("missing/setup-token"), "t").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
