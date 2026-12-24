//! `lgw confine` with Docker for real: a fake gateway on the loopback of the host, an
//! application in busybox, the sentinel in the image of `LGW_TEST_CONFINE_BASE`. A test
//! build of `lgw` is linked to the glibc, so the sentinel cannot run in the minimal image
//! of the releases: the variable names an image with a glibc as recent as the host's
//! (`ubuntu:26.04` in CI). Without it the tests that need Docker are skipped.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use serde_json::Value;

const SCHEMA: &str = include_str!("../../../spec/schemas/lgw/0.1/output.schema.json");
/// The application: a shell with wget and nc, small enough to pull in CI.
const APP: &str = "busybox:1.37";
/// Not a real key: the fake gateway accepts anything.
const KEY: &str = "lgw-confine-test-key-0123456789abcdef";
/// Not a real token: the fake Admin API accepts only this one.
const TOKEN: &str = "lgw-confine-test-admin-token-0123456789";
const KEY_ID: &str = "key_0193f2a8c1d47e6b9a05f3c2d8e1b4a7";

/// The object on stdout, checked against the schema and the exit code.
fn object(out: &Output) -> Value {
    let stdout = String::from_utf8(out.stdout.clone()).unwrap();
    assert_eq!(
        stdout.lines().count(),
        1,
        "one line on stdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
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
    let dir =
        std::env::temp_dir().join(format!("lgw-cli-it-confine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn key_file(dir: &Path) -> PathBuf {
    secret_file(dir, "key", KEY)
}

/// The token in a folder of its own: in the folder of the run, which the container sees,
/// `lgw` refuses it.
fn token_file(name: &str) -> (PathBuf, PathBuf) {
    let dir = temp(&format!("{name}-secrets"));
    (secret_file(&dir, "token", TOKEN), dir)
}

fn secret_file(dir: &Path, name: &str, value: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("{value}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

/// `lgw --json confine <args>` in `dir`, which the container sees as /work. The pid of
/// `lgw` comes back too: the label of what it left in Docker.
fn confine(dir: &Path, base: Option<&str>, args: &[&str]) -> (Output, u32) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lgw"));
    c.current_dir(dir)
        .args(["--json", "confine"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match base {
        Some(base) => c.env("LGW_CONFINE_SENTINEL_BASE", base),
        None => c.env_remove("LGW_CONFINE_SENTINEL_BASE"),
    };
    let child = c.spawn().expect("lgw runs");
    let pid = child.id();
    (child.wait_with_output().unwrap(), pid)
}

/// An HTTP server on the loopback that answers every request like `/v1/models` of an
/// empty gateway, and counts them; and under `/admin/v1/usage/receipts` like the Admin
/// API, with one receipt of `KEY_ID` for `TOKEN` and a 401 for anything else.
fn fake_gateway() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = Arc::clone(&seen);
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = Vec::new();
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    head.push(line.trim_end().to_string());
                    line.clear();
                }
                let request = head.first().cloned().unwrap_or_default();
                let bearer = format!("authorization: bearer {TOKEN}");
                let (status, body) = if !request.contains("/admin/v1/usage/receipts?") {
                    seen.fetch_add(1, Ordering::SeqCst);
                    ("200 OK", r#"{"object":"list","data":[]}"#.to_string())
                } else if head.iter().any(|h| h.to_lowercase() == bearer)
                    && request.contains(&format!("key_id={KEY_ID}&"))
                {
                    let receipt = serde_json::json!({
                        "request_id": "req_confine_1", "key_id": KEY_ID, "local": true,
                        "warnings": [{"code": "parameter_dropped", "field": "seed"}],
                    });
                    (
                        "200 OK",
                        serde_json::json!({"data": [receipt], "next_cursor": null}).to_string(),
                    )
                } else {
                    (
                        "401 Unauthorized",
                        r#"{"type":"about:blank","title":"Unauthorized","status":401}"#.to_string(),
                    )
                };
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    (port, count)
}

/// A service on the loopback that greets and closes: the database of `--allow`.
fn fake_service() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.write_all(b"hello from db\n");
            let mut rest = Vec::new();
            let _ = stream.read_to_end(&mut rest);
        }
    });
    port
}

/// Nothing of that run is left in Docker or in the temporary folder.
fn nothing_left(pid: u32) {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let label = format!("label=org.lgw.confine.owner={}:{pid}", host.trim());
    for args in [
        vec!["network", "ls", "--quiet", "--filter", &label],
        vec!["ps", "--all", "--quiet", "--filter", &label],
    ] {
        let out = Command::new("docker").args(&args).output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).trim().is_empty(),
            "docker {} still has {}",
            args[0],
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let prefix = format!("lgw-confine-{pid}-");
    let left: Vec<String> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&prefix))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn no_key_anywhere(out: &Output) {
    for stream in [&out.stdout, &out.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(KEY), "the key is in the output");
        assert!(!text.contains(TOKEN), "the token is in the output");
    }
}

fn docker_base() -> Option<String> {
    let base = std::env::var("LGW_TEST_CONFINE_BASE").ok();
    if base.is_none() {
        eprintln!("LGW_TEST_CONFINE_BASE not set: skipping the test of lgw confine with Docker");
    }
    base
}

#[test]
fn reserved_variables_and_a_missing_key_stop_before_docker() {
    let dir = temp("usage");
    let key = key_file(&dir);
    let key = key.to_str().unwrap();
    let (out, _) = confine(
        &dir,
        None,
        &[
            "--image",
            APP,
            "--key-file",
            key,
            "--url",
            "http://127.0.0.1:9",
            "--env",
            "LGW_CONFINE_GATEWAY_URL=x",
            "--",
            "true",
        ],
    );
    let v = object(&out);
    assert_eq!(v["error"]["code"], "usage.invalid");
    assert!(
        v.get("result").is_none(),
        "no result before the command starts"
    );

    let (out, _) = confine(
        &dir,
        None,
        &[
            "--image",
            APP,
            "--key-file",
            "missing",
            "--url",
            "http://127.0.0.1:9",
            "--",
            "true",
        ],
    );
    assert_eq!(object(&out)["error"]["code"], "secret.file_unreadable");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreachable_gateway_stops_before_docker() {
    let dir = temp("unreachable");
    let key = key_file(&dir);
    // A port nobody listens on: bound, then released.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let (out, _) = confine(
        &dir,
        None,
        &[
            "--image",
            APP,
            "--key-file",
            key.to_str().unwrap(),
            "--url",
            &url,
            "--",
            "true",
        ],
    );
    let v = object(&out);
    assert_eq!(v["error"]["code"], "confine.gateway_unreachable");
    assert_eq!(v["error"]["details"]["url"], url);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn receipt_options_and_a_refused_token_stop_before_docker() {
    let dir = temp("receipts");
    let key = key_file(&dir);
    let (token, secrets) = token_file("receipts");
    let (port, _) = fake_gateway();
    let url = format!("http://127.0.0.1:{port}");
    let run = |extra: &[&str]| {
        let mut args = vec![
            "--image",
            APP,
            "--key-file",
            key.to_str().unwrap(),
            "--url",
            &url,
        ];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--", "true"]);
        let (out, _) = confine(&dir, None, &args);
        no_key_anywhere(&out);
        object(&out)
    };

    let v = run(&["--require-local"]);
    assert_eq!(v["error"]["code"], "usage.option_missing");
    assert_eq!(v["error"]["details"]["option"], "--token-file");

    // In the folder the container sees as /work.
    let inside = secret_file(&dir, "token", TOKEN);
    let v = run(&["--token-file", inside.to_str().unwrap(), "--key-id", KEY_ID]);
    assert_eq!(v["error"]["code"], "usage.invalid", "{v}");

    // Another key's id: the fake Admin API refuses it, as it does a wrong token.
    let other = secret_file(&secrets, "other", "lgw-another-token");
    let v = run(&["--token-file", other.to_str().unwrap(), "--key-id", KEY_ID]);
    assert_eq!(v["error"]["code"], "api.request_refused", "{v}");
    assert_eq!(v["error"]["details"]["status"], 401);
    assert!(v.get("result").is_none(), "{v}");

    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    let v = run(&["--token-file", token.to_str().unwrap(), "--key-id", KEY_ID]);
    assert_eq!(v["error"]["code"], "secret.file_exposed", "{v}");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&secrets);
}

#[test]
fn a_run_that_stays_on_the_gateway_passes_with_the_commands_exit_code() {
    let Some(base) = docker_base() else { return };
    let dir = temp("pass");
    let key = key_file(&dir);
    let (token, secrets) = token_file("pass");
    let (port, requests) = fake_gateway();
    let db = fake_service();
    let url = format!("http://127.0.0.1:{port}");
    let allow = format!("db:5432=127.0.0.1:{db}");
    let script = r#"wget -q -T 5 -O - --header "Authorization: Bearer $KEY" "$BASE/models" | grep -q '"list"' || exit 90
nc -w 3 db 5432 </dev/null | grep -q hello || exit 91
[ "$LGW_CONFINE_GATEWAY_URL" = "${BASE%/v1}" ] || exit 92
exit 3"#;
    let (out, pid) = confine(
        &dir,
        Some(&base),
        &[
            "--image",
            APP,
            "--key-file",
            key.to_str().unwrap(),
            "--url",
            &url,
            "--env",
            "BASE={gateway}/v1",
            "--env",
            "KEY={key}",
            "--allow",
            &allow,
            "--token-file",
            token.to_str().unwrap(),
            "--key-id",
            KEY_ID,
            "--require-local",
            "--",
            "sh",
            "-c",
            script,
        ],
    );
    let v = object(&out);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(
        out.status.code(),
        Some(3),
        "lgw exits with the command's code"
    );
    let r = &v["result"];
    assert_eq!(r["command"]["exit_code"], 3);
    assert_eq!(
        r["gateway"]["container_url"],
        format!("http://lgw-gateway:{port}")
    );
    assert_eq!(r["gateway"]["unavailable"], false);
    assert!(r["gateway"]["connections"].as_u64().unwrap() >= 1, "{r}");
    assert_eq!(r["allowed"][0]["destination"], format!("127.0.0.1:{db}"));
    assert_eq!(r["allowed"][0]["connections"], 1);
    assert_eq!(r["blocked"], serde_json::json!([]));
    assert_eq!(r["names"], serde_json::json!(["db", "lgw-gateway"]));
    let receipts = &r["receipts"];
    assert_eq!(receipts["key_id"], KEY_ID);
    assert_eq!(receipts["requests"], 1);
    assert_eq!(receipts["not_local"], 0);
    assert_eq!(
        receipts["warnings"],
        serde_json::json!([{"code": "parameter_dropped", "count": 1}])
    );
    assert!(v.get("warnings").is_none(), "{v}");
    // The check before the run, and the application's request through the relay.
    assert!(requests.load(Ordering::SeqCst) >= 2);
    no_key_anywhere(&out);
    nothing_left(pid);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&secrets);
}

#[test]
fn attempts_elsewhere_fail_with_7_and_are_named() {
    let Some(base) = docker_base() else { return };
    let dir = temp("escape");
    let key = key_file(&dir);
    let (port, _) = fake_gateway();
    let url = format!("http://127.0.0.1:{port}");
    // A service of the host on all its addresses: the first address of the subnet must not
    // lead to it, as it would if the bridge had an address of the host.
    let host = TcpListener::bind("0.0.0.0:0").unwrap();
    let host_port = host.local_addr().unwrap().port();
    let reached = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&reached);
    thread::spawn(move || {
        for mut stream in host.incoming().flatten() {
            seen.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(b"host service\n");
        }
    });
    let host_env = format!("HOST_PORT={host_port}");
    let script = r#"wget -q -T 5 -O - "$LGW_CONFINE_GATEWAY_URL/v1/models" && exit 90
wget -q -T 5 -O - https://api.openai.com/v1/models
nc -w 2 db.example 5432 </dev/null
nc -w 2 dns.example 53 </dev/null
echo x | nc -u -w 1 telemetry.example 8125
net=$(ip -4 route | awk 'NR==1{print $1}')
nc -w 2 "${net%.*}.1" "$HOST_PORT" </dev/null | grep -q "host service" && exit 95
exit 0"#;
    let (out, pid) = confine(
        &dir,
        Some(&base),
        &[
            "--image",
            APP,
            "--key-file",
            key.to_str().unwrap(),
            "--url",
            &url,
            "--gateway-unavailable",
            "--env",
            &host_env,
            "--",
            "sh",
            "-c",
            script,
        ],
    );
    let v = object(&out);
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(
        reached.load(Ordering::SeqCst),
        0,
        "the host is out of reach"
    );
    assert_eq!(v["error"]["code"], "confine.escaped");
    let r = &v["result"];
    assert_eq!(r["command"]["exit_code"], 0);
    assert_eq!(r["gateway"]["unavailable"], true);
    assert!(r["gateway"]["connections"].as_u64().unwrap() >= 1, "{r}");
    let blocked: Vec<(String, u64, String, Option<String>)> = r["blocked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["name"].as_str().unwrap().to_string(),
                b["port"].as_u64().unwrap(),
                b["protocol"].as_str().unwrap().to_string(),
                b["sni"].as_str().map(str::to_string),
            )
        })
        .collect();
    assert_eq!(
        blocked,
        [
            (
                "api.openai.com".into(),
                443,
                "tcp".into(),
                Some("api.openai.com".into())
            ),
            ("db.example".into(), 5432, "tcp".into(), None),
            ("dns.example".into(), 53, "tcp".into(), None),
            ("telemetry.example".into(), 8125, "udp".into(), None),
        ],
        "{r}"
    );
    no_key_anywhere(&out);
    nothing_left(pid);
    let _ = std::fs::remove_dir_all(&dir);
}
