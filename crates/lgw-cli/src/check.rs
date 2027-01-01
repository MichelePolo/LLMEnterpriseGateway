//! `lgw check`: the prerequisites of the installation the options describe. Every check
//! runs and reports, so that one run shows everything to fix; the command fails with the
//! first failure, whose code decides the exit code.

use std::path::Path;

use serde_json::{Value, json};

use crate::dir::{InstallDir, Secret};
use crate::host::{MIN_COMPOSE, Probe, compose_missing, nearest_existing, parse_version};
use crate::images;
use crate::outbound;
use crate::plan::Plan;
use crate::registry;
use crate::release;
use crate::report::{Code, Command, Failure, Report};

/// Free space for the database, the backups and the logs of a small installation.
pub const DIR_BYTES: u64 = 2 << 30;
/// Free space for the images of a version and the one before, kept for the rollback.
pub const DOCKER_BYTES: u64 = 3 << 30;

pub struct Item {
    pub name: String,
    pub outcome: Result<String, Failure>,
}

impl Item {
    fn new(name: impl Into<String>, outcome: Result<String, Failure>) -> Item {
        Item {
            name: name.into(),
            outcome,
        }
    }

    fn to_json(&self) -> Value {
        match &self.outcome {
            Ok(message) => json!({ "name": self.name, "ok": true, "message": message }),
            Err(f) => json!({
                "name": self.name, "ok": false, "message": f.message,
                "code": f.code.as_str(), "remedy": f.remedy,
            }),
        }
    }
}

/// Every check, in order. `outbound` decides whether the proxy works, `registry` the
/// access to an image and `releases` the access of the releases token to the releases
/// (functions, for the tests).
pub fn items(
    dir: &InstallDir,
    plan: &Plan,
    probe: &dyn Probe,
    outbound: &dyn Fn() -> Result<String, Failure>,
    registry: &dyn Fn(&str) -> Result<String, Failure>,
    releases: &dyn Fn(&Secret) -> Result<String, Failure>,
) -> Vec<Item> {
    let mut items = Vec::new();

    let (os, arch) = probe.platform();
    items.push(Item::new(
        "sistema",
        if os == "linux" && arch == "x86_64" {
            Ok("Linux su amd64.".into())
        } else {
            Err(Failure::new(
                Code::OsUnsupported,
                format!("Il sistema è {os} su {arch}: lgw installa solo su Linux amd64."),
                "Usa un server Linux amd64; arm64 arriverà dopo il primo rilascio.",
            ))
        },
    ));

    let docker = probe.docker();
    let docker_ok = docker.is_ok();
    items.push(Item::new(
        "docker",
        docker.map(|v| format!("Docker {v} raggiungibile.")),
    ));
    if docker_ok {
        items.push(Item::new("compose", compose(probe)));
    }

    items.push(Item::new("cartella", directory(dir.root(), probe)));
    items.push(Item::new(
        "disco della cartella",
        space(&nearest_existing(dir.root()), DIR_BYTES, probe),
    ));
    if let Some(root) = docker_ok.then(|| probe.docker_root()).flatten() {
        items.push(Item::new(
            "disco di Docker",
            space(&root, DOCKER_BYTES, probe),
        ));
    }

    match probe.listening_ports() {
        Ok(listening) => {
            for port in plan.public_ports() {
                let outcome = if listening.contains(&port) {
                    Err(port_in_use(port))
                } else {
                    Ok(format!("La porta {port} è libera."))
                };
                items.push(Item::new(format!("porta {port}"), outcome));
            }
        }
        Err(e) => items.push(Item::new(
            "porte",
            Err(Failure::internal(format!("listening ports: {e}"))),
        )),
    }

    if let Some((cert, key)) = &plan.tls_files {
        items.push(Item::new("certificato", tls_files(cert, key)));
    }

    // Before the registry, which goes through it.
    if plan.outbound.proxy.is_some() {
        items.push(Item::new("proxy", outbound()));
    }
    let outcome = match images::ours() {
        Some([control_plane, _]) => registry(&control_plane.reference),
        None => Err(images::development_build()),
    };
    items.push(Item::new("registro", outcome));
    // Only with the token: without it, a public repository needs none.
    if let Some(token) = &plan.releases_token {
        items.push(Item::new("rilasci", releases(token)));
    }
    items
}

pub fn run(dir: &InstallDir, plan: &Plan, probe: &dyn Probe) -> Report {
    let token = plan.registry_token.clone();
    let registry = move |reference: &str| registry::check_pull(reference, token.as_ref());
    plan.outbound.use_here();
    let items = items(
        dir,
        plan,
        probe,
        &outbound::check,
        &registry,
        &release::check,
    );
    let mut report = report(items);
    report.warnings = outbound::warnings(&plan.outbound, probe, &lgw_config::ProcessEnv);
    report
}

pub fn report(items: Vec<Item>) -> Report {
    let checks: Vec<Value> = items.iter().map(Item::to_json).collect();
    let mut text = String::new();
    for item in &items {
        match &item.outcome {
            Ok(m) => text.push_str(&format!("ok  {}: {m}\n", item.name)),
            Err(f) => text.push_str(&format!(
                "NO  {}: {} [{}]\n    rimedio: {}\n",
                item.name,
                f.message,
                f.code.as_str(),
                f.remedy
            )),
        }
    }
    let first = items.into_iter().find_map(|i| i.outcome.err());
    let mut report = Report::success(Command::Check, false, json!({ "checks": checks }), text);
    report.error = first;
    report
}

fn compose(probe: &dyn Probe) -> Result<String, Failure> {
    let version = probe.compose()?;
    match parse_version(&version) {
        Some(v) if v >= MIN_COMPOSE => Ok(format!("Plugin compose {version}.")),
        _ => Err(compose_missing(Some(&version))),
    }
}

fn directory(root: &Path, probe: &dyn Probe) -> Result<String, Failure> {
    let not_writable = |at: &Path| {
        Failure::new(
            Code::DirNotWritable,
            format!("Questo utente non può scrivere in {}.", at.display()),
            format!(
                "Crea la cartella e rendila di questo utente (sudo mkdir -p {0} && sudo chown \"$USER\" {0}), oppure scegline un'altra con --dir.",
                root.display()
            ),
        )
        .with_details(json!({ "dir": root.display().to_string() }))
    };
    if !root.exists() {
        let parent = nearest_existing(root);
        return if probe.writable(&parent) {
            Ok(format!("{} non c'è ancora: lgw la creerà.", root.display()))
        } else {
            Err(not_writable(&parent))
        };
    }
    if !root.is_dir() {
        return Err(foreign(root));
    }
    if root.join("state.json").is_file() {
        return Ok(format!(
            "{} contiene già un'installazione di lgw.",
            root.display()
        ));
    }
    // The lock alone is what an install stopped before its first step leaves.
    let empty = std::fs::read_dir(root)
        .map(|d| d.flatten().all(|e| e.file_name() == crate::dir::LOCK))
        .unwrap_or(false);
    if !empty {
        return Err(foreign(root));
    }
    if probe.writable(root) {
        Ok(format!("{} è vuota e scrivibile.", root.display()))
    } else {
        Err(not_writable(root))
    }
}

fn foreign(root: &Path) -> Failure {
    Failure::new(
        Code::InstallForeignFiles,
        format!(
            "{} non è vuota e non contiene un'installazione di lgw.",
            root.display()
        ),
        "Scegli una cartella vuota con --dir, oppure svuota questa se i file non servono.",
    )
    .with_details(json!({ "dir": root.display().to_string() }))
}

fn space(path: &Path, required: u64, probe: &dyn Probe) -> Result<String, Failure> {
    let gib = |b: u64| format!("{:.1} GiB", b as f64 / f64::from(1u32 << 30)).replace('.', ",");
    match probe.free_bytes(path) {
        Ok(free) if free >= required => Ok(format!("{} liberi in {}.", gib(free), path.display())),
        Ok(free) => Err(Failure::new(
            Code::DiskInsufficient,
            format!("In {} restano {}: ne servono almeno {}.", path.display(), gib(free), gib(required)),
            "Libera spazio, oppure scegli con --dir una cartella su un disco più capiente.",
        )
        .with_details(json!({ "path": path.display().to_string(), "required_bytes": required, "free_bytes": free }))),
        Err(e) => Err(Failure::internal(format!("free space of {}: {e}", path.display()))),
    }
}

pub fn port_in_use(port: u16) -> Failure {
    let remedy = if port == 80 || port == 443 {
        format!(
            "Libera la porta {port}, oppure usa --tls off con un'altra porta dietro il tuo proxy."
        )
    } else {
        format!("Libera la porta {port}, oppure indica un'altra porta nell'URL pubblico.")
    };
    Failure::new(
        Code::PortInUse,
        format!("La porta {port} è occupata da un altro processo."),
        remedy,
    )
    .with_details(json!({ "port": port }))
}

/// Present, readable, and what they claim to be. Expiry and the match between the two
/// are checked by the installation, which starts Caddy with them.
pub fn tls_files(cert: &Path, key: &Path) -> Result<String, Failure> {
    let invalid = |message: String| {
        Failure::new(
            Code::TlsFilesInvalid,
            message,
            "Indica con --tls-cert il certificato (con la catena) e con --tls-key la sua chiave, in formato PEM, leggibili da questo utente.",
        )
    };
    let read = |file: &Path| {
        std::fs::read_to_string(file)
            .map_err(|_| invalid(format!("{} non si legge.", file.display())))
    };
    if !read(cert)?.contains("-----BEGIN CERTIFICATE-----") {
        return Err(invalid(format!(
            "{} non contiene un certificato PEM.",
            cert.display()
        )));
    }
    // The key is read to check its form, and dropped: nothing of it is shown.
    if !read(key)?.contains("PRIVATE KEY-----") {
        return Err(invalid(format!(
            "{} non contiene una chiave privata PEM.",
            key.display()
        )));
    }
    Ok("Certificato e chiave in formato PEM.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{InstallArgs, Tls};
    use std::collections::BTreeSet;
    use std::io;
    use std::path::PathBuf;

    struct FakeHost {
        platform: (&'static str, &'static str),
        docker: Result<String, Failure>,
        compose: &'static str,
        listening: BTreeSet<u16>,
        free: u64,
        writable: bool,
    }

    impl Default for FakeHost {
        fn default() -> FakeHost {
            FakeHost {
                platform: ("linux", "x86_64"),
                docker: Ok("29.1.0".into()),
                compose: "2.40.3",
                listening: BTreeSet::from([22, 5432]),
                free: 50 << 30,
                writable: true,
            }
        }
    }

    impl Probe for FakeHost {
        fn platform(&self) -> (&'static str, &'static str) {
            self.platform
        }
        fn docker(&self) -> Result<String, Failure> {
            self.docker.clone()
        }
        fn compose(&self) -> Result<String, Failure> {
            Ok(self.compose.to_string())
        }
        fn docker_root(&self) -> Option<PathBuf> {
            Some(PathBuf::from("/"))
        }
        fn docker_proxy(&self) -> Option<String> {
            None
        }
        fn listening_ports(&self) -> io::Result<BTreeSet<u16>> {
            Ok(self.listening.clone())
        }
        fn free_bytes(&self, _: &Path) -> io::Result<u64> {
            Ok(self.free)
        }
        fn writable(&self, _: &Path) -> bool {
            self.writable
        }
    }

    fn plan(tls: Tls, url: &str) -> Plan {
        Plan::from_args(&InstallArgs {
            public_url: Some(url.into()),
            tls: Some(tls),
            ..InstallArgs::default()
        })
        .unwrap()
    }

    fn fresh_dir(name: &str) -> InstallDir {
        InstallDir::new(&std::env::temp_dir().join(format!(
            "lgw-cli-check-{name}-{}/opt/lgw",
            std::process::id()
        )))
    }

    fn open_proxy() -> Result<String, Failure> {
        Ok("ok".into())
    }

    fn open_registry(_: &str) -> Result<String, Failure> {
        Ok("ok".into())
    }

    fn open_releases(_: &Secret) -> Result<String, Failure> {
        Ok("ok".into())
    }

    fn outcomes(host: &FakeHost, plan: &Plan, dir: &InstallDir) -> Vec<(String, Option<Code>)> {
        items(dir, plan, host, &open_proxy, &open_registry, &open_releases)
            .into_iter()
            .map(|i| (i.name, i.outcome.err().map(|f| f.code)))
            .collect()
    }

    fn failed(host: &FakeHost, plan: &Plan) -> Vec<Code> {
        outcomes(host, plan, &fresh_dir("f"))
            .into_iter()
            .filter_map(|(_, c)| c)
            .collect()
    }

    #[test]
    fn a_good_host_passes_every_check_but_the_registry_of_a_development_build() {
        let all = outcomes(
            &FakeHost::default(),
            &plan(Tls::Acme, "https://gw.example.com"),
            &fresh_dir("good"),
        );
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "sistema",
                "docker",
                "compose",
                "cartella",
                "disco della cartella",
                "disco di Docker",
                "porta 80",
                "porta 443",
                "registro"
            ]
        );
        let failures: Vec<_> = all.iter().filter(|(_, c)| c.is_some()).collect();
        if images::ours().is_some() {
            assert!(failures.is_empty(), "{failures:?}");
        } else {
            assert_eq!(
                failures,
                [&("registro".to_string(), Some(Code::InternalError))]
            );
        }
    }

    #[test]
    fn the_releases_token_is_checked_only_when_given() {
        let mut p = plan(Tls::Acme, "https://gw.example.com");
        p.releases_token = Some(Secret::new("t".into()));
        let refused = |_: &Secret| -> Result<String, Failure> {
            Err(Failure::new(Code::ReleaseUnauthorized, "no", "fix"))
        };
        let all: Vec<_> = items(
            &fresh_dir("releases"),
            &p,
            &FakeHost::default(),
            &open_proxy,
            &open_registry,
            &refused,
        )
        .into_iter()
        .map(|i| (i.name, i.outcome.err().map(|f| f.code)))
        .collect();
        assert_eq!(
            all.last(),
            Some(&("rilasci".to_string(), Some(Code::ReleaseUnauthorized)))
        );
        // Without the token, no item: the releases of a public repository need none.
        p.releases_token = None;
        let all = outcomes(&FakeHost::default(), &p, &fresh_dir("noreleases"));
        assert!(all.iter().all(|(n, _)| n != "rilasci"), "{all:?}");
    }

    #[test]
    fn every_missing_prerequisite_has_its_code() {
        let p = plan(Tls::Acme, "https://gw.example.com");
        let host = FakeHost {
            platform: ("linux", "aarch64"),
            ..FakeHost::default()
        };
        assert!(failed(&host, &p).contains(&Code::OsUnsupported));
        let host = FakeHost {
            compose: "2.19.1",
            ..FakeHost::default()
        };
        assert!(failed(&host, &p).contains(&Code::ComposeMissing));
        let host = FakeHost {
            listening: BTreeSet::from([443]),
            ..FakeHost::default()
        };
        assert!(failed(&host, &p).contains(&Code::PortInUse));
        let host = FakeHost {
            free: 1 << 30,
            ..FakeHost::default()
        };
        assert!(failed(&host, &p).contains(&Code::DiskInsufficient));
        let host = FakeHost {
            writable: false,
            ..FakeHost::default()
        };
        assert!(failed(&host, &p).contains(&Code::DirNotWritable));
    }

    #[test]
    fn without_docker_its_own_checks_are_skipped() {
        let docker = Err(Failure::new(
            Code::DockerMissing,
            "Docker non è installato.",
            "Installalo.",
        ));
        let host = FakeHost {
            docker,
            ..FakeHost::default()
        };
        let all = outcomes(
            &host,
            &plan(Tls::Off, "http://gw.example.com:8080"),
            &fresh_dir("nodocker"),
        );
        let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
        assert!(
            !names.contains(&"compose") && !names.contains(&"disco di Docker"),
            "{names:?}"
        );
        assert_eq!(all[1].1, Some(Code::DockerMissing));
        assert!(names.contains(&"porta 8080"));
    }

    #[test]
    fn the_command_fails_with_the_first_failure_and_still_reports_every_check() {
        let host = FakeHost {
            listening: BTreeSet::from([80, 443]),
            ..FakeHost::default()
        };
        let p = plan(Tls::Acme, "https://gw.example.com");
        let report = report(items(
            &fresh_dir("first"),
            &p,
            &host,
            &open_proxy,
            &open_registry,
            &open_releases,
        ));
        assert_eq!(report.exit_code(), 4);
        let out = report.to_json();
        assert_eq!(out["error"]["code"], "port.in_use");
        assert_eq!(out["error"]["details"]["port"], 80);
        let checks = out["result"]["checks"].as_array().unwrap();
        assert_eq!(
            checks.iter().filter(|c| c["ok"] == false).count(),
            if images::ours().is_some() { 2 } else { 3 }
        );
        assert!(
            checks
                .iter()
                .all(|c| c["ok"] == true || c["remedy"].is_string())
        );
    }

    #[test]
    fn a_directory_with_other_files_is_not_an_installation() {
        let base =
            std::env::temp_dir().join(format!("lgw-cli-check-foreign-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("notes.txt"), "mine").unwrap();
        assert_eq!(
            directory(&base, &FakeHost::default()).unwrap_err().code,
            Code::InstallForeignFiles
        );
        std::fs::write(base.join("state.json"), "{}").unwrap();
        assert!(directory(&base, &FakeHost::default()).is_ok());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn tls_files_must_be_pem_certificate_and_key() {
        let base = std::env::temp_dir().join(format!("lgw-cli-check-tls-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (cert, key) = (base.join("cert.pem"), base.join("key.pem"));
        assert_eq!(
            tls_files(&cert, &key).unwrap_err().code,
            Code::TlsFilesInvalid
        );
        std::fs::write(
            &cert,
            "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        std::fs::write(&key, "not a key").unwrap();
        let e = tls_files(&cert, &key).unwrap_err();
        assert!(!e.message.contains("not a key"));
        std::fs::write(
            &key,
            "-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        assert!(tls_files(&cert, &key).is_ok());
        std::fs::remove_dir_all(base).unwrap();
    }
}
