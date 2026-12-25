//! `lgw api`: one call to the Admin API with the token of the installation, read from
//! `secrets/` and never shown (docs/spec/lgw.md, "`lgw api` e i segreti").
//!
//! - Secrets going in come from files, at a JSON pointer of the body (`--secret-in`).
//! - Secrets coming out are the string fields named `secret` or `token`: the Admin API
//!   marks exactly those with `x-secret` (check_openapi.py keeps it so). Each one goes to
//!   a new file with mode 600, and the output shows `{"saved_to": <file>}` in its place.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Method;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, CONTENT_TYPE, ETAG};
use reqwest::redirect::Policy;
use serde_json::{Map, Value, json};

use crate::cli::ApiArgs;
use crate::dir::{InstallDir, Secret, private_dir, read_secret_file, timestamp, write_new_secret};
use crate::report::{Code, Command, Failure, Report};

/// The fields that carry a secret shown once (`x-secret` in the Admin API).
const SECRET_FIELDS: &[&str] = &["secret", "token"];

fn usage(message: impl Into<String>, remedy: impl Into<String>) -> Failure {
    Failure::new(Code::UsageInvalid, message, remedy)
}

pub fn run(dir: &InstallDir, args: &ApiArgs) -> Result<Report, Failure> {
    let method = method(&args.method)?;
    let path = path(&args.path)?;
    if let Some(field) = &args.field
        && !field.starts_with('/')
    {
        return Err(usage(
            format!("--field {field} non è un puntatore JSON."),
            "Indica il campo del risultato con un puntatore che parte da /, per esempio --field /body/id.",
        ));
    }
    let secret_in = pairs(&args.secret_in, "--secret-in")?;
    let secret_out: BTreeMap<String, PathBuf> = pairs(&args.secret_out, "--secret-out")?
        .into_iter()
        .collect();

    let mut body = match &args.body_file {
        Some(file) => Some(read_json(file)?),
        None => None,
    };
    for (pointer, value) in values(&args.set)? {
        set_pointer(body.get_or_insert_with(|| json!({})), &pointer, value)?;
    }
    if !secret_in.is_empty() {
        let body = body.get_or_insert_with(|| json!({}));
        for (pointer, file) in &secret_in {
            let value = read_secret_file(file, "--secret-in")?;
            set_pointer(body, pointer, Value::String(value.expose().to_string()))?;
        }
    }

    let state = dir.load_state()?;
    let token = dir.read_admin_token()?;
    let port = state.ports.control_plane;
    crate::host::control_plane_owned(port, state.container_uid()?)?;
    let mut headers = Vec::new();
    if let Some(key) = &args.idempotency_key {
        headers.push(("Idempotency-Key", key.as_str()));
    }
    if let Some(etag) = &args.if_match {
        headers.push(("If-Match", etag.as_str()));
    }
    let Answer {
        status,
        etag,
        body: response,
    } = call(port, &method, &path, body.as_ref(), Some(&token), &headers)?;

    match status {
        200..=399 => {
            let mut response = response;
            let saved = match &mut response {
                Some(body) => save_secrets(dir, body, &secret_out)?,
                None => Vec::new(),
            };
            let mut result = Map::new();
            result.insert("status".into(), status.into());
            let mut text = format!("HTTP {status}\n");
            if let Some(etag) = etag {
                text.push_str(&format!("ETag: {etag}\n"));
                result.insert("etag".into(), etag.into());
            }
            if let Some(body) = &response {
                text.push_str(&serde_json::to_string_pretty(body).map_err(Failure::internal)?);
                text.push('\n');
                result.insert("body".into(), body.clone());
            }
            for file in &saved {
                text.push_str(&format!(
                    "segreto salvato in {} (permessi 600)\n",
                    file.display()
                ));
            }
            let changed = method != Method::GET && status < 300;
            let result = Value::Object(result);
            if let Some(field) = &args.field {
                match result.pointer(field) {
                    // Only the value, for the command after: a string without quotes.
                    Some(value) => {
                        text = match value {
                            Value::String(s) => format!("{s}\n"),
                            other => format!("{other}\n"),
                        }
                    }
                    None => {
                        let failure = Failure::new(
                            Code::ApiFieldMissing,
                            format!(
                                "La risposta ({status}) non ha il campo {field}; la richiesta è stata eseguita."
                            ),
                            "Controlla il puntatore sul risultato: /body/... per il corpo, /etag per l'etag. Per ripetere una creazione usa la stessa --idempotency-key.",
                        )
                        .with_details(json!({ "field": field, "status": status }));
                        return Ok(Report {
                            changed,
                            ..Report::failure(Command::Api, failure)
                        });
                    }
                }
            }
            Ok(Report::success(Command::Api, changed, result, text))
        }
        400..=499 => {
            let mut problem = response.unwrap_or(Value::Null);
            hide_secrets(&mut problem);
            let detail = problem
                .get("detail")
                .or_else(|| problem.get("title"))
                .and_then(Value::as_str);
            Err(Failure::new(
                Code::ApiRequestRefused,
                match detail {
                    Some(d) => format!("L'Admin API ha rifiutato la richiesta ({status}): {d}"),
                    None => format!("L'Admin API ha rifiutato la richiesta ({status})."),
                },
                "Correggi la richiesta secondo il problema riportato in details e riprova.",
            )
            .with_details(json!({ "status": status, "problem": problem })))
        }
        _ => {
            Err(unavailable(port, format!("HTTP {status}"))
                .with_details(json!({ "status": status })))
        }
    }
}

fn method(raw: &str) -> Result<Method, Failure> {
    match raw.to_ascii_uppercase().as_str() {
        "GET" => Ok(Method::GET),
        "POST" => Ok(Method::POST),
        "PUT" => Ok(Method::PUT),
        "PATCH" => Ok(Method::PATCH),
        "DELETE" => Ok(Method::DELETE),
        _ => Err(usage(
            format!("Metodo «{raw}» non valido."),
            "Usa GET, POST, PUT, PATCH o DELETE.",
        )),
    }
}

fn path(raw: &str) -> Result<String, Failure> {
    let remedy = "Indica il percorso dopo /admin/v1, per esempio /organizations o /installation/nodes?limit=50.";
    if raw.starts_with("/admin/v1") {
        return Err(usage(
            format!("Il percorso «{raw}» comincia con /admin/v1, che lgw aggiunge da solo."),
            remedy,
        ));
    }
    if !raw.starts_with('/')
        || raw.starts_with("//")
        || raw.contains(char::is_whitespace)
        || raw.contains('#')
    {
        return Err(usage(format!("Percorso «{raw}» non valido."), remedy));
    }
    Ok(raw.to_string())
}

/// The `--set` pairs: `<pointer>=<JSON>`, the value parsed.
fn values(raw: &[String]) -> Result<Vec<(String, Value)>, Failure> {
    let wrong = |pair: &str| {
        usage(
            format!("--set «{pair}» non è nella forma <puntatore>=<JSON>."),
            "Il valore è JSON: una stringa va fra virgolette, per esempio --set '/name=\"Produzione\"'.",
        )
    };
    raw.iter()
        .map(|pair| match pair.split_once('=') {
            Some((pointer, value)) if pointer.starts_with('/') => serde_json::from_str(value)
                .map(|v| (pointer.to_string(), v))
                .map_err(|_| wrong(pair)),
            _ => Err(wrong(pair)),
        })
        .collect()
}

/// `<pointer>=<file>` pairs. The pointer starts with `/`; the file is everything after
/// the first `=`.
fn pairs(raw: &[String], option: &str) -> Result<Vec<(String, PathBuf)>, Failure> {
    raw.iter()
        .map(|pair| match pair.split_once('=') {
            Some((pointer, file)) if pointer.starts_with('/') && !file.is_empty() => {
                Ok((pointer.to_string(), PathBuf::from(file)))
            }
            _ => Err(usage(
                format!("{option} «{pair}» non è nella forma <puntatore>=<file>."),
                format!("Per esempio {option} /credential=/opt/lgw/secrets/anthropic."),
            )),
        })
        .collect()
}

fn read_json(file: &Path) -> Result<Value, Failure> {
    let text = std::fs::read_to_string(file).map_err(|_| {
        Failure::new(
            Code::SecretFileUnreadable,
            format!("Il file {} di --body-file non si legge.", file.display()),
            "Controlla percorso e permessi del file.",
        )
        .with_details(json!({ "file": file.display().to_string() }))
    })?;
    serde_json::from_str(&text).map_err(|e| {
        usage(
            format!(
                "Il file {} di --body-file non è JSON valido: {e}.",
                file.display()
            ),
            "Correggi il file e riprova.",
        )
    })
}

fn unescape(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

/// Puts `value` at the JSON `pointer`, creating the objects on the way. In an array, `-`
/// appends and an index replaces.
pub fn set_pointer(root: &mut Value, pointer: &str, value: Value) -> Result<(), Failure> {
    let wrong = || {
        usage(
            format!("Il puntatore «{pointer}» non indica un posto del corpo della richiesta."),
            "Usa un puntatore JSON verso un campo di un oggetto, per esempio /credential, o /- in fondo per aggiungere a un array.",
        )
    };
    let tokens: Vec<String> = pointer.split('/').skip(1).map(unescape).collect();
    let Some((last, parents)) = tokens.split_last() else {
        return Err(wrong());
    };
    let mut here = root;
    for token in parents {
        here = match here {
            Value::Object(map) => map.entry(token.clone()).or_insert_with(|| json!({})),
            Value::Array(items) => token
                .parse::<usize>()
                .ok()
                .and_then(|i| items.get_mut(i))
                .ok_or_else(wrong)?,
            _ => return Err(wrong()),
        };
    }
    match here {
        Value::Object(map) => {
            map.insert(last.clone(), value);
            Ok(())
        }
        Value::Array(items) if last == "-" => {
            items.push(value);
            Ok(())
        }
        Value::Array(items) => {
            let slot = last
                .parse::<usize>()
                .ok()
                .and_then(|i| items.get_mut(i))
                .ok_or_else(wrong)?;
            *slot = value;
            Ok(())
        }
        _ => Err(wrong()),
    }
}

fn unavailable(port: u16, reason: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::ApiUnavailable,
        format!("L'Admin API su 127.0.0.1:{port} non risponde o è in errore."),
        "Guarda lo stato con lgw status e il log con lgw logs control-plane, poi riprova.",
    )
    .with_details(json!({ "reason": reason.to_string() }))
}

/// The answer of the Admin API.
pub struct Answer {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Option<Value>,
}

/// One call to the Admin API of the control plane on `port`. `headers` adds headers such
/// as `Idempotency-Key` or `If-Match`.
pub fn call(
    port: u16,
    method: &Method,
    path: &str,
    body: Option<&Value>,
    token: Option<&Secret>,
    headers: &[(&str, &str)],
) -> Result<Answer, Failure> {
    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(Policy::none())
        .no_proxy()
        .user_agent(concat!("lgw/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(Failure::internal)?;
    let mut req = client
        .request(
            method.clone(),
            format!("http://127.0.0.1:{port}/admin/v1{path}"),
        )
        .header(ACCEPT, "application/json");
    if let Some(token) = token {
        req = req.bearer_auth(token.expose());
    }
    if let Some(body) = body {
        req = req
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
    }
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let resp = req.send().map_err(|e| unavailable(port, e.without_url()))?;
    let status = resp.status().as_u16();
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let text = resp
        .text()
        .map_err(|e| unavailable(port, e.without_url()))?;
    let body = if text.trim().is_empty() {
        None
    } else {
        Some(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    };
    Ok(Answer { status, etag, body })
}

/// The longest page of the Admin API.
const PAGE: usize = 200;

/// The Admin API of the installation with its token, for the commands that make several
/// calls (`diagnose`, `verify`). An answer other than `2xx` is a failure named after
/// `command`: `api.unavailable` for a `5xx` or no answer, `api.request_refused` otherwise.
pub struct Admin<'a> {
    pub port: u16,
    /// The user of the containers: the only one the token goes to.
    pub uid: u32,
    pub token: &'a Secret,
    pub command: &'static str,
}

impl Admin<'_> {
    /// One call; the body of a `2xx`, or null without one.
    pub fn send(
        &self,
        method: &Method,
        path: &str,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> Result<Value, Failure> {
        self.send_tagged(method, path, body, headers)
            .map(|(body, _)| body)
    }

    /// As [`Admin::send`], with the `ETag` of the answer: `If-Match` of the next change.
    pub fn send_tagged(
        &self,
        method: &Method,
        path: &str,
        body: Option<&Value>,
        headers: &[(&str, &str)],
    ) -> Result<(Value, Option<String>), Failure> {
        // Before every call, not once: over many calls the control plane may stop, and
        // another process take its port.
        if !crate::host::control_plane_listening(self.port, self.uid)? {
            return Err(unavailable(self.port, "nobody listens on the port"));
        }
        let answer = call(self.port, method, path, body, Some(self.token), headers)?;
        if (200..300).contains(&answer.status) {
            return Ok((answer.body.unwrap_or(Value::Null), answer.etag));
        }
        Err(crate::install::refused_during(answer, self.command))
    }

    pub fn get(&self, path: &str) -> Result<Value, Failure> {
        self.send(&Method::GET, path, None, &[])
    }

    /// Every element of a list, page after page, up to `at_most`. The second value says
    /// whether the list had more.
    pub fn list(&self, path: &str, at_most: usize) -> Result<(Vec<Value>, bool), Failure> {
        let join = if path.contains('?') { '&' } else { '?' };
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let limit = PAGE.min(at_most - items.len());
            let mut page_path = format!("{path}{join}limit={limit}");
            if let Some(c) = &cursor {
                page_path.push_str(&format!("&cursor={}", encode(c)));
            }
            let page = self.get(&page_path)?;
            items.extend(page["data"].as_array().cloned().unwrap_or_default());
            cursor = page["next_cursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                return Ok((items, false));
            }
            if items.len() >= at_most {
                return Ok((items, true));
            }
        }
    }
}

/// A value for a query string.
pub fn encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// The pointers of the secret fields of `value`.
fn secret_pointers(value: &Value, at: &str, found: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                let pointer = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                if SECRET_FIELDS.contains(&key.as_str()) && v.is_string() {
                    found.push((pointer, key.clone()));
                } else {
                    secret_pointers(v, &pointer, found);
                }
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                secret_pointers(v, &format!("{at}/{i}"), found);
            }
        }
        _ => {}
    }
}

/// Moves every secret of `body` to a file and leaves `{"saved_to": <file>}` in its place.
/// The secret is not lost: if the chosen file cannot be written, it goes to the default
/// one; if that fails too, nothing shows it and the command fails.
fn save_secrets(
    dir: &InstallDir,
    body: &mut Value,
    chosen: &BTreeMap<String, PathBuf>,
) -> Result<Vec<PathBuf>, Failure> {
    let mut found = Vec::new();
    secret_pointers(body, "", &mut found);
    let mut saved = Vec::new();
    for (pointer, field) in found {
        let slot = body.pointer_mut(&pointer).expect("found above");
        let secret = Secret::new(slot.as_str().expect("a string").to_string());
        let explicit = chosen.get(&pointer).and_then(|file| {
            let file = std::path::absolute(file).ok()?;
            write_new_secret(&file, &secret).ok().map(|()| file)
        });
        let file = match explicit {
            Some(file) => file,
            None => save_default(dir, &field, &secret).ok_or_else(|| {
                Failure::internal(format!(
                    "the secret at {pointer} could not be written to {} nor to the chosen file",
                    dir.issued().display()
                ))
            })?,
        };
        *slot = json!({ "saved_to": file.display().to_string() });
        saved.push(file);
    }
    Ok(saved)
}

fn save_default(dir: &InstallDir, field: &str, secret: &Secret) -> Option<PathBuf> {
    private_dir(&dir.issued()).ok()?;
    let stem = format!("{}-{field}", timestamp());
    (1..100).find_map(|n| {
        let name = if n == 1 {
            stem.clone()
        } else {
            format!("{stem}-{n}")
        };
        let file = dir.issued().join(name);
        write_new_secret(&file, secret).ok().map(|()| file)
    })
}

/// For error bodies, which should never carry a secret: hides one anyway.
pub fn hide_secrets(value: &mut Value) {
    let mut found = Vec::new();
    secret_pointers(value, "", &mut found);
    for (pointer, _) in found {
        if let Some(v) = value.pointer_mut(&pointer) {
            *v = Value::String("[nascosto]".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Reply, serve};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture {
        root: PathBuf,
        dir: InstallDir,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// An installation whose control plane is the fake server on `port`.
    fn installation(name: &str, port: u16) -> Fixture {
        let root = std::env::temp_dir().join(format!("lgw-cli-api-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        private_dir(&root.join("secrets")).unwrap();
        fs::write(root.join("secrets/admin-token"), "lgw_adm_test_token\n").unwrap();
        let dir = InstallDir::new(&root);
        let mut state = crate::dir::sample_state(port);
        // The fake control plane runs as the user of the tests.
        state.container_user = format!(
            "{}:{}",
            rustix::process::geteuid().as_raw(),
            rustix::process::getegid().as_raw()
        );
        dir.save_state(&state).unwrap();
        Fixture { dir, root }
    }

    fn args(method: &str, path: &str) -> ApiArgs {
        ApiArgs {
            method: method.into(),
            path: path.into(),
            body_file: None,
            secret_in: Vec::new(),
            secret_out: Vec::new(),
            idempotency_key: None,
            if_match: None,
            field: None,
            set: Vec::new(),
        }
    }

    #[test]
    fn field_prints_only_the_value_and_never_a_secret() {
        let (port, _) = serve(vec![
            Reply::json(
                200,
                r#"{"data":[{"id":"org_01","name":"Default"}],"next_cursor":null}"#,
            ),
            Reply::json(
                201,
                r#"{"id":"key_02","secret":"lgw_sk_cd_the_real_secret"}"#,
            ),
        ]);
        let f = installation("field", port);
        let mut a = args("GET", "/organizations");
        a.field = Some("/body/data/0/id".into());
        assert_eq!(run(&f.dir, &a).unwrap().text, "org_01\n");

        // A secret field gives the file it went to.
        let mut a = args("POST", "/projects/prj_01/keys");
        a.field = Some("/body/secret".into());
        let report = run(&f.dir, &a).unwrap();
        assert!(!report.text.contains("the_real_secret"), "{}", report.text);
        let saved: Value = serde_json::from_str(&report.text).unwrap();
        assert!(saved["saved_to"].as_str().unwrap().contains("issued"));
    }

    #[test]
    fn set_changes_a_part_of_the_body_and_appends_to_an_array() {
        let (port, requests) = serve(vec![Reply::json(200, r#"{"gateway_url":null}"#)]);
        let f = installation("set", port);
        let body = f.root.join("settings.json");
        fs::write(&body, r#"{"egress_allowlist":[{"cidr_or_host":"10.0.0.1"}],"trusted_proxies":["127.0.0.1/32"]}"#).unwrap();
        let mut a = args("PUT", "/installation/settings");
        a.body_file = Some(body);
        a.set = vec![
            r#"/egress_allowlist/-={"cidr_or_host": "192.168.1.20", "ports": [8000]}"#.into(),
            r#"/gateway_url="https://gw.example.com""#.into(),
        ];
        run(&f.dir, &a).unwrap();
        let sent = requests.recv().unwrap().json();
        assert_eq!(
            sent,
            json!({
                "egress_allowlist": [
                    {"cidr_or_host": "10.0.0.1"},
                    {"cidr_or_host": "192.168.1.20", "ports": [8000]}
                ],
                "trusted_proxies": ["127.0.0.1/32"],
                "gateway_url": "https://gw.example.com"
            })
        );

        // Not JSON, or nowhere in the body: refused before any request.
        for wrong in [
            "/gateway_url=https://x",
            "gateway_url=1",
            "/trusted_proxies/7=1",
        ] {
            a.set = vec![wrong.into()];
            assert_eq!(
                run(&f.dir, &a).unwrap_err().code,
                Code::UsageInvalid,
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_missing_field_says_the_request_was_done() {
        let (port, _) = serve(vec![Reply::json(201, r#"{"id":"prv_01"}"#)]);
        let f = installation("nofield", port);
        let mut a = args("POST", "/organizations/org_01/providers");
        a.field = Some("/body/provider_id".into());
        let report = run(&f.dir, &a).unwrap();
        let out = report.to_json();
        assert_eq!(out["error"]["code"], "api.field_missing");
        assert_eq!(out["error"]["details"]["status"], 201);
        // The provider exists now: the output says so.
        assert_eq!(out["changed"], true);
        assert_eq!(report.exit_code(), 2);

        // Not a pointer: refused before any request.
        a.field = Some("body.id".into());
        assert_eq!(run(&f.dir, &a).unwrap_err().code, Code::UsageInvalid);
    }

    #[test]
    fn a_created_secret_goes_to_a_private_file_and_never_to_the_output() {
        let (port, requests) = serve(vec![Reply::json(
            201,
            r#"{"id":"key_01","prefix":"lgw_sk_ab","secret":"lgw_sk_ab_the_real_secret"}"#,
        )]);
        let f = installation("out", port);
        let wanted = f.root.join("my-key");
        let mut a = args("post", "/projects/prj_01/keys");
        a.secret_out = vec![format!("/secret={}", wanted.display())];
        a.idempotency_key = Some("create-key-1".into());
        let report = run(&f.dir, &a).unwrap();

        let out = report.to_json().to_string() + &report.text;
        assert!(!out.contains("the_real_secret"), "{out}");
        assert_eq!(
            report.result.as_ref().unwrap()["body"]["secret"]["saved_to"],
            wanted.display().to_string()
        );
        assert_eq!(
            report.result.as_ref().unwrap()["body"]["prefix"],
            "lgw_sk_ab"
        );
        assert_eq!(
            fs::read_to_string(&wanted).unwrap(),
            "lgw_sk_ab_the_real_secret\n"
        );
        assert_eq!(
            fs::metadata(&wanted).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(report.changed);

        let req = requests.recv().unwrap();
        assert_eq!(
            req.request_line,
            "POST /admin/v1/projects/prj_01/keys HTTP/1.1"
        );
        assert_eq!(
            req.header("authorization"),
            Some("Bearer lgw_adm_test_token")
        );
        assert_eq!(req.header("idempotency-key"), Some("create-key-1"));
    }

    #[test]
    fn the_token_never_goes_to_a_port_of_another_user() {
        let (port, requests) = serve(vec![Reply::json(200, "{}")]);
        let f = installation("squat", port);
        let mut state = f.dir.load_state().unwrap();
        // The installation runs its containers as someone else than this listener.
        state.container_user = "4294967294:4294967294".into();
        f.dir.save_state(&state).unwrap();
        let failure = run(&f.dir, &args("GET", "/organizations")).unwrap_err();
        assert_eq!(failure.code, Code::PortInUse);
        assert!(
            requests
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "no request reached the listener"
        );
    }

    #[test]
    fn if_match_goes_out_and_the_etag_comes_back() {
        let (port, requests) = serve(vec![
            Reply::json(200, r#"{"gateway_url":"https://gw.example.com"}"#)
                .header("etag", "\"v7\""),
        ]);
        let f = installation("etag", port);
        let body = f.root.join("settings.json");
        fs::write(&body, r#"{"gateway_url":"https://gw.example.com"}"#).unwrap();
        let mut a = args("PUT", "/installation/settings");
        a.body_file = Some(body);
        a.if_match = Some("\"v6\"".into());
        let report = run(&f.dir, &a).unwrap();
        assert_eq!(report.result.as_ref().unwrap()["etag"], "\"v7\"");
        assert_eq!(requests.recv().unwrap().header("if-match"), Some("\"v6\""));
    }

    #[test]
    fn a_secret_whose_file_exists_goes_to_the_default_file_instead() {
        let (port, _) = serve(vec![Reply::json(
            201,
            r#"{"node":{"id":"nod_1","token":"lgw_node_secret"}}"#,
        )]);
        let f = installation("fallback", port);
        let taken = f.root.join("taken");
        fs::write(&taken, "something else\n").unwrap();
        let mut a = args("POST", "/installation/nodes");
        a.secret_out = vec![format!("/node/token={}", taken.display())];
        let report = run(&f.dir, &a).unwrap();
        let saved = report.result.as_ref().unwrap()["body"]["node"]["token"]["saved_to"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            saved.starts_with(&f.dir.issued().display().to_string()) && saved.ends_with("-token"),
            "{saved}"
        );
        assert_eq!(fs::read_to_string(&saved).unwrap(), "lgw_node_secret\n");
        assert_eq!(
            fs::read_to_string(&taken).unwrap(),
            "something else\n",
            "never overwritten"
        );
        assert_eq!(
            fs::metadata(f.dir.issued()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn a_secret_going_in_is_read_from_its_file_into_the_body() {
        let (port, requests) = serve(vec![Reply::json(
            200,
            r#"{"id":"prv_01","has_credential":true}"#,
        )]);
        let f = installation("in", port);
        let body = f.root.join("body.json");
        fs::write(&body, r#"{"name":"anthropic","settings":{"region":"eu"}}"#).unwrap();
        let credential = f.root.join("anthropic");
        fs::write(&credential, "sk-ant-from-the-person\n").unwrap();
        let mut a = args("PUT", "/organizations/org_01/providers/prv_01");
        a.body_file = Some(body);
        a.secret_in = vec![format!("/credential/api_key={}", credential.display())];
        let report = run(&f.dir, &a).unwrap();
        assert!(!report.text.contains("sk-ant"));
        let sent = requests.recv().unwrap().json();
        assert_eq!(sent["credential"]["api_key"], "sk-ant-from-the-person");
        assert_eq!(sent["settings"]["region"], "eu");
    }

    #[test]
    fn a_refusal_reports_the_problem_and_a_dead_api_is_unavailable() {
        let problem = r#"{"type":"about:blank","title":"Conflict","status":409,"detail":"name already used"}"#;
        let (port, _) = serve(vec![
            Reply::json(409, problem).header("content-type", "application/problem+json"),
            Reply::status(503),
        ]);
        let f = installation("refused", port);
        let e = run(&f.dir, &args("POST", "/organizations")).unwrap_err();
        assert_eq!(e.code, Code::ApiRequestRefused);
        assert_eq!(e.details.as_ref().unwrap()["status"], 409);
        assert_eq!(
            e.details.as_ref().unwrap()["problem"]["detail"],
            "name already used"
        );
        assert!(e.message.contains("name already used"));
        let e = run(&f.dir, &args("GET", "/organizations")).unwrap_err();
        assert_eq!(e.code, Code::ApiUnavailable);
    }

    #[test]
    fn wrong_arguments_stop_before_any_call() {
        let f = installation("usage", 9);
        for (method, path) in [
            ("FETCH", "/x"),
            ("GET", "organizations"),
            ("GET", "/admin/v1/organizations"),
            ("GET", "/a b"),
        ] {
            assert_eq!(
                run(&f.dir, &args(method, path)).unwrap_err().code,
                Code::UsageInvalid,
                "{method} {path}"
            );
        }
        let mut a = args("POST", "/x");
        a.secret_in = vec!["credential=/tmp/x".into()];
        assert_eq!(run(&f.dir, &a).unwrap_err().code, Code::UsageInvalid);
        a.secret_in = vec![format!("/credential={}", f.root.join("missing").display())];
        assert_eq!(
            run(&f.dir, &a).unwrap_err().code,
            Code::SecretFileUnreadable
        );
    }

    #[test]
    fn without_an_installation_there_is_nothing_to_call() {
        let empty = std::env::temp_dir().join(format!("lgw-cli-api-none-{}", std::process::id()));
        let e = run(&InstallDir::new(&empty), &args("GET", "/organizations")).unwrap_err();
        assert_eq!(e.code, Code::InstallNotFound);
    }

    #[test]
    fn pointers_create_objects_but_not_arrays() {
        let mut body = json!({"a": [{"b": 1}]});
        set_pointer(&mut body, "/x/y", json!("v")).unwrap();
        set_pointer(&mut body, "/a/0/c", json!(2)).unwrap();
        set_pointer(&mut body, "/k~1v", json!(3)).unwrap();
        assert_eq!(
            body,
            json!({"a": [{"b": 1, "c": 2}], "x": {"y": "v"}, "k/v": 3})
        );
        assert!(set_pointer(&mut body, "/a/5/c", json!(1)).is_err());
        assert!(set_pointer(&mut body, "/x/y/z", json!(1)).is_err());
    }
}
