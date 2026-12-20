//! The `lgw` binary as an agent sees it: one JSON object on stdout, valid against
//! spec/schemas/lgw/0.1, with the exit code it declares, and no secret anywhere.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../../../spec/schemas/lgw/0.1/output.schema.json");

fn lgw(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgw"))
        .args(args)
        .output()
        .expect("lgw runs")
}

/// The object on stdout, checked against the schema and against the exit code.
fn object(out: &Output) -> Value {
    let stdout = String::from_utf8(out.stdout.clone()).unwrap();
    assert_eq!(stdout.lines().count(), 1, "one line on stdout: {stdout}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&value)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:?} in {value}");
    assert_eq!(value["exit_code"], out.status.code().unwrap(), "{value}");
    value
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lgw-cli-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn version_lists_pinned_images() {
    let out = lgw(&["version", "--json"]);
    let v = object(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["result"]["lgw"], v["lgw_version"]);
    let names: Vec<&str> = v["result"]["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert!(
        names.ends_with(&["bifrost", "caddy", "postgres", "valkey"]),
        "{names:?}"
    );
}

#[test]
fn usage_errors_are_objects_with_exit_code_2() {
    let v = object(&lgw(&["--json", "api", "GET"]));
    assert_eq!(
        (v["command"].as_str(), v["error"]["code"].as_str()),
        (Some("api"), Some("usage.invalid"))
    );
    let v = object(&lgw(&["check", "--json", "--tls", "acme"]));
    assert_eq!(v["error"]["code"], "usage.option_missing");
    assert_eq!(v["error"]["details"]["option"], "--public-url");
    let v = object(&lgw(&[
        "check",
        "--json",
        "--public-url",
        "http://gw.example.com",
        "--tls",
        "acme",
    ]));
    assert_eq!(v["error"]["code"], "usage.invalid");
    // An unknown command has no object: clap explains, and the exit code is still 2.
    let out = lgw(&["--json", "frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

#[test]
fn check_reports_every_check_on_this_host() {
    let dir = temp("check");
    let target = dir.join("opt/lgw");
    let out = lgw(&[
        "check",
        "--json",
        "--dir",
        target.to_str().unwrap(),
        "--public-url",
        "http://127.0.0.1:1",
        "--tls",
        "off",
    ]);
    let v = object(&out);
    let names: Vec<&str> = v["result"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(
        names.starts_with(&["sistema", "docker"])
            && names.contains(&"cartella")
            && names.contains(&"porta 1"),
        "{names:?}"
    );
    assert!(!target.exists(), "check creates nothing");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn api_without_an_installation_is_a_conflict() {
    let dir = temp("noinstall");
    let v = object(&lgw(&[
        "api",
        "GET",
        "/organizations",
        "--json",
        "--dir",
        dir.to_str().unwrap(),
    ]));
    assert_eq!(
        (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
        (Some("install.not_found"), Some(6))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// A control plane that answers one request with `body`, and hands back the request.
#[test]
fn managing_commands_without_an_installation_are_a_conflict() {
    let dir = temp("nomanage");
    let d = dir.to_str().unwrap();
    for args in [
        vec!["status"],
        vec!["logs", "gateway"],
        vec!["uninstall"],
        vec!["uninstall", "--purge-data", "--confirm"],
        vec!["backup"],
        vec!["restore", "x.dump", "--confirm"],
    ] {
        let mut full = args.clone();
        full.extend(["--json", "--dir", d]);
        let v = object(&lgw(&full));
        assert_eq!(
            (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
            (Some("install.not_found"), Some(6)),
            "{args:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_from_a_development_build_touches_nothing() {
    let root = temp("devinstall");
    let dir = root.join("lgw");
    let d = dir.to_str().unwrap();
    let base = [
        "install",
        "--json",
        "--dir",
        d,
        "--public-url",
        "http://127.0.0.1:47080",
    ];
    let mut no_email = base.to_vec();
    no_email.extend(["--tls", "off"]);
    let v = object(&lgw(&no_email));
    assert_eq!(v["error"]["code"], "usage.option_missing");
    assert_eq!(v["error"]["details"]["option"], "--admin-email");
    let mut full = no_email.clone();
    full.extend(["--admin-email", "admin@example.test"]);
    let v = object(&lgw(&full));
    // The tests build lgw without LGW_CONTROL_PLANE_IMAGE: it cannot know what to install.
    assert_eq!(
        (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
        (Some("internal.error"), Some(1))
    );
    assert!(!dir.exists(), "nothing created");
    std::fs::remove_dir_all(root).unwrap();
}

fn one_answer(status: u16, body: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body_in = vec![0; length];
        reader.read_exact(&mut body_in).unwrap();
        write!(
            stream,
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        head + &String::from_utf8(body_in).unwrap()
    });
    (port, handle)
}

fn installation(root: &Path, port: u16) {
    use std::os::unix::fs::MetadataExt;
    std::fs::create_dir_all(root.join("secrets")).unwrap();
    // The fake control plane runs as the user of the tests, who owns what they create.
    let me = std::fs::metadata(root).unwrap();
    let user = format!("{}:{}", me.uid(), me.gid());
    std::fs::write(
        root.join("state.json"),
        json!({
            "version": "0.1.0",
            "project": "lgw",
            "options": {
                "public_url": "http://127.0.0.1:47080",
                "admin_email": "admin@example.test",
                "tls": "off",
                "external_database": false,
                "valkey": false
            },
            "ports": {
                "control_plane": port,
                "gateway_a": 47082,
                "gateway_b": 47083,
                "bifrost_a": 47084,
                "bifrost_b": 47085,
                "postgres": 47086,
                "public": [47080]
            },
            "active_slot": "a",
            "images": {
                "control_plane": "example.test/control-plane:1",
                "gateway": "example.test/gateway:1",
                "caddy": "example.test/caddy:1",
                "postgres": "example.test/postgres:1",
                "bifrost": "example.test/bifrost:1",
                "valkey": "example.test/valkey:1"
            },
            "slots": {
                "a": {"version": "0.1.0", "gateway": "example.test/gateway:1", "bifrost": "example.test/bifrost:1"},
                "b": {"version": "0.1.0", "gateway": "example.test/gateway:1", "bifrost": "example.test/bifrost:1"}
            },
            "setup_completed": true,
            "container_user": user
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(root.join("secrets/admin-token"), "lgw_adm_integration\n").unwrap();
}

#[test]
fn api_saves_the_secrets_of_the_answer_and_prints_none() {
    let (port, request) = one_answer(
        201,
        r#"{"id":"tok_01","name":"ci","secret":"lgw_adm_issued_secret_value"}"#,
    );
    let root = temp("api");
    installation(&root, port);
    let credential = root.join("credential");
    std::fs::write(&credential, "sk-person-wrote-this\n").unwrap();
    let out = lgw(&[
        "api",
        "POST",
        "/me/tokens",
        "--json",
        "--dir",
        root.to_str().unwrap(),
        "--secret-in",
        &format!("/note={}", credential.display()),
    ]);
    let v = object(&out);
    let everything = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for secret in [
        "lgw_adm_issued_secret_value",
        "sk-person-wrote-this",
        "lgw_adm_integration",
    ] {
        assert!(
            !everything.contains(secret),
            "{secret} leaked: {everything}"
        );
    }
    let saved = v["result"]["body"]["secret"]["saved_to"].as_str().unwrap();
    assert_eq!(
        std::fs::read_to_string(saved).unwrap(),
        "lgw_adm_issued_secret_value\n"
    );
    assert_eq!(
        (v["changed"].as_bool(), v["result"]["status"].as_i64()),
        (Some(true), Some(201))
    );
    let sent = request.join().unwrap();
    assert!(sent.starts_with("POST /admin/v1/me/tokens HTTP/1.1"));
    assert!(
        sent.ends_with(r#"{"note":"sk-person-wrote-this"}"#),
        "{sent}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn api_reports_a_refusal_with_the_problem() {
    let (port, _request) = one_answer(
        422,
        r#"{"type":"about:blank","title":"Unprocessable","status":422,"detail":"name is required"}"#,
    );
    let root = temp("refused");
    installation(&root, port);
    let v = object(&lgw(&[
        "api",
        "POST",
        "/organizations",
        "--json",
        "--dir",
        root.to_str().unwrap(),
    ]));
    assert_eq!(
        (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
        (Some("api.request_refused"), Some(2))
    );
    assert_eq!(
        v["error"]["details"]["problem"]["detail"],
        "name is required"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restore_checks_the_file_and_without_confirm_only_explains() {
    let root = temp("restoreplan");
    installation(&root, 1);
    let d = root.to_str().unwrap();
    let not_dump = root.join("notes.sql");
    std::fs::write(&not_dump, "-- not a custom dump\n").unwrap();
    for file in [not_dump.clone(), root.join("missing.dump")] {
        let v = object(&lgw(&[
            "restore",
            file.to_str().unwrap(),
            "--confirm",
            "--json",
            "--dir",
            d,
        ]));
        assert_eq!(v["error"]["code"], "backup.not_found", "{v}");
        assert_eq!(v["error"]["details"]["file"], file.to_str().unwrap());
    }

    let dump = root.join("backups/20261219T100212Z.dump");
    std::fs::create_dir_all(dump.parent().unwrap()).unwrap();
    std::fs::write(&dump, b"PGDMP\x01\x0e\x00").unwrap();
    let before = std::fs::read_dir(&root).unwrap().count();
    let v = object(&lgw(&[
        "restore",
        dump.to_str().unwrap(),
        "--json",
        "--dir",
        d,
    ]));
    assert_eq!(v["error"]["code"], "confirmation.required");
    assert_eq!(v["changed"], false);
    let plan: Vec<&str> = v["error"]["details"]["plan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert_eq!(plan.len(), 5, "{plan:?}");
    assert!(plan[2].ends_with("20261219T100212Z.dump"), "{plan:?}");
    assert_eq!(
        plan[4], "avvia un nodo nuovo nello slot b e ritira lo slot a",
        "the slot that is not active"
    );
    assert_eq!(
        std::fs::read_dir(&root).unwrap().count(),
        before,
        "nothing written"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn backup_never_overwrites_a_file() {
    let root = temp("backupout");
    installation(&root, 1);
    let taken = root.join("taken.dump");
    std::fs::write(&taken, "keep me").unwrap();
    let v = object(&lgw(&[
        "backup",
        "--out",
        taken.to_str().unwrap(),
        "--json",
        "--dir",
        root.to_str().unwrap(),
    ]));
    assert_eq!(v["error"]["code"], "usage.invalid");
    assert_eq!(std::fs::read_to_string(&taken).unwrap(), "keep me");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn upgrade_and_rollback_refuse_what_they_cannot_do_without_touching_anything() {
    let root = temp("upgraderefuse");
    installation(&root, 1);
    let d = root.to_str().unwrap();
    let run = |args: &[&str]| {
        let mut full = args.to_vec();
        full.extend(["--json", "--dir", d]);
        object(&lgw(&full))
    };
    let v = run(&["upgrade", "--to", "0.3"]);
    assert_eq!(v["error"]["code"], "usage.invalid", "{v}");
    let v = run(&["upgrade", "--to", "0.0.9"]);
    assert_eq!(
        (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
        (Some("upgrade.older_version"), Some(6))
    );
    assert_eq!(v["error"]["details"]["installed"], "0.1.0");
    let v = run(&["rollback", "--confirm"]);
    assert_eq!(
        (v["error"]["code"].as_str(), v["exit_code"].as_i64()),
        (Some("rollback.no_previous"), Some(6))
    );
    let state = std::fs::read_to_string(root.join("state.json")).unwrap();
    // The version installed, with its node in service: nothing to do.
    let v = run(&["upgrade", "--to", "0.1.0"]);
    assert_eq!(
        (v["ok"].as_bool(), v["changed"].as_bool()),
        (Some(true), Some(false)),
        "{v}"
    );
    assert_eq!(v["result"]["to"], "0.1.0");
    assert_eq!(
        std::fs::read_to_string(root.join("state.json")).unwrap(),
        state
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn upgrade_keeps_each_read_token_in_its_own_file() {
    use std::os::unix::fs::PermissionsExt;
    let root = temp("upgradetokens");
    installation(&root, 1);
    let d = root.to_str().unwrap();
    let given = root.join("given");
    std::fs::create_dir_all(&given).unwrap();
    std::fs::write(given.join("registry"), "fake-registry-token\n").unwrap();
    std::fs::write(given.join("releases"), "fake-releases-token\n").unwrap();
    let (registry, releases) = (given.join("registry"), given.join("releases"));

    // An unreadable file is refused before anything is kept.
    let v = object(&lgw(&[
        "upgrade",
        "--to",
        "0.1.0",
        "--releases-token-file",
        given.join("missing").to_str().unwrap(),
        "--json",
        "--dir",
        d,
    ]));
    assert_eq!(v["error"]["code"], "secret.file_unreadable", "{v}");
    assert!(!root.join("secrets/releases-token").exists());

    // The version installed: nothing to do, but the tokens given replace the kept ones.
    let v = object(&lgw(&[
        "upgrade",
        "--to",
        "0.1.0",
        "--registry-token-file",
        registry.to_str().unwrap(),
        "--releases-token-file",
        releases.to_str().unwrap(),
        "--json",
        "--dir",
        d,
    ]));
    assert_eq!(v["ok"], true, "{v}");
    for (name, content) in [
        ("registry-token", "fake-registry-token"),
        ("releases-token", "fake-releases-token"),
    ] {
        let kept = root.join("secrets").join(name);
        assert_eq!(std::fs::read_to_string(&kept).unwrap().trim(), content);
        let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
    // No login without images to pull, and no token in the output.
    assert!(!root.join("secrets/docker").exists());
    assert!(!v.to_string().contains("fake-"), "{v}");
    std::fs::remove_dir_all(root).unwrap();
}
