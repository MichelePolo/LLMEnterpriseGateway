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
    // The window of diagnose: a duration, at most 31 days, checked before anything else.
    for since in ["2d", "745h", "0s"] {
        let v = object(&lgw(&["--json", "diagnose", "--since", since]));
        assert_eq!(
            (v["command"].as_str(), v["error"]["code"].as_str()),
            (Some("diagnose"), Some("usage.invalid")),
            "{since}"
        );
    }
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
        vec!["diagnose"],
        vec!["verify"],
        vec![
            "verify",
            "--allow-remote",
            "--baseline",
            "/nonexistent.json",
        ],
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
fn invalid_trace_endpoints_never_reach_files_or_diagnostics() {
    let dir = temp("invalid-otel");
    let path = dir.to_str().unwrap();
    let secret = "canary-do-not-print";
    let raw = format!("https://user:{secret}@collector.example.org/v1/traces");
    for args in [
        vec!["check", "--public-url", "http://host", "--tls", "off"],
        vec![
            "install",
            "--public-url",
            "http://host",
            "--tls",
            "off",
            "--admin-email",
            "a@example.org",
        ],
        vec!["upgrade", "--to", "0.1.0"],
    ] {
        let out = lgw(&[
            &["--json", "--dir", path][..],
            &args,
            &["--otel-traces-endpoint", &raw],
        ]
        .concat());
        assert_eq!(object(&out)["error"]["code"], "usage.invalid");
        for stream in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains(secret));
        }
    }
    assert!(dir.read_dir().unwrap().next().is_none());
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn a_trace_change_survives_an_interrupted_upgrade_before_docker_starts() {
    let dir = temp("otel-resume");
    installation(&dir, 1);
    let version = object(&lgw(&["version", "--json"]))["lgw_version"].clone();
    let file = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for ptr in ["/version", "/slots/a/version", "/slots/b/version"] {
        *state.pointer_mut(ptr).unwrap() = version.clone();
    }
    std::fs::write(&file, state.to_string()).unwrap();
    let endpoint = "https://collector.example.org:4318/v1/traces";
    let upgrade = |extra: &[&str]| {
        // Empty search path: stop at the first Docker invocation, after rendering.
        object(
            &Command::new(env!("CARGO_BIN_EXE_lgw"))
                .env("PATH", &dir)
                .args([
                    "--json",
                    "--dir",
                    dir.to_str().unwrap(),
                    "upgrade",
                    "--to",
                    version.as_str().unwrap(),
                ])
                .args(extra)
                .output()
                .unwrap(),
        )
    };
    let args = ["--otel-traces-endpoint", endpoint];
    assert_eq!(upgrade(&args)["error"]["code"], "docker.missing");
    let saved = std::fs::read(&file).unwrap();
    let pending: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(pending["options"]["otel_traces_endpoint"], endpoint);
    assert_eq!(pending["node_stale"], true);
    assert_eq!(pending["active_slot"], "a");
    assert!(pending.get("previous").is_none());
    let config = dir.join("bifrost-config.json");
    let original = std::fs::read(&config).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&original).unwrap()["plugins"][0]["config"]["collector_url"],
        endpoint
    );
    assert_eq!(
        upgrade(&["--no-otel-traces"])["error"]["code"],
        "usage.invalid"
    );
    std::fs::remove_file(&config).unwrap();
    assert_eq!(upgrade(&[])["error"]["code"], "docker.missing");
    assert_eq!(std::fs::read(config).unwrap(), original);
    assert_eq!(std::fs::read(file).unwrap(), saved);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn upgrading_legacy_state_does_not_inherit_the_shell_collector() {
    let dir = temp("legacy-otel");
    installation(&dir, 1);
    let before = std::fs::read(dir.join("state.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_lgw"))
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "https://ignored.example.org")
        .env(
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
            "https://ignored.example.org/v1/traces",
        )
        .args([
            "--json",
            "--dir",
            dir.to_str().unwrap(),
            "upgrade",
            "--to",
            "0.1.0",
        ])
        .output()
        .unwrap();
    let v = object(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["changed"], false);
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), before);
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
    let (port, handle) = answers(1, status, body);
    (
        port,
        std::thread::spawn(move || handle.join().unwrap().remove(0)),
    )
}

/// A server that gives the same answer `count` times on one port, and returns the
/// requests it got.
fn answers(
    count: usize,
    status: u16,
    body: &'static str,
) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    answers_in_order(vec![(status, body); count])
}

fn answers_in_order(
    replies: Vec<(u16, &'static str)>,
) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        replies
            .into_iter()
            .map(|(status, body)| {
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
            })
            .collect()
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

/// A `/v1/models` answer of the gateway: one model for coding, one without tools, one
/// for embeddings only.
const MODELS: &str = r#"{"object":"list","data":[
  {"id":"qwen4:64k","object":"model","owned_by":"ollama","gateway":{"chat":true,"embeddings":false,"vision":true,"documents":false,"reasoning":true,"tools":true,"context_window":65536}},
  {"id":"plain","object":"model","owned_by":"ollama","gateway":{"chat":true,"embeddings":false,"vision":false,"documents":false,"reasoning":false,"tools":false,"context_window":4096}},
  {"id":"embed","object":"model","owned_by":"ollama","gateway":{"chat":false,"embeddings":true,"vision":false,"documents":false,"reasoning":false,"tools":false}}
]}"#;

const FAKE_KEY: &str = "lgw-fake-client-key";

/// `lgw` with its own home and `PATH`, as the person runs it.
fn lgw_as(home: &Path, path: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgw"))
        .args(args)
        .env("HOME", home)
        .env("PATH", path)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("lgw runs")
}

/// A person's folder: `home/`, the key in a private file, and in `fakebin/` a fake CLI
/// that writes down its arguments and environment in `$LGW_TEST_SEEN` instead of starting.
fn person(name: &str, executable: &str) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp(name);
    let key = dir.join("key");
    std::fs::write(&key, format!("{FAKE_KEY}\n")).unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::create_dir_all(dir.join("fakebin")).unwrap();
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let fake = dir.join("fakebin").join(executable);
    std::fs::write(
        &fake,
        "#!/bin/sh\n{ echo ARGS; for a in \"$@\"; do echo \"$a\"; done; echo ENV; env; } > \"$LGW_TEST_SEEN\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, key)
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn codes(v: &Value) -> Vec<&str> {
    v["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap())
        .collect()
}

#[test]
fn client_writes_launchers_that_keep_the_key_off_the_command_line() {
    // The CLI, its executable, and whether the key reaches the CLI's environment: only
    // where the CLI can neither read a file nor run a command for it.
    let cases = [
        ("claude-code", "claude", false),
        ("codex", "codex", true),
        ("aider", "aider", true),
        ("opencode", "opencode", false),
        ("pi", "pi", false),
    ];
    for (cli, executable, key_in_env) in cases {
        let (dir, key) = person(&format!("client-{cli}"), executable);
        let home = dir.join("home");
        let bin = home.join(".local/bin");
        let path = format!(
            "{}:{}:/usr/bin:/bin",
            dir.join("fakebin").display(),
            bin.display()
        );
        let (port, requests) = answers(2, 200, MODELS);
        let url = format!("http://127.0.0.1:{port}/v1/");
        let args = [
            "client",
            cli,
            "--json",
            "--key-file",
            key.to_str().unwrap(),
            "--url",
            &url,
        ];
        let v = object(&lgw_as(&home, &path, &args));
        assert_eq!(
            (&v["ok"], &v["changed"]),
            (&json!(true), &json!(true)),
            "{cli}: {v}"
        );
        assert!(!v.to_string().contains(FAKE_KEY), "{v}");
        assert!(codes(&v).is_empty(), "{v}");
        let r = &v["result"];
        assert_eq!(r["url"], format!("http://127.0.0.1:{port}"));
        assert_eq!(r["default_model"], "qwen4:64k");
        assert_eq!(
            r["models"].as_array().unwrap().len(),
            1,
            "only the one with tools"
        );
        assert_eq!(r["run"], format!("{executable}-gw"));
        assert_eq!(r["cli_found"], true);

        let launcher = PathBuf::from(r["launcher"].as_str().unwrap());
        assert_eq!(launcher, bin.join(format!("{executable}-gw")));
        assert_eq!(mode(&launcher), 0o700);
        let folder = PathBuf::from(r["config_dir"].as_str().unwrap());
        assert_eq!(folder, home.join(".config/lgw/clients").join(cli));
        for f in r["files"].as_array().unwrap() {
            let p = PathBuf::from(f["path"].as_str().unwrap());
            assert_eq!(f["changed"], true);
            if p != launcher {
                assert_eq!(mode(&p), 0o600, "{}", p.display());
            }
            assert!(!std::fs::read_to_string(&p).unwrap().contains(FAKE_KEY));
        }
        if folder.exists() {
            assert_eq!(mode(&folder), 0o700);
        }

        // Again, with the same answer: nothing changes.
        let again = object(&lgw_as(&home, &path, &args));
        assert_eq!(again["changed"], false, "{again}");
        assert!(
            again["result"]["files"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["changed"] == false)
        );
        for head in requests.join().unwrap() {
            let head = head.to_ascii_lowercase();
            assert!(head.starts_with("get /v1/models "), "{head}");
            assert!(head.contains(&format!("authorization: bearer {FAKE_KEY}")));
        }

        // The launcher starts the CLI with the person's arguments, never with the key, and
        // without a key of the person's that would come before the gateway's.
        let seen = dir.join("seen");
        let run = Command::new(&launcher)
            .args(["--flag", "two words"])
            .env("PATH", &path)
            .env("HOME", &home)
            .env("LGW_TEST_SEEN", &seen)
            .env("ANTHROPIC_API_KEY", "the-persons-own-key")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{cli}: {stderr}");
        let seen_text = std::fs::read_to_string(&seen).unwrap();
        let (args_part, env_part) = seen_text.split_once("\nENV\n").unwrap();
        assert!(
            args_part.ends_with("\n--flag\ntwo words"),
            "{cli}: {args_part}"
        );
        assert!(!args_part.contains(FAKE_KEY), "{cli}: {args_part}");
        assert_eq!(env_part.contains(FAKE_KEY), key_in_env, "{cli}: {env_part}");
        if cli == "claude-code" {
            assert!(!env_part.contains("the-persons-own-key"));
            let config = format!("CLAUDE_CONFIG_DIR={}", folder.join("home").display());
            assert!(env_part.lines().any(|l| l == config), "{env_part}");
            assert!(folder.join("home").is_dir());
        }

        // Without the key the launcher refuses, and the CLI does not start.
        std::fs::remove_file(&seen).unwrap();
        std::fs::write(&key, "").unwrap();
        let refused = Command::new(&launcher)
            .env("PATH", &path)
            .env("LGW_TEST_SEEN", &seen)
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(1), "{cli}");
        assert!(String::from_utf8_lossy(&refused.stderr).contains("la chiave del gateway"));
        assert!(!seen.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn client_never_overwrites_files_it_did_not_write() {
    let (dir, key) = person("client-conflict", "pi");
    let home = dir.join("home");
    let path = "/usr/bin:/bin";
    let bin = dir.join("bin");
    let config = dir.join("config");
    let run = |cli: &str, port: u16| {
        object(&lgw_as(
            &home,
            path,
            &[
                "client",
                cli,
                "--json",
                "--key-file",
                key.to_str().unwrap(),
                "--url",
                &format!("http://127.0.0.1:{port}"),
                "--model",
                "plain",
                "--bin-dir",
                bin.to_str().unwrap(),
                "--config-dir",
                config.to_str().unwrap(),
            ],
        ))
    };
    // A configuration of the person's in the folder lgw would write in.
    let theirs = config.join("pi/settings.json");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    std::fs::write(&theirs, "{\"theirs\": true}\n").unwrap();
    let (port, _r) = one_answer(200, MODELS);
    let v = run("pi", port);
    assert_eq!(v["error"]["code"], "client.file_conflict", "{v}");
    assert_eq!(v["exit_code"], 6);
    assert_eq!(v["error"]["details"]["file"], theirs.display().to_string());
    assert_eq!(codes(&v), ["client.small_context"], "plain has 4096 tokens");
    assert_eq!(
        std::fs::read_to_string(&theirs).unwrap(),
        "{\"theirs\": true}\n"
    );
    assert!(!bin.exists() && !config.join("pi/models.json").exists());

    // A command of the person's with the launcher's name.
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("codex-gw"), "#!/bin/sh\necho mine\n").unwrap();
    let (port, _r) = one_answer(200, MODELS);
    let v = run("codex", port);
    assert_eq!(v["error"]["code"], "client.file_conflict", "{v}");
    assert_eq!(
        v["error"]["details"]["file"],
        bin.join("codex-gw").display().to_string()
    );
    assert_eq!(
        std::fs::read_to_string(bin.join("codex-gw")).unwrap(),
        "#!/bin/sh\necho mine\n"
    );

    // Neither the CLI nor the folder of the launcher on PATH: it works, and says so.
    let (port, _r) = one_answer(200, MODELS);
    let v = run("aider", port);
    assert_eq!(v["ok"], true, "{v}");
    let mut warnings = codes(&v);
    warnings.sort();
    assert_eq!(
        warnings,
        [
            "client.bin_dir_not_in_path",
            "client.cli_missing",
            "client.small_context"
        ]
    );
    assert_eq!(v["result"]["cli_found"], false);
    assert_eq!(
        v["result"]["run"],
        bin.join("aider-gw").display().to_string()
    );
    assert_eq!(v["result"]["default_model"], "plain");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn client_checks_key_url_and_models_before_writing_anything() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, key) = person("client-refusals", "pi");
    let home = dir.join("home");
    let k = key.to_str().unwrap().to_string();
    let attempt = |extra: &[&str]| {
        let mut args = vec!["client", "pi", "--json", "--key-file", &k];
        args.extend_from_slice(extra);
        object(&lgw_as(&home, "/usr/bin:/bin", &args))
    };
    let error = |v: &Value| {
        (
            v["error"]["code"].as_str().map(str::to_string),
            v["exit_code"].as_i64(),
        )
    };

    // No URL and no installation to take it from.
    let empty = dir.join("no-install");
    let v = attempt(&["--dir", empty.to_str().unwrap()]);
    assert_eq!(
        error(&v),
        (Some("usage.option_missing".into()), Some(2)),
        "{v}"
    );
    assert_eq!(v["error"]["details"]["option"], "--url");

    let v = attempt(&["--url", "ftp://127.0.0.1"]);
    assert_eq!(error(&v), (Some("usage.invalid".into()), Some(2)), "{v}");

    // The key readable by others: refused before any request.
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let v = attempt(&["--url", "http://127.0.0.1:1"]);
    assert_eq!(
        error(&v),
        (Some("secret.file_exposed".into()), Some(2)),
        "{v}"
    );
    assert_eq!(v["error"]["details"]["file"], key.display().to_string());
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();

    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let v = attempt(&["--url", &format!("http://127.0.0.1:{closed}")]);
    assert_eq!(
        error(&v),
        (Some("client.unreachable".into()), Some(4)),
        "{v}"
    );
    assert_eq!(
        v["error"]["details"]["url"],
        format!("http://127.0.0.1:{closed}")
    );

    let (port, _r) = one_answer(401, r#"{"error":{"message":"invalid key"}}"#);
    let v = attempt(&["--url", &format!("http://127.0.0.1:{port}")]);
    assert_eq!(
        error(&v),
        (Some("client.unauthorized".into()), Some(4)),
        "{v}"
    );

    // Something else answering on that port: an OpenAI-like list without our field.
    let (port, _r) = one_answer(
        200,
        r#"{"object":"list","data":[{"id":"x","object":"model"}]}"#,
    );
    let v = attempt(&["--url", &format!("http://127.0.0.1:{port}")]);
    assert_eq!(
        error(&v),
        (Some("client.unreachable".into()), Some(4)),
        "{v}"
    );

    let (port, _r) = one_answer(200, MODELS);
    let v = attempt(&[
        "--url",
        &format!("http://127.0.0.1:{port}"),
        "--model",
        "embed",
    ]);
    assert_eq!(
        error(&v),
        (Some("client.model_unknown".into()), Some(2)),
        "{v}"
    );
    assert_eq!(v["error"]["details"]["model"], "embed");

    let (port, _r) = one_answer(
        200,
        r#"{"object":"list","data":[{"id":"plain","object":"model","gateway":{"chat":true,"tools":false}}]}"#,
    );
    let v = attempt(&["--url", &format!("http://127.0.0.1:{port}")]);
    assert_eq!(error(&v), (Some("client.no_models".into()), Some(4)), "{v}");

    assert!(!home.join(".local").exists() && !home.join(".config").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn client_gives_mcp_servers_only_after_trying_them() {
    const HELLO: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"github","version":"0.1"}}}"#;
    let (dir, key) = person("client-mcp", "claude");
    let home = dir.join("home");
    let fakebin = dir.join("fakebin");
    let path = format!("{}:/usr/bin:/bin", fakebin.display());
    let k = key.to_str().unwrap().to_string();
    let attempt = |cli: &str, port: u16, servers: &[&str]| {
        let url = format!("http://127.0.0.1:{port}");
        let mut args = vec!["client", cli, "--json", "--key-file", &k, "--url", &url];
        for s in servers {
            args.extend_from_slice(&["--mcp-server", s]);
        }
        object(&lgw_as(&home, &path, &args))
    };

    // The other CLIs: refused before any request.
    for cli in ["aider", "opencode", "pi"] {
        let v = attempt(cli, 1, &["github"]);
        assert_eq!(v["error"]["code"], "usage.invalid", "{v}");
    }
    // Not there for this key, or a gateway that has never heard of MCP.
    let (port, _r) = answers_in_order(vec![(200, MODELS), (404, "{}")]);
    let v = attempt("claude-code", port, &["github"]);
    assert_eq!(v["error"]["code"], "client.mcp_server_unknown", "{v}");
    assert_eq!(v["exit_code"], 2);
    assert_eq!(v["error"]["details"]["server"], "github");
    // A name that cannot exist never becomes part of an address.
    let (port, _r) = one_answer(200, MODELS);
    let v = attempt("codex", port, &["../v1/models"]);
    assert_eq!(v["error"]["code"], "client.mcp_server_unknown", "{v}");
    // Something else answering.
    let (port, _r) = answers_in_order(vec![(200, MODELS), (200, "{}")]);
    let v = attempt("codex", port, &["github"]);
    assert_eq!(v["error"]["code"], "client.unreachable", "{v}");
    assert!(!home.join(".local").exists() && !home.join(".config").exists());

    // Named twice, tried and written once.
    let (port, requests) = answers_in_order(vec![(200, MODELS), (200, HELLO)]);
    let v = attempt("claude-code", port, &["github", "github"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["mcp_servers"], json!(["github"]));
    let tried = requests.join().unwrap().remove(1);
    assert!(tried.starts_with("POST /mcp/github "), "{tried}");
    assert!(tried.contains(r#""method":"initialize""#), "{tried}");
    let folder = PathBuf::from(v["result"]["config_dir"].as_str().unwrap());
    let text = std::fs::read_to_string(folder.join("mcp.json")).unwrap();
    assert!(!text.contains(FAKE_KEY));

    // What Claude Code would run for the headers gives the key as it is in the file.
    let mcp: Value = serde_json::from_str(&text).unwrap();
    let helper = mcp["mcpServers"]["github"]["headersHelper"]
        .as_str()
        .unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", helper])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"Authorization": format!("Bearer {FAKE_KEY}")})
    );
    let seen = dir.join("seen");
    let run = Command::new(v["result"]["launcher"].as_str().unwrap())
        .args(["-p", "hello"])
        .env("PATH", &path)
        .env("HOME", &home)
        .env("LGW_TEST_SEEN", &seen)
        .output()
        .unwrap();
    assert!(run.status.success());
    let seen = std::fs::read_to_string(&seen).unwrap();
    let start = format!(
        "ARGS\n--mcp-config\n{}\n--settings\n",
        folder.join("mcp.json").display()
    );
    assert!(seen.starts_with(&start), "{seen}");

    // Without the option the servers go away.
    let (port, _r) = one_answer(200, MODELS);
    let v = attempt("claude-code", port, &[]);
    assert_eq!(
        (&v["ok"], &v["changed"]),
        (&json!(true), &json!(true)),
        "{v}"
    );
    assert!(v["result"].get("mcp_servers").is_none());
    assert!(
        !std::fs::read_to_string(folder.join("mcp.json"))
            .unwrap()
            .contains("github")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// `lgw` with a document on stdin.
fn lgw_with_stdin(args: &[&str], input: &str) -> Output {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgw"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lgw runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn field_reads_a_saved_response_one_value_at_a_time() {
    let test = r#"{"ok":true,"catalog":[{"id":"qwen4:64k","capabilities":{"tools":true}},{"id":"embed","capabilities":{"embeddings":true}}]}"#;
    // As the guide reads it: the ids until the end of the array.
    let mut ids = Vec::new();
    for i in 0.. {
        let out = lgw_with_stdin(&["field", &format!("/catalog/{i}/id")], test);
        if !out.status.success() {
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            assert!(String::from_utf8_lossy(&out.stderr).contains("field.missing"));
            break;
        }
        ids.push(String::from_utf8(out.stdout).unwrap());
    }
    assert_eq!(ids, ["qwen4:64k\n", "embed\n"]);
    let v = object(&lgw_with_stdin(
        &["field", "/catalog/0/capabilities", "--json"],
        test,
    ));
    assert_eq!(v["result"]["value"], json!({"tools": true}));
    let v = object(&lgw_with_stdin(&["field", "/nope", "--json"], test));
    assert_eq!(v["error"]["code"], "field.missing");
    let v = object(&lgw_with_stdin(&["field", "/ok", "--json"], "<html>"));
    assert_eq!(v["error"]["code"], "usage.invalid");
}

const RECEIPT_KEYS: &str = include_str!("../../../spec/fixtures/receipt/0.1/keys.json");
const RECEIPTS: &str = include_str!("../../../spec/fixtures/receipt/0.1/receipts.json");
const ISSUER: &str = "https://gateway.example.com";

fn receipt_vectors() -> Vec<Value> {
    let doc: Value = serde_json::from_str(RECEIPTS).unwrap();
    doc["vectors"].as_array().unwrap().clone()
}

fn receipt_vector(name: &str) -> Value {
    receipt_vectors()
        .into_iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("no vector {name}"))
}

/// Runs `lgw receipt verify` on `receipt`, with the key set of the fixtures and `options`.
fn verify_receipt(dir: &Path, receipt: &str, options: &[&str]) -> Output {
    let (file, keys) = (dir.join("receipt.jws"), dir.join("keys.json"));
    std::fs::write(&file, receipt).unwrap();
    std::fs::write(&keys, RECEIPT_KEYS).unwrap();
    let mut args = vec!["--json", "receipt", "verify", file.to_str().unwrap()];
    args.extend(["--keys", keys.to_str().unwrap()]);
    args.extend(options);
    lgw(&args)
}

#[test]
fn every_receipt_vector_gets_the_answer_of_the_reference() {
    let dir = temp("receipt-vectors");
    let vectors = receipt_vectors();
    assert!(vectors.len() >= 36);
    for v in vectors {
        let c = &v["conditions"];
        let body = dir.join("body.json");
        let mut options = Vec::new();
        if let Some(issuer) = c["issuer"].as_str() {
            options.extend(["--issuer", issuer]);
        }
        if let Some(text) = c["body"].as_str() {
            std::fs::write(&body, text).unwrap();
            options.extend(["--body", body.to_str().unwrap()]);
            options.extend(["--salt", c["salt"].as_str().unwrap()]);
        }
        if c["require_local"] == true {
            options.push("--require-local");
        }
        let out = object(&verify_receipt(
            &dir,
            v["receipt"].as_str().unwrap(),
            &options,
        ));
        let (name, error) = (&v["name"], &out["error"]);
        assert_eq!(out["changed"], false, "{name}");
        match v["reason"].as_str() {
            None => assert_eq!(out["ok"], true, "{name}: {out}"),
            Some("unknown_key") => assert_eq!(error["code"], "receipt.key_unknown", "{name}"),
            Some(unmet @ ("issuer" | "body" | "no_attempts" | "not_local")) => {
                let condition = match unmet {
                    "no_attempts" | "not_local" => "local",
                    same => same,
                };
                assert_eq!(error["code"], "receipt.condition_unmet", "{name}");
                assert_eq!(error["details"]["conditions"], json!([condition]), "{name}");
            }
            Some(reason) => {
                assert_eq!(error["code"], "receipt.invalid", "{name}");
                assert_eq!(error["details"]["reason"], reason, "{name}");
                assert!(out.get("result").is_none(), "{name}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The examples of the contract are what the binary says, word for word.
#[test]
fn the_receipt_examples_of_the_contract_are_the_real_output() {
    let dir = temp("receipt-examples");
    let met = receipt_vector("valid, every condition met");
    let body = dir.join("body.json");
    std::fs::write(&body, met["conditions"]["body"].as_str().unwrap()).unwrap();
    let every = [
        "--issuer",
        ISSUER,
        "--body",
        body.to_str().unwrap(),
        "--salt",
        met["conditions"]["salt"].as_str().unwrap(),
        "--require-local",
    ];
    let cases: [(&str, &str, &[&str]); 3] = [
        (
            include_str!("../../../spec/fixtures/lgw/0.1/receipt-verify.json"),
            "valid, with every optional claim",
            &every,
        ),
        (
            include_str!("../../../spec/fixtures/lgw/0.1/receipt-verify-not-local.json"),
            "a destination that is not local",
            &["--require-local"],
        ),
        (
            include_str!("../../../spec/fixtures/lgw/0.1/receipt-verify-invalid.json"),
            "local changed after signing",
            &[],
        ),
    ];
    for (example, vector, options) in cases {
        let receipt = receipt_vector(vector);
        let out = object(&verify_receipt(
            &dir,
            receipt["receipt"].as_str().unwrap(),
            options,
        ));
        let mut example: Value = serde_json::from_str(example).unwrap();
        example["lgw_version"] = out["lgw_version"].clone();
        assert_eq!(out, example, "{vector}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_receipt_answers_every_condition_and_says_what_its_key_is() {
    let dir = temp("receipt-conditions");
    let away = receipt_vector("a destination that is not local");
    let away = away["receipt"].as_str().unwrap();
    let met = receipt_vector("valid, every condition met");
    let body = dir.join("body.json");
    std::fs::write(&body, met["conditions"]["body"].as_str().unwrap()).unwrap();
    // After a condition that is not met the others are still checked. White space around
    // the receipt does not count.
    let options = [
        "--require-local",
        "--issuer",
        "https://other.example.com",
        "--body",
        body.to_str().unwrap(),
        "--salt",
        met["conditions"]["salt"].as_str().unwrap(),
    ];
    let out = object(&verify_receipt(&dir, &format!("\n {away}\r\n"), &options));
    assert_eq!(
        out["result"]["conditions"],
        json!([{"name": "issuer", "met": false}, {"name": "body", "met": true}, {"name": "local", "met": false}])
    );
    assert_eq!(
        out["error"]["details"]["conditions"],
        json!(["issuer", "local"])
    );
    let message = out["error"]["message"].as_str().unwrap();
    assert!(message.contains(ISSUER) && message.contains("https://other.example.com"));

    // Nothing asked: genuine, and that is all.
    let out = object(&verify_receipt(&dir, away, &[]));
    assert_eq!(out["result"]["conditions"], json!([]));
    assert_eq!(out["result"]["key_status"], "active");
    assert!(out["result"].get("retired_at").is_none());

    // A rotation does not take value away from the receipts of before.
    let before = receipt_vector("valid, signed before the key was retired");
    let out = object(&verify_receipt(
        &dir,
        before["receipt"].as_str().unwrap(),
        &[],
    ));
    assert_eq!(out["result"]["key_status"], "retired");
    assert_eq!(out["result"]["retired_at"], "2026-12-29T09:00:00Z");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn receipt_files_and_options_that_cannot_be_used_have_their_own_codes() {
    let dir = temp("receipt-errors");
    let valid = receipt_vector("valid");
    let valid = valid["receipt"].as_str().unwrap();
    let body = dir.join("body.json");
    std::fs::write(&body, "{}").unwrap();
    let body = body.to_str().unwrap();
    let missing = dir.join("missing");
    let missing = missing.to_str().unwrap();
    // A salt may start with a dash; one that was cut is not "another document".
    let dash = format!("-{}", "A".repeat(42));

    let cases: [(&[&str], &str, Value); 6] = [
        (
            &["--body", body],
            "usage.option_missing",
            json!({"option": "--salt"}),
        ),
        (
            &["--salt", &dash],
            "usage.option_missing",
            json!({"option": "--body"}),
        ),
        (
            &["--body", body, "--salt", "cut"],
            "usage.invalid",
            Value::Null,
        ),
        (
            &["--body", missing, "--salt", &dash],
            "receipt.file_unreadable",
            json!({"file": missing}),
        ),
        (
            &["--body", body, "--salt", &dash],
            "receipt.condition_unmet",
            json!({"conditions": ["body"]}),
        ),
        (&["--body"], "usage.invalid", Value::Null),
    ];
    for (options, code, details) in cases {
        let out = object(&verify_receipt(&dir, valid, options));
        assert_eq!(out["command"], "receipt verify", "{options:?}");
        assert_eq!(out["error"]["code"], code, "{options:?}");
        if !details.is_null() {
            assert_eq!(out["error"]["details"], details, "{options:?}");
        }
    }

    let keys = dir.join("keys.json");
    let keys = keys.to_str().unwrap();
    let out = object(&lgw(&[
        "--json", "receipt", "verify", missing, "--keys", keys,
    ]));
    assert_eq!(out["error"]["code"], "receipt.file_unreadable");
    // Nothing to verify, or nothing to verify with.
    for args in [&["receipt"][..], &["receipt", "verify", missing]] {
        let out = object(&lgw(&[&["--json"], args].concat()));
        assert_eq!(out["command"], "receipt verify", "{args:?}");
        assert_eq!(out["error"]["code"], "usage.invalid", "{args:?}");
    }

    // Not a key set: a missing file, a page of a proxy, a set with a wrong name for a key.
    // By mistake it could hold a private key, so the output never quotes it.
    let private = json!({"keys": [{"kty": "OKP", "crv": "Ed25519", "use": "sig", "d": "PRIVATE"}]});
    let not_keys = dir.join("not-keys.json");
    let receipt = dir.join("receipt.jws");
    for text in [
        None,
        Some("<html>".to_string()),
        Some(private.to_string()),
        Some(RECEIPT_KEYS.replacen("\"kid\": \"V", "\"kid\": \"W", 1)),
    ] {
        if let Some(text) = &text {
            std::fs::write(&not_keys, text).unwrap();
        }
        let out = lgw(&[
            "--json",
            "receipt",
            "verify",
            receipt.to_str().unwrap(),
            "--keys",
            not_keys.to_str().unwrap(),
        ]);
        let v = object(&out);
        assert_eq!(v["error"]["code"], "receipt.keys_invalid", "{text:?}");
        assert_eq!(v["error"]["details"]["file"], not_keys.to_str().unwrap());
        let said = [out.stdout, out.stderr].concat();
        assert!(!String::from_utf8_lossy(&said).contains("PRIVATE"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_receipt_for_people_says_what_it_proves_and_what_it_does_not() {
    let dir = temp("receipt-text");
    let (file, keys) = (dir.join("receipt.jws"), dir.join("keys.json"));
    std::fs::write(&keys, RECEIPT_KEYS).unwrap();
    let text = |name: &str, options: &[&str]| {
        let v = receipt_vector(name);
        std::fs::write(&file, v["receipt"].as_str().unwrap()).unwrap();
        let mut args = vec!["receipt", "verify", file.to_str().unwrap()];
        args.extend(["--keys", keys.to_str().unwrap()]);
        args.extend(options);
        let out = lgw(&args);
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let (out, err) = text("valid, with every optional claim", &[]);
    assert!(out.starts_with("Ricevuta autentica"), "{out}");
    for said in [
        ISSUER,
        "req_01JG2K8W3N5P, 2026-12-30T09:00:00Z",
        "2 destinazioni, tutte locali",
        "parameter_dropped:generation.seed",
        "Nessuna condizione chiesta",
    ] {
        assert!(out.contains(said), "{said} in {out}");
    }
    assert_eq!(err, "");
    let (out, _) = text("valid, a request of the console chat has no key", &[]);
    assert!(out.contains("chat della console"), "{out}");
    let (out, _) = text("valid, warnings cut at 2048 characters", &[]);
    assert!(out.contains(", altri "), "{out}");
    let (out, err) = text("no destination at all", &["--require-local"]);
    assert!(out.contains("Condizioni chieste: local no"), "{out}");
    assert!(err.contains("non è andata a nessuna destinazione"), "{err}");
    // Nothing of a receipt that is not genuine is shown.
    let (out, err) = text("local changed after signing", &[]);
    assert_eq!(out, "");
    assert!(
        err.contains("receipt.invalid") && !err.contains("req_"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The model picked in Codex's /model, which Codex saves in the launcher's folder, starts
/// the next session while the gateway still has it; and the launcher an older lgw wrote
/// with another name goes.
#[test]
fn codex_keeps_the_picked_model_and_the_old_launcher_goes() {
    let (dir, key) = person("client-codex-pick", "codex");
    let home = dir.join("home");
    let bin = home.join(".local/bin");
    let path = format!("{}:/usr/bin:/bin", dir.join("fakebin").display());
    std::fs::create_dir_all(&bin).unwrap();
    let old = bin.join("codex-lgw");
    std::fs::write(&old, "#!/bin/sh\n# Written by lgw client\n").unwrap();
    let (port, _r) = one_answer(200, MODELS);
    let url = format!("http://127.0.0.1:{port}");
    let key = key.to_str().unwrap();
    let args = [
        "client",
        "codex",
        "--json",
        "--key-file",
        key,
        "--url",
        &url,
        "--model",
        "qwen4:64k",
        "--model",
        "plain",
    ];
    let v = object(&lgw_as(&home, &path, &args));
    assert_eq!(
        v["result"]["removed_launcher"],
        old.display().to_string(),
        "{v}"
    );
    assert!(!old.exists());

    let folder = PathBuf::from(v["result"]["config_dir"].as_str().unwrap());
    let seen = dir.join("seen");
    let started_with = |config: &str| {
        std::fs::write(folder.join("home/config.toml"), config).unwrap();
        let run = Command::new(bin.join("codex-gw"))
            .env("PATH", &path)
            .env("LGW_TEST_SEEN", &seen)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let text = std::fs::read_to_string(&seen).unwrap();
        text.lines()
            .find(|l| l.starts_with("model="))
            .unwrap()
            .to_string()
    };
    assert_eq!(started_with(""), "model=\"qwen4:64k\"");
    assert_eq!(started_with("model = \"plain\"\n"), "model=\"plain\"");
    // A model the gateway no longer has, and a `model` that is not the top-level one.
    assert_eq!(started_with("model = \"gone\"\n"), "model=\"qwen4:64k\"");
    assert_eq!(
        started_with("[x]\nmodel = \"plain\"\n"),
        "model=\"qwen4:64k\""
    );
    std::fs::remove_dir_all(dir).unwrap();
}
