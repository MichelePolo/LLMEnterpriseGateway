//! The database of an installation for `backup` and `restore` (docs/spec/lgw.md).
//!
//! The PostgreSQL tools run in the postgres container of the compose, or, with an external
//! database, in a temporary container of the installation's PostgreSQL image, with the
//! connection in an env file under `secrets/`. Either way no secret reaches a command
//! line, where `ps` would show it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;

use serde_json::json;

use crate::dir::{InstallDir, State, read_secret_file, write_file};
use crate::docker::{self, Compose};
use crate::report::{Code, Failure};

/// The first bytes of a dump in the custom format of `pg_dump`.
const MAGIC: &[u8] = b"PGDMP";
/// The user and database of the PostgreSQL of the compose.
const COMPOSE_USER: &str = "gateway";

/// Whether `file` is a dump `restore` can read.
pub fn is_dump(file: &Path) -> bool {
    let mut head = [0u8; 5];
    File::open(file)
        .and_then(|mut f| f.read_exact(&mut head))
        .is_ok_and(|()| head == MAGIC)
}

/// The variables libpq reads, from a `postgres://` URL. `None` if the URL has no host or
/// database, or carries a newline, which an env file cannot hold.
pub fn libpq_env(url: &str) -> Option<Vec<(&'static str, String)>> {
    let url = url::Url::parse(url).ok()?;
    if !matches!(url.scheme(), "postgres" | "postgresql") {
        return None;
    }
    let decode = percent_decode;
    let host = url.host_str()?.trim_matches(['[', ']']).to_string();
    let database = decode(url.path().trim_start_matches('/'))?;
    if database.is_empty() {
        return None;
    }
    let mut env = vec![
        ("PGHOST", host),
        ("PGPORT", url.port().unwrap_or(5432).to_string()),
        ("PGDATABASE", database),
    ];
    if !url.username().is_empty() {
        env.push(("PGUSER", decode(url.username())?));
    }
    if let Some(password) = url.password() {
        env.push(("PGPASSWORD", decode(password)?));
    }
    if let Some((_, mode)) = url.query_pairs().find(|(k, _)| k == "sslmode") {
        env.push(("PGSSLMODE", mode.into_owned()));
    }
    let fits = env.iter().all(|(_, v)| !v.contains(['\n', '\r', '\0']));
    fits.then_some(env)
}

/// `%XX` escapes decoded; `None` for a broken escape or bytes that are not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub struct Database<'a> {
    compose: &'a Compose<'a>,
    /// With an external database: the image and the env file of the temporary container.
    external: Option<(String, PathBuf)>,
}

impl<'a> Database<'a> {
    pub fn new(
        dir: &InstallDir,
        state: &State,
        compose: &'a Compose<'a>,
    ) -> Result<Database<'a>, Failure> {
        if !state.options.external_database {
            return Ok(Database {
                compose,
                external: None,
            });
        }
        let url = read_secret_file(&dir.secret("database-url"), "--database-url-file")?;
        let env = libpq_env(url.expose()).ok_or_else(|| {
            Failure::new(
                Code::UsageInvalid,
                "L'URL del database esterno non indica host e database in una forma che pg_dump possa usare.",
                "Controlla l'URL in secrets/database-url: postgres://utente:password@host:porta/database.",
            )
        })?;
        let text: String = env.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let file = dir.secret("database.env");
        write_file(&file, &text, 0o600)?;
        Ok(Database {
            compose,
            external: Some((state.images.postgres.clone(), file)),
        })
    }

    /// `args`, a PostgreSQL tool, connected to the database of the installation.
    fn tool(&self, args: &[&str]) -> Command {
        match &self.external {
            None => self.compose.exec_command(
                "postgres",
                &[("PGUSER", COMPOSE_USER), ("PGDATABASE", COMPOSE_USER)],
                args,
            ),
            Some((image, env_file)) => docker::one_off(image, env_file, args),
        }
    }

    /// Whether the PostgreSQL of the compose accepts connections. An external database
    /// answers for itself when the tool connects.
    pub fn ready(&self) -> bool {
        self.external.is_some()
            || self.compose.exec_ok(
                "postgres",
                &["pg_isready", "-h", "127.0.0.1", "-U", COMPOSE_USER],
            )
    }

    /// Writes a dump of the database to `out`, which must not exist, with mode 600; returns
    /// its size. A half-written dump never takes the name `out`.
    pub fn dump(&self, out: &Path) -> Result<u64, Failure> {
        let partial = partial_path(out);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
            .map_err(|e| Failure::internal(format!("{}: {e}", partial.display())))?;
        let mut command = self.tool(&["pg_dump", "--format=custom"]);
        command
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(Stdio::piped());
        let output = docker::spawn(&mut command)?
            .wait_with_output()
            .map_err(|e| Failure::internal(format!("pg_dump: {e}")));
        let finished = output.and_then(|o| {
            if o.status.success() && is_dump(&partial) {
                Ok(())
            } else {
                Err(self.tool_failed("pg_dump", &o.stderr))
            }
        });
        let moved = finished.and_then(|()| {
            // A link, unlike a rename, does not replace a file that appeared meanwhile.
            fs::hard_link(&partial, out)
                .map_err(|e| Failure::internal(format!("{}: {e}", out.display())))
        });
        let _ = fs::remove_file(&partial);
        moved?;
        fs::metadata(out)
            .map(|m| m.len())
            .map_err(|e| Failure::internal(format!("{}: {e}", out.display())))
    }

    /// Replaces the whole content of the database with the one of `file`, in a single
    /// transaction: `pg_restore` turns the dump into SQL, `psql` runs it after emptying the
    /// schema, and the transaction commits only if `pg_restore` read the whole dump.
    /// Otherwise psql ends without a commit, and the database stays as it was.
    pub fn restore(&self, file: &Path) -> Result<(), Failure> {
        let input =
            File::open(file).map_err(|e| Failure::internal(format!("{}: {e}", file.display())))?;
        let mut reader = self.tool(&["pg_restore", "--no-owner", "--file=-"]);
        reader
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut writer = self.tool(&["psql", "-X", "-q", "-v", "ON_ERROR_STOP=1"]);
        writer
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut reader = docker::spawn(&mut reader)?;
        let mut writer = match docker::spawn(&mut writer) {
            Ok(child) => child,
            Err(e) => {
                let _ = reader.kill();
                let _ = reader.wait();
                return Err(e);
            }
        };
        let reader_err = drain(&mut reader);
        let writer_err = drain(&mut writer);
        let mut sql = reader.stdout.take().expect("piped");
        let mut psql = writer.stdin.take().expect("piped");

        let copied = psql
            .write_all(
                b"SET client_min_messages = warning;\nBEGIN;\n\
                  DROP SCHEMA public CASCADE;\nCREATE SCHEMA public;\n",
            )
            .and_then(|()| io::copy(&mut sql, &mut psql).map(drop));
        drop(sql);
        if copied.is_err() {
            // psql stopped at an error: nothing more to read.
            let _ = reader.kill();
        }
        let read = reader.wait();
        let read_whole = copied.is_ok() && read.as_ref().is_ok_and(|s| s.success());
        if read_whole {
            // A psql that already stopped has rolled back; the error says so below.
            let _ = psql.write_all(b"COMMIT;\n");
        }
        drop(psql);
        let ran = writer.wait();
        let (reader_err, writer_err) = (joined(reader_err), joined(writer_err));
        if !read_whole {
            return Err(self.tool_failed("pg_restore", reader_err.as_bytes()));
        }
        if !ran.is_ok_and(|s| s.success()) {
            return Err(self.tool_failed("psql", writer_err.as_bytes()));
        }
        Ok(())
    }

    /// The migrations the control plane applied to the database: more than before an
    /// upgrade means the new control plane migrated.
    pub fn migrations(&self) -> Result<u64, Failure> {
        let mut command = self.tool(&[
            "psql",
            "-X",
            "-q",
            "-t",
            "-A",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            "SELECT count(*) FROM _sqlx_migrations WHERE success",
        ]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = docker::spawn(&mut command)?
            .wait_with_output()
            .map_err(|e| Failure::internal(format!("psql: {e}")))?;
        if !output.status.success() {
            return Err(self.tool_failed("psql", &output.stderr));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim()
            .parse()
            .map_err(|_| Failure::internal(format!("psql: {:?} is not a count", text.trim())))
    }

    /// The failure of a PostgreSQL tool. An external database that does not answer, or
    /// refuses the credentials, has its own code.
    fn tool_failed(&self, tool: &str, stderr: &[u8]) -> Failure {
        let reason = docker::last_lines(stderr);
        let lower = reason.to_lowercase();
        let unreachable = lower.contains("connection to server")
            || lower.contains("could not connect")
            || lower.contains("password authentication failed");
        if self.external.is_some() && unreachable {
            return Failure::new(
                Code::DatabaseUnreachable,
                "Il database esterno non risponde, o rifiuta le credenziali.",
                "Controlla l'URL in secrets/database-url e che il database accetti connessioni da questo host.",
            )
            .with_details(json!({ "reason": reason }));
        }
        Failure::internal(format!("{tool}: {reason}"))
    }
}

/// Where a dump is written before it takes its name.
fn partial_path(out: &Path) -> PathBuf {
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    out.with_file_name(format!(".{name}.partial"))
}

/// Reads the error output of `child` while it runs, so that a full pipe never blocks it.
fn drain(child: &mut Child) -> Option<JoinHandle<String>> {
    let mut stderr = child.stderr.take()?;
    Some(std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    }))
}

fn joined(handle: Option<JoinHandle<String>>) -> String {
    handle.and_then(|h| h.join().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_of_libpq_comes_from_the_url_decoded() {
        let env = libpq_env(
            "postgres://app%40corp:p%2Fw%3Ad@db.example.test:6543/gate%20way?sslmode=require",
        )
        .unwrap();
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("PGHOST"), Some("db.example.test"));
        assert_eq!(get("PGPORT"), Some("6543"));
        assert_eq!(get("PGDATABASE"), Some("gate way"));
        assert_eq!(get("PGUSER"), Some("app@corp"));
        assert_eq!(get("PGPASSWORD"), Some("p/w:d"));
        assert_eq!(get("PGSSLMODE"), Some("require"));

        let plain = libpq_env("postgresql://[::1]/gateway").unwrap();
        assert!(plain.contains(&("PGHOST", "::1".into())));
        assert!(plain.contains(&("PGPORT", "5432".into())));
        assert!(!plain.iter().any(|(k, _)| *k == "PGPASSWORD"));

        assert_eq!(
            libpq_env("postgres://db.example.test/"),
            None,
            "no database"
        );
        assert_eq!(libpq_env("mysql://db.example.test/gateway"), None);
        assert_eq!(
            libpq_env("postgres://u:a%0Ab@db/gateway"),
            None,
            "a newline"
        );
        assert_eq!(percent_decode("a%2"), None);
        assert_eq!(percent_decode("a%+1b"), None);
        assert_eq!(percent_decode("%C3%A8").as_deref(), Some("è"));
    }

    #[test]
    fn only_a_custom_dump_is_a_backup() {
        let dir = std::env::temp_dir().join(format!("lgw-cli-dump-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.dump");
        let bad = dir.join("bad.dump");
        fs::write(&good, b"PGDMP\x01\x0e\x00rest").unwrap();
        fs::write(&bad, b"-- PostgreSQL database dump\n").unwrap();
        assert!(is_dump(&good));
        assert!(!is_dump(&bad));
        assert!(!is_dump(&dir.join("missing.dump")));
        assert_eq!(
            partial_path(&good),
            dir.join(".good.dump.partial"),
            "next to the dump, hidden"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
