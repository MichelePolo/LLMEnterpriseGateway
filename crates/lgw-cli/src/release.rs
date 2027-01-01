//! The releases `upgrade` reads (ADR-0044, ADR-0045): the `lgw` of a version and its
//! `SHA256SUMS`, from the GitHub API of the repository. The `lgw` of a version knows the
//! images of that version, so `upgrade` to another version hands the command over to it.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::dir::{InstallDir, Secret};
use crate::outbound;
use crate::report::{Code, Failure, LGW_VERSION};

/// The releases of the repository in the GitHub API. A test build can point elsewhere.
pub const RELEASES_URL: &str = match option_env!("LGW_RELEASES_URL") {
    Some(url) => url,
    None => "https://api.github.com/repos/MichelePolo/LLMEnterpriseGateway/releases",
};
/// Set by `upgrade` for the `lgw` it hands over to, with the version it expects.
pub const HANDOVER: &str = "LGW_HANDOVER";
/// The assets a release carries for `upgrade`.
const BINARY: &str = "lgw";
const CHECKSUMS: &str = "SHA256SUMS";

/// A version `X.Y.Z`, ordered as numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64, u64, u64);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.');
        let mut next = || -> Option<u64> {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let version = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }
}

/// The checksum of `name` in a `SHA256SUMS` file, as `sha256sum` writes it.
pub fn checksum_of<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(hash)
    })
}

fn client(timeout: Duration) -> Result<Client, Failure> {
    outbound::client(RELEASES_URL)
        .user_agent(format!("lgw/{LGW_VERSION}"))
        .connect_timeout(Duration::from_secs(30))
        .timeout(timeout)
        .build()
        .map_err(|e| Failure::internal(format!("http client: {e}")))
}

/// `lgw check`: the releases token reads the release of this `lgw` (ADR-0046), so a wrong
/// token shows up at the first command and not at the first upgrade.
pub fn check(token: &Secret) -> Result<String, Failure> {
    let client = client(Duration::from_secs(20))?;
    get(
        &client,
        &format!("{RELEASES_URL}/tags/v{LGW_VERSION}"),
        "application/vnd.github+json",
        Some(token),
        LGW_VERSION,
    )?;
    Ok(format!(
        "Il token dei rilasci legge il rilascio v{LGW_VERSION}."
    ))
}

/// Downloads the `lgw` of `version` into `bin/`, after checking it against the
/// `SHA256SUMS` of the same release; returns its path. One already there is used again.
/// `token` is the releases token, never the one of the image registry (ADR-0046).
pub fn fetch(dir: &InstallDir, version: &str, token: Option<&Secret>) -> Result<PathBuf, Failure> {
    let target = dir.binary(version);
    if target.is_file() {
        return Ok(target);
    }
    let client = client(Duration::from_secs(600))?;
    let tag = format!("v{version}");
    let release = get(
        &client,
        &format!("{RELEASES_URL}/tags/{tag}"),
        "application/vnd.github+json",
        token,
        version,
    )?;
    let release: Value = release
        .json()
        .map_err(|e| unreachable_release(format!("{tag}: {e}")))?;
    let asset = |name: &str| {
        release["assets"]
            .as_array()
            .and_then(|assets| assets.iter().find(|a| a["name"] == name))
            .and_then(|a| a["url"].as_str())
            .map(str::to_string)
            .ok_or_else(|| not_found(version, format!("Il rilascio {tag} non contiene {name}.")))
    };
    let (binary_url, sums_url) = (asset(BINARY)?, asset(CHECKSUMS)?);
    let octets = "application/octet-stream";
    let sums = get(&client, &sums_url, octets, token, version)?
        .text()
        .map_err(|e| unreachable_release(format!("{CHECKSUMS}: {e}")))?;
    let expected = checksum_of(&sums, BINARY)
        .ok_or_else(|| {
            not_found(
                version,
                format!("{CHECKSUMS} di {tag} non ha la riga di {BINARY}."),
            )
        })?
        .to_lowercase();

    let fail = |p: &Path, e: std::io::Error| Failure::internal(format!("{}: {e}", p.display()));
    fs::create_dir_all(dir.bin()).map_err(|e| fail(&dir.bin(), e))?;
    let partial = dir.bin().join(format!(".lgw-{version}.partial"));
    let mut response = get(&client, &binary_url, octets, token, version)?;
    let written = (|| {
        let mut file = File::create(&partial)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = response.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            file.write_all(&buffer[..n])?;
        }
        file.sync_all()?;
        Ok::<_, std::io::Error>(hex::encode(hasher.finalize()))
    })();
    let actual = match written {
        Ok(actual) => actual,
        Err(e) => {
            let _ = fs::remove_file(&partial);
            return Err(unreachable_release(format!("{BINARY} of {tag}: {e}")));
        }
    };
    if actual != expected {
        let _ = fs::remove_file(&partial);
        return Err(Failure::new(
            Code::ReleaseChecksumMismatch,
            format!("Il lgw scaricato dal rilascio {tag} non corrisponde al suo checksum: non lo uso."),
            "Riprova più tardi; se si ripete, il rilascio è da controllare: riportalo a chi mantiene il gateway.",
        )
        .with_details(json!({ "expected": expected, "actual": actual })));
    }
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o755))
        .map_err(|e| fail(&partial, e))?;
    fs::rename(&partial, &target).map_err(|e| fail(&target, e))?;
    Ok(target)
}

/// Runs `binary` in place of this process, with the same arguments: its output is the
/// command's. Returns only if it cannot start.
pub fn hand_over(binary: &Path, version: &str) -> Failure {
    let error = std::process::Command::new(binary)
        .args(std::env::args_os().skip(1))
        .env(HANDOVER, version)
        .exec();
    Failure::internal(format!("{}: {error}", binary.display()))
}

fn get(
    client: &Client,
    url: &str,
    accept: &str,
    token: Option<&Secret>,
    version: &str,
) -> Result<Response, Failure> {
    let mut request = client.get(url).header("Accept", accept);
    if let Some(token) = token {
        // Redirects to another host, such as the storage of the assets, drop it.
        request = request.bearer_auth(token.expose());
    }
    let response = request.send().map_err(|e| {
        outbound::failure(&e).unwrap_or_else(|| unreachable_release(format!("{url}: {e}")))
    })?;
    match response.status() {
        s if s.is_success() => Ok(response),
        StatusCode::NOT_FOUND => Err(not_found(
            version,
            format!("Il rilascio v{version} non esiste, o non è visibile con questo token."),
        )),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Failure::new(
            Code::ReleaseUnauthorized,
            "L'API dei rilasci rifiuta il token dei rilasci.",
            "Controlla il token: un token fine-grained, valido, con accesso a questo repository e Contents: read. Passane uno nuovo con --releases-token-file.",
        )),
        s => Err(unreachable_release(format!("{url}: {s}"))),
    }
}

fn not_found(version: &str, message: String) -> Failure {
    Failure::new(
        Code::ReleaseNotFound,
        message,
        "Controlla la versione fra i rilasci del repository. Se il repository è privato serve il token dei rilasci, con --releases-token-file, e il token deve vedere questo repository.",
    )
    .with_details(json!({ "version": version }))
}

fn unreachable_release(reason: String) -> Failure {
    Failure::new(
        Code::RegistryUnreachable,
        "Il registro dei rilasci non risponde.",
        "Controlla la connessione verso GitHub e riprova. Se questa rete esce da un proxy, indicalo con --outbound-proxy.",
    )
    .with_details(json!({ "reason": reason }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_three_numbers_ordered_as_numbers() {
        let v = |t| Version::parse(t).unwrap();
        assert!(v("0.10.0") > v("0.9.7"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("0.3.0"), v("0.3.0"));
        for bad in [
            "0.3",
            "0.3.0.1",
            "v0.3.0",
            "0.3.x",
            "0..3",
            "",
            "0.3.0-rc1",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_checksum_comes_from_the_line_of_the_file() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let sums = format!("{a}  INSTALL.md\n{b} *lgw\nnot a line\n");
        assert_eq!(checksum_of(&sums, "lgw"), Some(b.as_str()));
        assert_eq!(checksum_of(&sums, "INSTALL.md"), Some(a.as_str()));
        assert_eq!(checksum_of(&sums, "lg"), None);
        assert_eq!(checksum_of("abc  lgw\n", "lgw"), None, "not a sha256");
    }
}
