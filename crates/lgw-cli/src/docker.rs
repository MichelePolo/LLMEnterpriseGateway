//! The Docker commands `lgw` runs (ADR-0044: `lgw` runs `docker compose` and calls the
//! Admin API, nothing else). Their output is captured: what goes to the person is the
//! progress `lgw` writes, and a failure carries the last lines of Docker's error.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde::Deserialize;
use serde_json::json;

use crate::dir::{InstallDir, Secret};
use crate::report::{Code, Failure};

/// Both slot profiles, so that `ps`, `logs` and `down` see every service. `up` names its
/// services, which compose starts whatever their profile.
const PROFILES: &[&str] = &["--profile", "slot-a", "--profile", "slot-b"];

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

/// Runs a Docker command, with `stdin` written to it if given. A Docker that does not
/// start or does not answer has its own codes; any other failure is the caller's.
pub fn run(mut command: Command, stdin: Option<&str>) -> Result<Output, Failure> {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| {
        Failure::new(
            Code::DockerMissing,
            format!("Il comando docker non parte: {e}."),
            "Installa Docker Engine con il plugin compose.",
        )
    })?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(text.as_bytes())
            .map_err(|e| Failure::internal(format!("docker stdin: {e}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| Failure::internal(format!("docker: {e}")))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        if err.contains("Cannot connect to the Docker daemon")
            || err.contains("permission denied while trying to connect")
        {
            return Err(Failure::new(
                Code::DockerUnreachable,
                "Il demone Docker non risponde, o questo utente non ha il permesso di usarlo.",
                "Avvia Docker (systemctl start docker) o aggiungi l'utente al gruppo docker, poi riprova.",
            ));
        }
    }
    Ok(output)
}

fn failed(what: &str, output: &Output) -> Failure {
    Failure::internal(format!("{what}: {}", tail(&output.stderr)))
}

/// The compose project of an installation.
pub struct Compose<'a> {
    dir: &'a InstallDir,
    project: &'a str,
}

/// A container of the project, from `docker compose ps`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Container {
    #[serde(rename = "Service")]
    pub service: String,
    #[serde(rename = "State")]
    pub state: String,
    #[serde(rename = "Health", default)]
    pub health: String,
}

impl Container {
    /// The state of the contract: running, starting, restarting or stopped.
    pub fn status(&self) -> &'static str {
        match self.state.as_str() {
            "running" if self.health == "starting" => "starting",
            "running" => "running",
            "restarting" => "restarting",
            _ => "stopped",
        }
    }
}

/// The containers in the output of `docker compose ps --format json`: one JSON array in
/// older compose versions, one object per line in newer ones.
pub fn parse_ps(text: &str) -> Result<Vec<Container>, String> {
    let text = text.trim();
    if text.starts_with('[') {
        return serde_json::from_str(text).map_err(|e| e.to_string());
    }
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect()
}

impl<'a> Compose<'a> {
    pub fn new(dir: &'a InstallDir, project: &'a str) -> Compose<'a> {
        Compose { dir, project }
    }

    fn command(&self) -> Command {
        let mut c = Command::new("docker");
        c.arg("compose")
            .arg("--project-name")
            .arg(self.project)
            .arg("--file")
            .arg(self.dir.compose_file())
            .arg("--project-directory")
            .arg(self.dir.root())
            .args(PROFILES)
            .env("COMPOSE_ANSI", "never")
            .current_dir(self.dir.root());
        c
    }

    /// Starts `services`, leaving the others as they are.
    pub fn up(&self, services: &[&str]) -> Result<(), Failure> {
        let mut c = self.command();
        c.args(["up", "--detach", "--no-deps"]).args(services);
        let out = run(c, None)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(failed(
                &format!("docker compose up {}", services.join(" ")),
                &out,
            ))
        }
    }

    pub fn ps(&self) -> Result<Vec<Container>, Failure> {
        let mut c = self.command();
        c.args(["ps", "--all", "--format", "json"]);
        let out = run(c, None)?;
        if !out.status.success() {
            return Err(failed("docker compose ps", &out));
        }
        parse_ps(&String::from_utf8_lossy(&out.stdout))
            .map_err(|e| Failure::internal(format!("docker compose ps: {e}")))
    }

    /// The last `lines` lines of `service`, the most recent last.
    pub fn logs(
        &self,
        service: &str,
        lines: u32,
        since: Option<&str>,
    ) -> Result<Vec<String>, Failure> {
        let mut c = self.command();
        c.args(["logs", "--no-color", "--no-log-prefix", "--tail"])
            .arg(lines.to_string());
        if let Some(since) = since {
            c.args(["--since", since]);
        }
        c.arg(service);
        let out = run(c, None)?;
        if !out.status.success() {
            return Err(failed(&format!("docker compose logs {service}"), &out));
        }
        // Containers write to both streams; compose prints both on its stdout.
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Stops and removes the containers and the network; with `volumes`, the data too.
    pub fn down(&self, volumes: bool) -> Result<(), Failure> {
        let mut c = self.command();
        c.args(["down", "--remove-orphans"]);
        if volumes {
            c.arg("--volumes");
        }
        let out = run(c, None)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(failed("docker compose down", &out))
        }
    }

    /// Starts `services` in new containers, even if theirs are already there.
    pub fn up_fresh(&self, services: &[&str]) -> Result<(), Failure> {
        let mut c = self.command();
        c.args(["up", "--detach", "--no-deps", "--force-recreate"])
            .args(services);
        let out = run(c, None)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(failed(
                &format!("docker compose up {}", services.join(" ")),
                &out,
            ))
        }
    }

    /// Stops `services`, each within its grace period: a node finishes the requests in
    /// progress. A service without a container is already stopped.
    pub fn stop(&self, services: &[&str]) -> Result<(), Failure> {
        let mut c = self.command();
        c.arg("stop").args(services);
        let out = run(c, None)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(failed(
                &format!("docker compose stop {}", services.join(" ")),
                &out,
            ))
        }
    }

    /// `args` to run in the running container of `service`, with `env`, for a caller that
    /// connects its input and output.
    pub fn exec_command(&self, service: &str, env: &[(&str, &str)], args: &[&str]) -> Command {
        let mut c = self.command();
        c.args(["exec", "-T"]);
        for (key, value) in env {
            c.arg("--env").arg(format!("{key}={value}"));
        }
        c.arg(service).args(args);
        c
    }

    /// Runs `args` in the running container of `service`, and gives back its output.
    pub fn exec(&self, service: &str, args: &[&str]) -> Result<Output, Failure> {
        let mut c = self.command();
        c.args(["exec", "-T", service]).args(args);
        run(c, None)
    }

    /// Runs `args` in the running container of `service`; true if it exits with 0.
    pub fn exec_ok(&self, service: &str, args: &[&str]) -> bool {
        let mut c = self.command();
        c.args(["exec", "-T", service]).args(args);
        run(c, None).is_ok_and(|o| o.status.success())
    }
}

/// `args` to run in a temporary container of `image` on the network of the host, with
/// the variables of `env_file`, for a caller that connects its input and output.
pub fn one_off(image: &str, env_file: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("docker");
    c.args([
        "run",
        "--rm",
        "--interactive",
        "--network",
        "host",
        "--env-file",
    ])
    .arg(env_file)
    .arg(image)
    .args(args);
    c
}

/// Starts a command built here, with its input and output as given. A failure to start
/// means there is no Docker.
pub fn spawn(command: &mut Command) -> Result<std::process::Child, Failure> {
    command.spawn().map_err(|e| {
        Failure::new(
            Code::DockerMissing,
            format!("Il comando docker non parte: {e}."),
            "Installa Docker Engine con il plugin compose.",
        )
    })
}

/// The last lines of an error output, without the noise of blank lines.
pub fn last_lines(bytes: &[u8]) -> String {
    tail(bytes)
}

/// Whether Docker already has containers or volumes of a compose project by that name.
pub fn project_in_use(project: &str) -> Result<bool, Failure> {
    let label = format!("label=com.docker.compose.project={project}");
    for args in [
        vec!["ps", "--all", "--quiet", "--filter", &label],
        vec!["volume", "ls", "--quiet", "--filter", &label],
    ] {
        let mut c = Command::new("docker");
        c.args(&args);
        let out = run(c, None)?;
        if !out.status.success() {
            return Err(failed(&format!("docker {}", args[0]), &out));
        }
        if !String::from_utf8_lossy(&out.stdout).trim().is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn image_present(reference: &str) -> Result<bool, Failure> {
    let mut c = Command::new("docker");
    c.args(["image", "inspect", "--format", "{{.Id}}", reference]);
    Ok(run(c, None)?.status.success())
}

/// Pulls `reference`, with the credentials of `config` if given (a Docker configuration
/// directory, `secrets/docker`).
pub fn pull(reference: &str, config: Option<&Path>) -> Result<(), Failure> {
    let mut c = Command::new("docker");
    if let Some(config) = config {
        c.arg("--config").arg(config);
    }
    c.args(["pull", "--quiet", reference]);
    let out = run(c, None)?;
    if out.status.success() {
        return Ok(());
    }
    let reason = tail(&out.stderr);
    let lower = reason.to_lowercase();
    let host = reference.split('/').next().unwrap_or(reference);
    if lower.contains("unauthorized") || lower.contains("denied") {
        Err(Failure::new(
            Code::RegistryUnauthorized,
            format!("Il registro {host} rifiuta lo scaricamento di {reference}."),
            "Controlla il token del file di --registry-token-file: deve poter leggere i pacchetti.",
        )
        .with_details(json!({ "image": reference })))
    } else {
        Err(Failure::new(
            Code::RegistryUnreachable,
            format!("L'immagine {reference} non si scarica."),
            "Controlla la connessione verso il registro e riprova.",
        )
        .with_details(json!({ "image": reference, "reason": reason })))
    }
}

/// Logs in to `host` with the read token, keeping the credentials in `config` (inside
/// `secrets/`) and not in the configuration of the user.
pub fn login(host: &str, token: &Secret, config: &Path) -> Result<(), Failure> {
    let mut c = Command::new("docker");
    c.arg("--config")
        .arg(config)
        .args(["login", host, "--username", "lgw", "--password-stdin"]);
    let out = run(c, Some(token.expose()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Failure::new(
            Code::RegistryUnauthorized,
            format!("Il registro {host} rifiuta il token."),
            "Controlla il token del file di --registry-token-file: deve poter leggere i pacchetti.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_reads_both_forms_of_compose() {
        let array = r#"[{"Service":"caddy","State":"running","Health":""},
            {"Service":"postgres","State":"running","Health":"starting"}]"#;
        let lines = "{\"Service\":\"gateway-a\",\"State\":\"restarting\"}\n\
                     {\"Service\":\"gateway-b\",\"State\":\"exited\",\"Health\":\"\"}\n";
        let a = parse_ps(array).unwrap();
        let l = parse_ps(lines).unwrap();
        let states: Vec<&str> = a.iter().chain(&l).map(Container::status).collect();
        assert_eq!(states, ["running", "starting", "restarting", "stopped"]);
        assert_eq!(parse_ps("").unwrap(), Vec::new());
        assert!(parse_ps("not json").is_err());
    }

    #[test]
    fn tail_keeps_the_last_lines_that_say_something() {
        assert_eq!(tail(b"1\n2\n\n3\n4\n5\n6\n"), "2\n3\n4\n5\n6");
    }
}
