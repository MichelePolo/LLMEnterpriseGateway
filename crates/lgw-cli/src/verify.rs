//! `lgw verify`: every enabled logical model answers, and the outcome is compared with the
//! time before (docs/spec/lgw.md, ADR-0057). It composes the Admin API and the inference
//! API as they are: a temporary key per project, a preview with `x-gateway-dry-run`, a
//! small real request, the receipts. The configuration stays as it was: the keys are
//! revoked at the end, and expire by themselves if `lgw` dies first.
//!
//! The answer of a model is never read: only its status, its request id and the receipt.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use reqwest::Method;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER};
use reqwest::redirect::Policy;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::api::{Admin, encode};
use crate::cli::VerifyArgs;
use crate::diagnose::{category_like, id_like, named, now, parse_time, rfc3339};
use crate::dir::{InstallDir, Secret, Slot, private_dir};
use crate::report::{Code, Command, Failure, Report, Warning, WarningCode, printable};

const COMMAND: &str = "lgw verify";
/// Preview and receipts come with 0.6.0 (ADR-0054): an older node would ignore
/// `x-gateway-dry-run` and make a real request.
const SINCE: (u32, u32, u32) = (0, 6, 0);
/// Outcomes kept in `verify/`.
const KEEP: usize = 20;
/// The keys outlive the verification by this much, then expire by themselves.
const KEY_GRACE: Duration = Duration::from_secs(5 * 60);
/// Receipts are read from this long before the start: the clocks of node and host differ.
const RECEIPT_MARGIN: time::Duration = time::Duration::seconds(60);
const RECEIPT_POLL: Duration = Duration::from_secs(2);
const PROPAGATION_POLL: Duration = Duration::from_secs(1);
/// The longest `--timeout` of a verification: the keys live as long, plus [`KEY_GRACE`].
const LONGEST: Duration = Duration::from_secs(24 * 3600);
/// The wait after a `429` without `retry-after`.
const RETRY_AFTER_DEFAULT: u64 = 5;
/// Receipts read at most per key.
const RECEIPTS_READ: usize = 1000;
const PROMPT: &str = "Reply with the word ok.";
const EMBEDDING_INPUT: &str = "lgw verify";
const FAMILIES: &[&str] = &[
    "anthropic",
    "openai",
    "xai",
    "google",
    "openai_compatible",
    "ollama",
    "vllm",
    "lmstudio",
];

pub fn run(dir: &InstallDir, args: &VerifyArgs, timeout: Duration) -> Result<Report, Failure> {
    let timeout = timeout.min(LONGEST);
    let deadline = Instant::now() + timeout;
    let state = dir.load_state()?;
    supported(&state.version)?;
    // A wrong --baseline stops before anything is created.
    let chosen = match &args.baseline {
        Some(file) => Some(read_baseline(file).map_err(|reason| baseline_invalid(file, &reason))?),
        None => None,
    };
    let _lock = dir.lock()?;
    let started = now();
    let saved_in = dir.root().join("verify");

    let token = dir.read_admin_token()?;
    let uid = state.container_uid()?;
    let api = Admin {
        port: state.ports.control_plane,
        uid,
        token: &token,
        command: COMMAND,
    };
    let targets = targets(&api)?;
    let head = Head {
        started,
        version: state.version.clone(),
        slot: state.active_slot,
        allow_remote: args.allow_remote,
    };
    if targets.is_empty() {
        return Ok(no_models(&head));
    }

    let mut warnings = Vec::new();
    let baseline = match chosen {
        Some(b) => Some(b),
        None => latest_baseline(&saved_in, &mut warnings),
    };
    let node = Node {
        port: state.ports.gateway(state.active_slot),
        uid,
    };
    if !crate::wait::http_ok(node.port, "/readyz") {
        return Err(node_not_ready(state.active_slot, node.port));
    }
    let checked = Check {
        api: &api,
        node: &node,
        slot: state.active_slot,
        allow_remote: args.allow_remote,
        started,
        timeout,
        deadline,
    }
    .models(&targets)?;
    let outcome = Outcome::new(head, checked, baseline, warnings);
    let (_, report) = save(&saved_in, started, |file| outcome.report(file))?;
    Ok(report)
}

/// What every outcome says before the models.
struct Head {
    started: OffsetDateTime,
    version: String,
    slot: Slot,
    allow_remote: bool,
}

/// A verification compared with its reference, ready to be saved.
struct Outcome {
    head: Head,
    models: Vec<Value>,
    baseline: Option<Baseline>,
    removed: Vec<Value>,
    warnings: Vec<Warning>,
    regressions: Vec<Value>,
}

impl Outcome {
    fn new(
        head: Head,
        checked: Checked,
        baseline: Option<Baseline>,
        mut warnings: Vec<Warning>,
    ) -> Outcome {
        let mut models = checked.models;
        if !checked.missing.is_empty() {
            warnings.push(warning(
                WarningCode::VerifyReceiptsMissing,
                "Manca la ricevuta di alcune richieste: di solito il nodo non riesce a consegnare gli eventi di consumo",
                &checked.missing,
            ));
        }
        let compared = compare_all(&mut models, baseline.as_ref());
        warnings.extend(outcome_warnings(&models, &compared));
        let regressions = regressions(&mut models);
        Outcome {
            head,
            models,
            baseline,
            removed: compared.removed,
            warnings,
            regressions,
        }
    }

    /// The report, with `saved_to` naming the file it goes to.
    fn report(&self, saved_to: &Path) -> Report {
        let result = json!({
            "started_at": rfc3339(self.head.started),
            "finished_at": rfc3339(now()),
            "installation_version": self.head.version,
            "active_slot": self.head.slot.as_str(),
            "allow_remote": self.head.allow_remote,
            "saved_to": saved_to.display().to_string(),
            "baseline": self.baseline.as_ref().map(Baseline::reference),
            "models": self.models,
            "removed": self.removed,
            "summary": summary(&self.models),
        });
        let text = text(&result);
        Report {
            command: Command::Verify,
            changed: false,
            result: Some(result),
            text,
            error: regression_failure(&self.regressions),
            warnings: self.warnings.clone(),
            exit: None,
        }
    }
}

fn supported(version: &str) -> Result<(), Failure> {
    match crate::host::parse_version(version) {
        Some(v) if v >= SINCE => Ok(()),
        _ => Err(Failure::new(
            Code::VerifyUnsupported,
            format!(
                "L'installazione è alla {version}: lgw verify serve dalla 0.6.0, che ha anteprima e ricevute."
            ),
            "Aggiorna con lgw upgrade, poi lancia lgw verify sulla versione nuova: il primo esito sarà il riferimento.",
        )
        .with_details(json!({ "version": version }))),
    }
}

fn node_not_ready(slot: Slot, port: u16) -> Failure {
    Failure::new(
        Code::NodeNotReady,
        format!(
            "Il nodo dello slot attivo {} (127.0.0.1:{port}) non è pronto o non risponde.",
            slot.as_str()
        ),
        format!(
            "Guarda lgw status e il log con lgw logs {}, poi riprova.",
            crate::render::gateway_service(slot)
        ),
    )
    .with_details(json!({ "slot": slot.as_str() }))
}

fn warning(code: WarningCode, intro: &str, cases: &[String]) -> Warning {
    Warning {
        code,
        message: format!("{intro}: {}.", named(cases)),
    }
}

/// Without models nothing is verified, and nothing is saved.
fn no_models(head: &Head) -> Report {
    let result = json!({
        "started_at": rfc3339(head.started),
        "finished_at": rfc3339(now()),
        "installation_version": head.version,
        "active_slot": head.slot.as_str(),
        "allow_remote": head.allow_remote,
        "saved_to": null,
        "baseline": null,
        "models": [],
        "removed": [],
        "summary": summary(&[]),
    });
    let mut report = Report::success(
        Command::Verify,
        false,
        result,
        "Nessun modello logico abilitato: niente da verificare.\n",
    );
    report.warnings.push(Warning {
        code: WarningCode::VerifyNoModels,
        message: "Nessun modello logico abilitato nelle organizzazioni attive: non c'era niente da verificare, e niente è stato salvato.".into(),
    });
    report
}

// ---------------------------------------------------------------- models and keys

/// A model to verify, with the project of its key.
#[derive(Debug, PartialEq)]
struct Target {
    organization_id: String,
    model_id: String,
    model: String,
    project_id: String,
}

/// The enabled logical models of the active organizations.
fn targets(api: &Admin) -> Result<Vec<Target>, Failure> {
    let (orgs, _) = api.list("/organizations", usize::MAX)?;
    let mut found = Vec::new();
    for org in orgs.iter().filter(|o| o["status"] == "active") {
        let org_id = org["id"].as_str().unwrap_or_default();
        let path_id = encode(org_id);
        let (models, _) = api.list(&format!("/organizations/{path_id}/models"), usize::MAX)?;
        let models: Vec<&Value> = models
            .iter()
            .filter(|m| m["enabled"].as_bool().unwrap_or(true))
            .collect();
        if models.is_empty() {
            continue;
        }
        let (projects, _) = api.list(&format!("/organizations/{path_id}/projects"), usize::MAX)?;
        let active: Vec<&str> = projects
            .iter()
            .filter(|p| p["status"] == "active")
            .filter_map(|p| p["id"].as_str())
            .collect();
        // Every organization has one, which cannot be archived.
        let default = projects
            .iter()
            .find(|p| p["is_default"] == true && p["status"] == "active")
            .and_then(|p| p["id"].as_str())
            .ok_or_else(|| {
                Failure::internal(format!("organization {org_id} has no default project"))
            })?;
        for m in models {
            found.push(Target {
                organization_id: org_id.to_string(),
                model_id: m["id"].as_str().unwrap_or_default().to_string(),
                model: m["name"].as_str().unwrap_or_default().to_string(),
                project_id: project_for(m, default, &active),
            });
        }
    }
    Ok(found)
}

/// The project of the key for `model`: the default one if it sees the model, otherwise the
/// first active one among those that see it. With none, the default one all the same: the
/// preview then says that nobody reaches the model.
fn project_for(model: &Value, default: &str, active: &[&str]) -> String {
    let sees: Vec<&str> = model["project_ids"]
        .as_array()
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if sees.is_empty() || sees.contains(&default) {
        return default.to_string();
    }
    sees.iter()
        .find(|id| active.contains(id))
        .copied()
        .unwrap_or(default)
        .to_string()
}

/// A temporary key. The secret stays in memory: never on disk, never in the output.
struct Key {
    organization_id: String,
    project_id: String,
    id: String,
    etag: Option<String>,
    secret: Secret,
}

impl Key {
    fn path(&self) -> String {
        format!(
            "/organizations/{}/projects/{}/keys/{}",
            encode(&self.organization_id),
            encode(&self.project_id),
            encode(&self.id)
        )
    }
}

/// The keys of a verification. Revoked by [`Keys::revoke`], or when they are dropped
/// without it: after an early return, or a panic.
struct Keys<'a> {
    api: &'a Admin<'a>,
    keys: Vec<Key>,
    revoked: bool,
}

impl Drop for Keys<'_> {
    fn drop(&mut self) {
        if !self.revoked {
            // Nothing to report it to: a key left behind expires by itself.
            let _ = self.revoke();
        }
    }
}

impl<'a> Keys<'a> {
    /// One key per project that serves, named after the start. If one cannot be created,
    /// those created before are revoked when the keys are dropped.
    fn create(
        api: &'a Admin<'a>,
        targets: &[Target],
        started: OffsetDateTime,
        timeout: Duration,
    ) -> Result<Keys<'a>, Failure> {
        let lifetime = time::Duration::try_from(timeout + KEY_GRACE).map_err(Failure::internal)?;
        let body = json!({
            "name": format!("lgw verify {}", rfc3339(started)),
            "expires_at": rfc3339(started + lifetime),
        });
        let wanted: BTreeSet<(&str, &str)> = targets
            .iter()
            .map(|t| (t.organization_id.as_str(), t.project_id.as_str()))
            .collect();
        let mut keys = Keys {
            api,
            keys: Vec::new(),
            revoked: false,
        };
        for (org, project) in wanted {
            keys.keys.push(create_key(api, org, project, &body)?);
        }
        Ok(keys)
    }

    fn of(&self, t: &Target) -> &Key {
        self.keys
            .iter()
            .find(|k| k.organization_id == t.organization_id && k.project_id == t.project_id)
            .expect("a key for every project of the targets")
    }

    /// Waits until the active nodes have applied the current version of every
    /// organization with a key: it is later than the keys, so it has them.
    fn applied(&self, deadline: Instant) -> Result<(), Failure> {
        let api = self.api;
        let orgs: BTreeSet<&str> = self
            .keys
            .iter()
            .map(|k| k.organization_id.as_str())
            .collect();
        for org in orgs {
            let path = format!("/organizations/{}/config/propagation", encode(org));
            loop {
                let p = api.get(&path)?;
                let total = p["nodes_total"].as_u64().unwrap_or(0);
                let applied = p["nodes_applied"].as_u64().unwrap_or(0);
                if total > 0 && applied >= total {
                    break;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(Failure::new(
                        Code::NodeNotReady,
                        "I nodi attivi non hanno applicato in tempo la configurazione con le chiavi della verifica.",
                        "Guarda i nodi con lgw diagnose --json: un nodo silenzioso, o che non applica la configurazione. Poi riprova, eventualmente con un --timeout più lungo.",
                    )
                    .with_details(json!({
                        "organization_id": org,
                        "version": p["version"],
                        "nodes_total": total,
                        "nodes_applied": applied,
                    })));
                }
                std::thread::sleep(PROPAGATION_POLL.min(left));
            }
        }
        Ok(())
    }

    /// Revokes every key, also after a failure of one of them; the first failure comes
    /// back. Once: a failure is not tried again on drop.
    fn revoke(&mut self) -> Result<(), Failure> {
        self.revoked = true;
        let mut first = None;
        for key in &self.keys {
            if let Err(f) = revoke_key(self.api, key) {
                first.get_or_insert(f);
            }
        }
        first.map_or(Ok(()), Err)
    }
}

fn create_key(api: &Admin, org: &str, project: &str, body: &Value) -> Result<Key, Failure> {
    let path = format!(
        "/organizations/{}/projects/{}/keys",
        encode(org),
        encode(project)
    );
    let (mut answer, etag) = api.send_tagged(
        &Method::POST,
        &path,
        Some(body),
        &[("x-gateway-change-reason", COMMAND)],
    )?;
    let secret = answer.get_mut("secret").map(Value::take);
    match (answer["id"].as_str(), secret) {
        (Some(id), Some(Value::String(secret))) => Ok(Key {
            organization_id: org.to_string(),
            project_id: project.to_string(),
            id: id.to_string(),
            etag,
            secret: Secret::new(secret),
        }),
        _ => Err(Failure::internal("the key answer has no id or no secret")),
    }
}

fn revoke_key(api: &Admin, key: &Key) -> Result<(), Failure> {
    let etag = match &key.etag {
        Some(etag) => etag.clone(),
        None => api
            .send_tagged(&Method::GET, &key.path(), None, &[])?
            .1
            .ok_or_else(|| Failure::internal("the key answer has no ETag"))?,
    };
    api.send(
        &Method::POST,
        &format!("{}/revoke", key.path()),
        None,
        &[
            ("If-Match", etag.as_str()),
            ("x-gateway-change-reason", COMMAND),
        ],
    )
    .map(|_| ())
}

// ---------------------------------------------------------------- the node

/// The node of the active slot, on 127.0.0.1.
struct Node {
    port: u16,
    uid: u32,
}

/// What the node answered. The body only for a preview.
struct Answer {
    status: u16,
    request_id: Option<String>,
    retry_after: Option<u64>,
    body: Option<Value>,
}

impl Node {
    /// One `POST` with the key: `None` without an answer before the deadline.
    fn post(
        &self,
        path: &str,
        key: &Secret,
        body: &Value,
        headers: &[(&str, &str)],
        deadline: Instant,
        read_body: bool,
    ) -> Result<Option<Answer>, Failure> {
        let left = deadline.saturating_duration_since(Instant::now());
        // The key goes only to the node of the installation, checked before every request.
        if left.is_zero() || !crate::host::node_listening(self.port, self.uid)? {
            return Ok(None);
        }
        let client = Client::builder()
            .timeout(left)
            .redirect(Policy::none())
            .no_proxy()
            .user_agent(concat!("lgw/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(Failure::internal)?;
        let mut request = client
            .post(format!("http://127.0.0.1:{}{path}", self.port))
            .bearer_auth(key.expose())
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let Ok(response) = request.send() else {
            return Ok(None);
        };
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let status = response.status().as_u16();
        let request_id = header("x-gateway-request-id").filter(|id| id_like(id));
        let retry_after = header(RETRY_AFTER.as_str()).and_then(|v| v.trim().parse().ok());
        let body = if read_body {
            response
                .bytes()
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
        } else {
            None
        };
        Ok(Some(Answer {
            status,
            request_id,
            retry_after,
            body,
        }))
    }

    /// [`Node::post`], once more after a `429` when the wait fits before the deadline.
    fn post_with_retry(
        &self,
        path: &str,
        key: &Secret,
        body: &Value,
        headers: &[(&str, &str)],
        deadline: Instant,
        read_body: bool,
    ) -> Result<Option<Answer>, Failure> {
        let first = self.post(path, key, body, headers, deadline, read_body)?;
        let wait = match &first {
            Some(a) if a.status == 429 => {
                Duration::from_secs(a.retry_after.unwrap_or(RETRY_AFTER_DEFAULT))
            }
            _ => return Ok(first),
        };
        if wait >= deadline.saturating_duration_since(Instant::now()) {
            return Ok(first);
        }
        std::thread::sleep(wait);
        self.post(path, key, body, headers, deadline, read_body)
    }
}

/// The answer to a preview: the plan, or the status of an answer without one.
#[derive(Debug)]
enum Preview {
    Plan(Value),
    Status(u16),
}

impl Preview {
    /// The plan removed every destination because none has the capability `chat`: the
    /// model serves embeddings.
    fn lacks_chat(&self) -> bool {
        let Preview::Plan(plan) = self else {
            return false;
        };
        let destinations = plan["destinations"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        plan["error"].is_object()
            && !destinations.is_empty()
            && destinations.iter().all(|d| {
                d["planned"] == false
                    && d["removed_by"]["reason"] == "capability"
                    && d["removed_by"]["capabilities"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|c| c == "chat"))
            })
    }

    /// `preview` of the outcome: the error, and the planned destinations in the order of
    /// the attempts.
    fn summary(&self) -> Value {
        let plan = match self {
            Preview::Status(status) => {
                return json!({ "error": format!("http_{status}"), "destinations": [] });
            }
            Preview::Plan(plan) => plan,
        };
        let error = (!plan["error"].is_null()).then(|| {
            plan["error"]["code"]
                .as_str()
                .filter(|c| error_code_like(c))
                .unwrap_or("unknown")
        });
        let mut planned: Vec<&Value> = plan["destinations"]
            .as_array()
            .map(|d| d.iter().filter(|d| d["planned"] == true).collect())
            .unwrap_or_default();
        planned.sort_by_key(|d| d["attempt"].as_u64().unwrap_or(u64::MAX));
        let destinations: Vec<Value> = planned
            .iter()
            .map(|d| {
                json!({
                    "deployment_id": d["deployment_id"].as_str().filter(|id| id_like(id)),
                    "provider_family": d["provider_family"].as_str().filter(|f| FAMILIES.contains(f)),
                    "local": d["local"].as_bool().unwrap_or(false),
                    "translated": d["translated"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        json!({ "error": error, "destinations": destinations })
    }
}

/// A code of the plan's error: lowercase letters and `_`.
fn error_code_like(code: &str) -> bool {
    !code.is_empty() && code.len() <= 64 && code.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

/// The models checked, and the names of those whose receipt is missing.
struct Checked {
    models: Vec<Value>,
    missing: Vec<String>,
}

/// One verification, from the keys to the receipts.
struct Check<'a> {
    api: &'a Admin<'a>,
    node: &'a Node,
    slot: Slot,
    allow_remote: bool,
    started: OffsetDateTime,
    timeout: Duration,
    deadline: Instant,
}

impl Check<'_> {
    fn models(&self, targets: &[Target]) -> Result<Checked, Failure> {
        let mut keys = Keys::create(self.api, targets, self.started, self.timeout)?;
        let checked = keys.applied(self.deadline).and_then(|()| {
            targets
                .iter()
                .map(|t| self.model(t, &keys.of(t).secret))
                .collect::<Result<Vec<_>, _>>()
        });
        // Revoked also after a failure: the failure of the check comes first.
        let revoked = keys.revoke();
        let mut models = checked?;
        revoked?;
        let missing = self.receipts(&keys, &mut models)?;
        Ok(Checked { models, missing })
    }

    /// Preview and real request of one model.
    fn model(&self, t: &Target, key: &Secret) -> Result<Value, Failure> {
        let chat = (
            "chat_completions",
            "/v1/chat/completions",
            json!({
                "model": t.model,
                "messages": [{ "role": "user", "content": PROMPT }],
                "max_tokens": 16,
            }),
        );
        let mut chosen = chat;
        let mut preview = self.preview(chosen.1, key, &chosen.2)?;
        // The plan of the gateway decides the dialect.
        if preview.lacks_chat() {
            chosen = (
                "embeddings",
                "/v1/embeddings",
                json!({ "model": t.model, "input": EMBEDDING_INPUT }),
            );
            preview = self.preview(chosen.1, key, &chosen.2)?;
        }
        let (dialect, path, body) = chosen;
        let preview = preview.summary();
        let any_local = preview["destinations"]
            .as_array()
            .is_some_and(|d| d.iter().any(|d| d["local"] == true));
        let request = if !preview["error"].is_null() {
            skipped("preview_error")
        } else if !self.allow_remote && !any_local {
            skipped("remote")
        } else {
            // Without --allow-remote, a fallback does not leave the premises either.
            let headers: &[(&str, &str)] = if self.allow_remote {
                &[]
            } else {
                &[("x-gateway-constraints", "local")]
            };
            match self
                .node
                .post_with_retry(path, key, &body, headers, self.deadline, false)?
            {
                Some(a) => json!({
                    "status": if (200..300).contains(&a.status) { "success" } else { "error" },
                    "skipped_reason": null,
                    "http_status": a.status,
                    "request_id": a.request_id,
                }),
                None => json!({
                    "status": "error",
                    "skipped_reason": null,
                    "http_status": null,
                    "request_id": null,
                }),
            }
        };
        Ok(json!({
            "organization_id": t.organization_id,
            "model_id": t.model_id,
            "model": t.model,
            "project_id": t.project_id,
            "dialect": dialect,
            "preview": preview,
            "request": request,
            "receipt": null,
            "comparison": null,
        }))
    }

    /// A preview never calls a provider: a node that does not answer it is not ready.
    fn preview(&self, path: &str, key: &Secret, body: &Value) -> Result<Preview, Failure> {
        let answer = self
            .node
            .post_with_retry(
                path,
                key,
                body,
                &[("x-gateway-dry-run", "?1")],
                self.deadline,
                true,
            )?
            .ok_or_else(|| node_not_ready(self.slot, self.node.port))?;
        Ok(match answer.body {
            Some(plan) if answer.status == 200 && plan["object"] == "gateway.plan" => {
                Preview::Plan(plan)
            }
            _ => Preview::Status(answer.status),
        })
    }

    /// The receipts of the real requests, every 2 seconds until all of them are there or
    /// the deadline comes. Gives the names of the models still without one.
    fn receipts(&self, keys: &Keys, models: &mut [Value]) -> Result<Vec<String>, Failure> {
        let from = encode(&rfc3339(self.started - RECEIPT_MARGIN));
        let mut wanted: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for m in models.iter() {
            if let Some(id) = m["request"]["request_id"].as_str() {
                let key = keys
                    .keys
                    .iter()
                    .find(|k| {
                        k.organization_id == m["organization_id"] && k.project_id == m["project_id"]
                    })
                    .expect("a key for every model");
                wanted
                    .entry(key.id.as_str())
                    .or_default()
                    .insert(id.to_string());
            }
        }
        let mut found: BTreeMap<String, Value> = BTreeMap::new();
        loop {
            for key in &keys.keys {
                let Some(ids) = wanted.get(key.id.as_str()) else {
                    continue;
                };
                if ids.iter().all(|id| found.contains_key(id)) {
                    continue;
                }
                let (receipts, _) = self.api.list(
                    &format!(
                        "/usage/receipts?organization_id={}&key_id={}&from={from}",
                        encode(&key.organization_id),
                        encode(&key.id)
                    ),
                    RECEIPTS_READ,
                )?;
                for r in receipts {
                    if let Some(id) = r["request_id"].as_str().filter(|id| ids.contains(*id)) {
                        found.insert(id.to_string(), receipt(&r));
                    }
                }
            }
            let complete = wanted.values().flatten().all(|id| found.contains_key(id));
            let left = self.deadline.saturating_duration_since(Instant::now());
            if complete || left.is_zero() {
                break;
            }
            std::thread::sleep(RECEIPT_POLL.min(left));
        }
        let mut missing = Vec::new();
        for m in models.iter_mut() {
            let Some(id) = m["request"]["request_id"].as_str().map(str::to_string) else {
                continue;
            };
            match found.remove(&id) {
                Some(r) => m["receipt"] = r,
                None => missing.push(printable(m["model"].as_str().unwrap_or_default())),
            }
        }
        Ok(missing)
    }
}

fn skipped(reason: &str) -> Value {
    json!({ "status": "skipped", "skipped_reason": reason, "http_status": null, "request_id": null })
}

/// `receipt` of the outcome: where the request went, the error, the warning codes sorted
/// and without repetitions.
fn receipt(r: &Value) -> Value {
    let warnings: BTreeSet<&str> = r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["code"].as_str())
        .filter(|c| category_like(c))
        .collect();
    json!({
        "local": r["local"].as_bool().unwrap_or(false),
        "error_category": r["error_category"].as_str().filter(|c| category_like(c)),
        "warnings": warnings,
    })
}

// ---------------------------------------------------------------- the comparison

/// A saved outcome of `lgw verify`, the reference of the comparison.
#[derive(Debug)]
struct Baseline {
    file: PathBuf,
    started_at: String,
    installation_version: String,
    models: Vec<Value>,
}

impl Baseline {
    fn reference(&self) -> Value {
        json!({
            "file": self.file.display().to_string(),
            "started_at": self.started_at,
            "installation_version": self.installation_version,
        })
    }
}

fn read_baseline(file: &Path) -> Result<Baseline, String> {
    let file = std::path::absolute(file).map_err(|e| e.to_string())?;
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let output: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let result = &output["result"];
    let not_verify = || "non è un'uscita di lgw verify".to_string();
    if output["command"] != "verify" {
        return Err(not_verify());
    }
    let started_at = result["started_at"]
        .as_str()
        .filter(|_| parse_time(&result["started_at"]).is_some())
        .ok_or_else(not_verify)?;
    let installation_version = result["installation_version"]
        .as_str()
        .filter(|v| version_like(v))
        .ok_or_else(not_verify)?;
    let models = result["models"].as_array().ok_or_else(not_verify)?;
    Ok(Baseline {
        started_at: started_at.to_string(),
        installation_version: installation_version.to_string(),
        models: models.clone(),
        file,
    })
}

/// `0.9.0` or `0.9.0-rc.1`, as `version` in the schema of the output.
fn version_like(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers
            .iter()
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
}

fn baseline_invalid(file: &Path, reason: &str) -> Failure {
    Failure::new(
        Code::VerifyBaselineInvalid,
        format!(
            "Il file {} di --baseline non si legge o non è un'uscita di lgw verify: {reason}.",
            file.display()
        ),
        "Togli --baseline: il riferimento sarà l'ultimo esito salvato in verify/. Oppure indica un file salvato da lgw verify.",
    )
    .with_details(json!({ "file": file.display().to_string() }))
}

/// A file saved by `lgw verify`: `20261225T102000Z.json`. Only these are read and
/// removed; anything else in `verify/` stays as it is.
fn saved_name(name: &str) -> bool {
    let b = name.as_bytes();
    name.len() == 21
        && name.ends_with("Z.json")
        && b[8] == b'T'
        && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
}

/// The files saved in `verify/`, oldest first.
fn saved_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(saved_name))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// The newest outcome in `verify/`. Without one, or if it cannot be read, there is no
/// reference, and this outcome becomes the next one.
fn latest_baseline(dir: &Path, warnings: &mut Vec<Warning>) -> Option<Baseline> {
    let Some(file) = saved_files(dir).pop() else {
        warnings.push(Warning {
            code: WarningCode::VerifyNoBaseline,
            message: "Nessun esito precedente in verify/: questo diventa il riferimento della volta dopo.".into(),
        });
        return None;
    };
    match read_baseline(&file) {
        Ok(baseline) => Some(baseline),
        Err(reason) => {
            warnings.push(Warning {
                code: WarningCode::VerifyNoBaseline,
                message: format!(
                    "L'ultimo esito in verify/, {}, non si legge o non è un'uscita di lgw verify ({reason}): lo salto, e questo esito diventa il riferimento della volta dopo.",
                    file.display()
                ),
            });
            None
        }
    }
}

/// A model succeeds with a plan that has an attempt and a real request that did not fail.
fn succeeds(m: &Value) -> bool {
    m["preview"]["error"].is_null() && m["request"]["status"] != "error"
}

/// In the plan, every planned destination is on premises, and there is one.
fn local_plan(m: &Value) -> bool {
    m["preview"]["destinations"]
        .as_array()
        .is_some_and(|d| !d.is_empty() && d.iter().all(|d| d["local"] == true))
}

/// The destinations as a set: with the strategy `weighted` the order changes from one
/// request to the next.
fn destination_set(m: &Value) -> Value {
    let set: BTreeSet<String> = m["preview"]["destinations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| {
            json!({
                "deployment_id": d["deployment_id"],
                "local": d["local"],
                "translated": d["translated"],
            })
            .to_string()
        })
        .collect();
    Value::Array(
        set.iter()
            .filter_map(|d| serde_json::from_str(d).ok())
            .collect(),
    )
}

/// `comparison` of a model with the same one of the reference.
fn compare(before: &Value, after: &Value) -> Value {
    let mut changes = Vec::new();
    let mut change = |field: &str, b: Value, a: Value| {
        if b != a {
            changes.push(json!({ "field": field, "before": b, "after": a }));
        }
    };
    change(
        "preview.error",
        before["preview"]["error"].clone(),
        after["preview"]["error"].clone(),
    );
    change(
        "preview.destinations",
        destination_set(before),
        destination_set(after),
    );
    change(
        "request.status",
        before["request"]["status"].clone(),
        after["request"]["status"].clone(),
    );
    let receipts = before["receipt"].is_object() && after["receipt"].is_object();
    if receipts {
        for field in ["local", "error_category", "warnings"] {
            change(
                &format!("receipt.{field}"),
                before["receipt"][field].clone(),
                after["receipt"][field].clone(),
            );
        }
    }

    let mut regressed = Vec::new();
    if succeeds(before) && !succeeds(after) {
        regressed.push(if after["preview"]["error"].is_null() {
            "request.status"
        } else {
            "preview.error"
        });
    }
    if local_plan(before) && !local_plan(after) {
        regressed.push("preview.destinations");
    }
    if receipts && before["receipt"]["local"] == true && after["receipt"]["local"] != true {
        regressed.push("receipt.local");
    }
    let status = if !regressed.is_empty() {
        "regression"
    } else if !changes.is_empty() {
        "changed"
    } else {
        "same"
    };
    json!({ "status": status, "changes": changes, "regressed": regressed })
}

/// What the comparison adds besides `comparison` in every model.
struct Compared {
    removed: Vec<Value>,
}

/// Sets `comparison` in every model. `regressed` stays only until the warnings and the
/// failure are written, then [`regressions`] takes it out.
fn compare_all(models: &mut [Value], baseline: Option<&Baseline>) -> Compared {
    let Some(baseline) = baseline else {
        return Compared {
            removed: Vec::new(),
        };
    };
    let before: BTreeMap<&str, &Value> = baseline
        .models
        .iter()
        .filter_map(|m| Some((m["model_id"].as_str()?, m)))
        .collect();
    for m in models.iter_mut() {
        let comparison = match m["model_id"].as_str().and_then(|id| before.get(id)) {
            Some(b) => compare(b, m),
            None => json!({ "status": "new", "changes": [], "regressed": [] }),
        };
        m["comparison"] = comparison;
    }
    let now: BTreeSet<&str> = models
        .iter()
        .filter_map(|m| m["model_id"].as_str())
        .collect();
    let removed = baseline
        .models
        .iter()
        .filter(|m| {
            m["model_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && !now.contains(id))
        })
        .filter(|m| m["organization_id"].as_str().is_some_and(|o| !o.is_empty()))
        .map(|m| {
            json!({
                "organization_id": m["organization_id"],
                "model_id": m["model_id"],
                "model": m["model"].as_str().unwrap_or_default(),
            })
        })
        .collect();
    Compared { removed }
}

fn display_name(m: &Value) -> String {
    printable(m["model"].as_str().unwrap_or_default())
}

fn fields(changes: &Value, key: &str) -> Vec<String> {
    changes[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("field").and_then(Value::as_str).or(c.as_str()))
        .map(str::to_string)
        .collect()
}

/// Skipped, changed and failing models, one warning per code.
fn outcome_warnings(models: &[Value], compared: &Compared) -> Vec<Warning> {
    let mut warnings = Vec::new();
    let remote: Vec<String> = models
        .iter()
        .filter(|m| m["request"]["skipped_reason"] == "remote")
        .map(display_name)
        .collect();
    if !remote.is_empty() {
        warnings.push(warning(
            WarningCode::VerifyRemoteSkipped,
            "Solo anteprima, senza --allow-remote, per i modelli serviti fuori casa",
            &remote,
        ));
    }
    let changed: Vec<String> = models
        .iter()
        .filter(|m| m["comparison"]["status"] == "changed")
        .map(|m| {
            format!(
                "{} ({})",
                display_name(m),
                fields(&m["comparison"], "changes").join(", ")
            )
        })
        .collect();
    let removed: Vec<String> = compared.removed.iter().map(display_name).collect();
    let mut parts = Vec::new();
    if !changed.is_empty() {
        parts.push(format!(
            "Modelli diversi dal riferimento: {}.",
            named(&changed)
        ));
    }
    if !removed.is_empty() {
        parts.push(format!(
            "Modelli del riferimento che non ci sono più: {}.",
            named(&removed)
        ));
    }
    if !parts.is_empty() {
        warnings.push(Warning {
            code: WarningCode::VerifyChanged,
            message: parts.join(" "),
        });
    }
    // Failing, but not because of a regression: as before, new, or without a reference.
    let failing: Vec<String> = models
        .iter()
        .filter(|m| !succeeds(m) && m["comparison"]["status"] != "regression")
        .map(display_name)
        .collect();
    if !failing.is_empty() {
        warnings.push(warning(
            WarningCode::VerifyModelFailing,
            "Modelli che falliscono, come nel riferimento o perché nuovi",
            &failing,
        ));
    }
    warnings
}

/// The regressions, for `error.details`; takes `regressed` out of every comparison.
fn regressions(models: &mut [Value]) -> Vec<Value> {
    let mut found = Vec::new();
    for m in models.iter_mut() {
        let regressed = fields(&m["comparison"], "regressed");
        if let Some(c) = m["comparison"].as_object_mut() {
            c.remove("regressed");
        }
        if !regressed.is_empty() {
            found.push(json!({
                "organization_id": m["organization_id"],
                "model": m["model"],
                "fields": regressed,
            }));
        }
    }
    found
}

fn regression_failure(regressions: &[Value]) -> Option<Failure> {
    if regressions.is_empty() {
        return None;
    }
    let names: Vec<String> = regressions
        .iter()
        .map(|r| format!("{} ({})", display_name(r), fields(r, "fields").join(", ")))
        .collect();
    Some(
        Failure::new(
            Code::VerifyRegression,
            format!(
                "Modelli che prima riuscivano o restavano in casa, e ora no: {}.",
                named(&names)
            ),
            "Guarda result.models e lgw diagnose. Se l'aggiornamento è la causa, proponi alla persona di tornare indietro con lgw rollback (H5).",
        )
        .with_details(json!({ "models": regressions })),
    )
}

fn summary(models: &[Value]) -> Value {
    let count = |f: &dyn Fn(&Value) -> bool| models.iter().filter(|m| f(m)).count();
    let succeeded = count(&succeeds);
    json!({
        "models": models.len(),
        "succeeded": succeeded,
        "failed": models.len() - succeeded,
        "skipped": count(&|m| m["request"]["status"] == "skipped"),
        "regressions": count(&|m| m["comparison"]["status"] == "regression"),
        "changed": count(&|m| m["comparison"]["status"] == "changed"),
    })
}

fn text(result: &Value) -> String {
    let models = result["models"].as_array().map_or(&[][..], Vec::as_slice);
    let mut text = format!(
        "Verifica di {} modelli, versione {}, slot attivo {}\n",
        models.len(),
        result["installation_version"].as_str().unwrap_or_default(),
        result["active_slot"].as_str().unwrap_or_default()
    );
    for m in models {
        let outcome = match (succeeds(m), m["request"]["skipped_reason"].as_str()) {
            (true, Some("remote")) => "solo anteprima (fuori casa)".to_string(),
            (true, _) => "riuscito".to_string(),
            (false, Some(_)) => format!(
                "anteprima in errore ({})",
                printable(m["preview"]["error"].as_str().unwrap_or_default())
            ),
            (false, None) => match m["request"]["http_status"].as_u64() {
                Some(status) => format!("fallito (HTTP {status})"),
                None => "fallito (nessuna risposta)".to_string(),
            },
        };
        let comparison = match m["comparison"]["status"].as_str() {
            Some("same") => "uguale".to_string(),
            Some("new") => "nuovo".to_string(),
            Some(status) => format!(
                "{} ({})",
                if status == "regression" {
                    "REGRESSIONE"
                } else {
                    "cambiato"
                },
                fields(&m["comparison"], "changes").join(", ")
            ),
            None => String::new(),
        };
        text.push_str(&format!(
            "  {:<32} {outcome:<30} {comparison}\n",
            display_name(m)
        ));
    }
    match result["baseline"]["file"].as_str() {
        Some(file) => text.push_str(&format!(
            "Riferimento: {file} ({}, versione {})\n",
            result["baseline"]["started_at"]
                .as_str()
                .unwrap_or_default(),
            result["baseline"]["installation_version"]
                .as_str()
                .unwrap_or_default()
        )),
        None => text.push_str("Nessun riferimento: questo esito lo diventa per la volta dopo\n"),
    }
    text.push_str(&format!(
        "Esito salvato in {}\n",
        result["saved_to"].as_str().unwrap_or_default()
    ));
    text
}

// ---------------------------------------------------------------- the file

/// Saves the whole JSON output in `verify/<start>.json` with mode 600, and keeps the last
/// [`KEEP`]. The name is the start, to the second; if a file has it already, the next
/// second.
fn save(
    dir: &Path,
    started: OffsetDateTime,
    report: impl Fn(&Path) -> Report,
) -> Result<(PathBuf, Report), Failure> {
    private_dir(dir).map_err(|e| Failure::internal(format!("{}: {e}", dir.display())))?;
    let mut at = started;
    for _ in 0..3 {
        let file = dir.join(format!("{}.json", compact(at)));
        let report = report(&file);
        let mut text =
            serde_json::to_string_pretty(&report.to_json()).map_err(Failure::internal)?;
        text.push('\n');
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
        {
            Ok(mut f) => {
                f.write_all(text.as_bytes())
                    .and_then(|()| f.sync_all())
                    .map_err(|e| Failure::internal(format!("{}: {e}", file.display())))?;
                prune(dir);
                return Ok((file, report));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                at += time::Duration::seconds(1);
                if at > now() {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Err(e) => return Err(Failure::internal(format!("{}: {e}", file.display()))),
        }
    }
    Err(Failure::internal("verify/: no free name for the outcome"))
}

/// `20261225T102000Z`.
fn compact(t: OffsetDateTime) -> String {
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

/// Removes the oldest saved outcomes beyond [`KEEP`]. A file that cannot be removed stays:
/// it is not worth failing the verification.
fn prune(dir: &Path) {
    let files = saved_files(dir);
    let extra = files.len().saturating_sub(KEEP);
    for file in &files[..extra] {
        let _ = fs::remove_file(file);
    }
}

#[cfg(test)]
mod tests;
