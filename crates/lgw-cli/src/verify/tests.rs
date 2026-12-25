use super::*;
use crate::testing::{Reply, Request, serve};

fn page(items: Value) -> Reply {
    Reply::json(
        200,
        &json!({"data": items, "next_cursor": null}).to_string(),
    )
}

fn path(r: &Request) -> String {
    r.request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string()
}

fn method(r: &Request) -> &str {
    r.request_line.split_whitespace().next().unwrap_or_default()
}

fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

fn plan(destinations: Value, error: Value) -> Reply {
    Reply::json(
        200,
        &json!({
            "object": "gateway.plan", "request_id": "req_plan", "model": "m",
            "dialect": "chat_completions", "config_version": 8, "strategy": "priority",
            "max_attempts": 2, "mode": "compatible", "destinations": destinations, "error": error,
        })
        .to_string(),
    )
}

fn planned(id: &str, family: &str, local: bool, attempt: u64) -> Value {
    json!({"position": attempt, "deployment_id": id, "provider_family": family, "local": local,
           "planned": true, "attempt": attempt, "translated": false, "warnings": []})
}

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let root =
            std::env::temp_dir().join(format!("lgw-cli-verify-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        private_dir(&root).unwrap();
        Temp(root)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_model_gets_a_preview_and_a_request_on_premises_with_keys_revoked_at_the_end() {
    let token = Secret::new("lgw_adm_test_token".into());
    let (admin_port, admin_requests) = serve(vec![
        page(json!([{"id": "org_1", "status": "active"}, {"id": "org_2", "status": "suspended"}])),
        page(json!([
            {"id": "mdl_q", "name": "qwen", "enabled": true},
            {"id": "mdl_c", "name": "claude-sonnet", "project_ids": ["prj_2"]},
            {"id": "mdl_e", "name": "nomic", "enabled": true},
            {"id": "mdl_off", "name": "off", "enabled": false}
        ])),
        page(json!([
            {"id": "prj_1", "is_default": true, "status": "active"},
            {"id": "prj_2", "is_default": false, "status": "active"}
        ])),
        Reply::json(201, r#"{"id": "key_1", "secret": "lgw_secret_one"}"#).header("etag", "\"1\""),
        Reply::json(201, r#"{"id": "key_2", "secret": "lgw_secret_two"}"#).header("etag", "\"1\""),
        Reply::json(
            200,
            r#"{"version": 8, "nodes_total": 1, "nodes_applied": 0}"#,
        ),
        Reply::json(
            200,
            r#"{"version": 8, "nodes_total": 1, "nodes_applied": 1}"#,
        ),
        Reply::json(200, r#"{"id": "key_1", "status": "revoked"}"#),
        Reply::json(200, r#"{"id": "key_2", "status": "revoked"}"#),
        page(json!([
            {"request_id": "req_q", "local": true, "warnings": [
                {"code": "parameter_dropped", "field": "a"}, {"code": "parameter_dropped", "field": "b"}]},
            {"request_id": "req_e", "local": true, "error_category": null, "warnings": []},
            {"request_id": "req_not_ours", "local": false}
        ])),
    ]);
    let removed_chat = json!([{"position": 1, "deployment_id": "dep_e", "provider_family": "ollama",
        "local": true, "planned": false, "removed_by": {"reason": "capability", "capabilities": ["chat"]}}]);
    let (node_port, node_requests) = serve(vec![
        plan(json!([planned("dep_q", "ollama", true, 1)]), Value::Null),
        Reply::status(200).header("x-gateway-request-id", "req_q"),
        plan(
            json!([planned("dep_c", "anthropic", false, 1)]),
            Value::Null,
        ),
        plan(
            removed_chat,
            json!({"code": "unsupported_feature", "message": "no chat"}),
        ),
        plan(json!([planned("dep_e", "ollama", true, 1)]), Value::Null),
        Reply::status(429).header("retry-after", "0"),
        Reply::status(200).header("x-gateway-request-id", "req_e"),
    ]);
    let api = Admin {
        port: admin_port,
        uid: uid(),
        token: &token,
        command: COMMAND,
    };
    let node = Node {
        port: node_port,
        uid: uid(),
    };
    let targets = targets(&api).unwrap();
    assert_eq!(targets.len(), 3);
    assert_eq!(targets[1].project_id, "prj_2");
    let checked = Check {
        api: &api,
        node: &node,
        slot: Slot::A,
        allow_remote: false,
        started: at("2026-12-25T10:00:00Z"),
        timeout: Duration::from_secs(60),
        deadline: Instant::now() + Duration::from_secs(60),
    }
    .models(&targets)
    .unwrap();

    assert!(checked.missing.is_empty());
    let [qwen, claude, nomic] = &checked.models[..] else {
        panic!("three models");
    };
    assert_eq!(qwen["dialect"], "chat_completions");
    assert_eq!(qwen["request"]["status"], "success");
    assert_eq!(qwen["request"]["request_id"], "req_q");
    assert_eq!(
        qwen["receipt"],
        json!({"local": true, "error_category": null, "warnings": ["parameter_dropped"]})
    );
    assert_eq!(
        qwen["preview"]["destinations"],
        json!([{"deployment_id": "dep_q", "provider_family": "ollama", "local": true, "translated": false}])
    );
    // Served only off the premises: a preview, and no real request without --allow-remote.
    assert_eq!(claude["request"]["status"], "skipped");
    assert_eq!(claude["request"]["skipped_reason"], "remote");
    assert_eq!(claude["receipt"], Value::Null);
    // Without chat, the plan of the gateway sends it to the embeddings.
    assert_eq!(nomic["dialect"], "embeddings");
    assert_eq!(nomic["request"]["status"], "success");
    assert_eq!(nomic["request"]["request_id"], "req_e");

    let node: Vec<Request> = node_requests.try_iter().collect();
    assert_eq!(node.len(), 7);
    assert_eq!(path(&node[0]), "/v1/chat/completions");
    assert_eq!(node[0].header("x-gateway-dry-run"), Some("?1"));
    assert_eq!(
        node[0].header("authorization"),
        Some("Bearer lgw_secret_one")
    );
    assert_eq!(node[0].header("x-gateway-constraints"), None);
    assert_eq!(node[1].header("x-gateway-dry-run"), None);
    assert_eq!(node[1].header("x-gateway-constraints"), Some("local"));
    assert_eq!(
        node[1].json(),
        json!({"model": "qwen", "messages": [{"role": "user", "content": "Reply with the word ok."}], "max_tokens": 16})
    );
    assert_eq!(
        node[2].header("authorization"),
        Some("Bearer lgw_secret_two")
    );
    assert_eq!(path(&node[4]), "/v1/embeddings");
    assert_eq!(
        node[6].json(),
        json!({"model": "nomic", "input": "lgw verify"})
    );

    let admin: Vec<Request> = admin_requests.try_iter().collect();
    assert_eq!(
        path(&admin[3]),
        "/admin/v1/organizations/org_1/projects/prj_1/keys"
    );
    let key = admin[3].json();
    assert_eq!(key["name"], "lgw verify 2026-12-25T10:00:00Z");
    assert_eq!(key["expires_at"], "2026-12-25T10:06:00Z");
    assert_eq!(
        admin[3].header("x-gateway-change-reason"),
        Some("lgw verify")
    );
    assert_eq!(method(&admin[7]), "POST");
    assert_eq!(
        path(&admin[7]),
        "/admin/v1/organizations/org_1/projects/prj_1/keys/key_1/revoke"
    );
    assert_eq!(admin[7].header("if-match"), Some("\"1\""));
    assert_eq!(
        path(&admin[8]),
        "/admin/v1/organizations/org_1/projects/prj_2/keys/key_2/revoke"
    );
    assert!(
        path(&admin[9]).starts_with(
            "/admin/v1/usage/receipts?organization_id=org_1&key_id=key_1&from=2026-12-25T09%3A59%3A00Z"
        ),
        "{}",
        path(&admin[9])
    );
    let all = serde_json::to_string(&checked.models).unwrap();
    assert!(!all.contains("lgw_secret"));
}

#[test]
fn a_key_that_cannot_be_created_revokes_those_created_before() {
    let token = Secret::new("lgw_adm_test_token".into());
    let (admin_port, admin_requests) = serve(vec![
        Reply::json(201, r#"{"id": "key_1", "secret": "lgw_secret_one"}"#).header("etag", "\"3\""),
        Reply::json(403, r#"{"title": "Forbidden"}"#),
        Reply::json(200, r#"{"id": "key_1", "status": "revoked"}"#),
    ]);
    let api = Admin {
        port: admin_port,
        uid: uid(),
        token: &token,
        command: COMMAND,
    };
    let target = |project: &str| Target {
        organization_id: "org_1".into(),
        model_id: format!("mdl_{project}"),
        model: "m".into(),
        project_id: project.into(),
    };
    let failure = Keys::create(
        &api,
        &[target("prj_1"), target("prj_2")],
        at("2026-12-25T10:00:00Z"),
        Duration::from_secs(60),
    )
    .err()
    .expect("the second key is refused");
    assert_eq!(failure.code, Code::ApiRequestRefused);
    let admin: Vec<Request> = admin_requests.try_iter().collect();
    assert_eq!(
        path(&admin[2]),
        "/admin/v1/organizations/org_1/projects/prj_1/keys/key_1/revoke"
    );
    assert_eq!(admin[2].header("if-match"), Some("\"3\""));
}

#[test]
fn a_preview_error_skips_the_request_and_a_missing_receipt_is_named() {
    let token = Secret::new("lgw_adm_test_token".into());
    let (admin_port, _admin_requests) = serve(vec![page(json!([]))]);
    let (node_port, node_requests) = serve(vec![
        Reply::json(404, r#"{"error": {"message": "model not found"}}"#),
        plan(json!([planned("dep_q", "ollama", true, 1)]), Value::Null),
        Reply::status(502).header("x-gateway-request-id", "req_q"),
    ]);
    let api = Admin {
        port: admin_port,
        uid: uid(),
        token: &token,
        command: COMMAND,
    };
    let check = Check {
        api: &api,
        node: &Node {
            port: node_port,
            uid: uid(),
        },
        slot: Slot::B,
        allow_remote: false,
        started: at("2026-12-25T10:00:00Z"),
        timeout: Duration::from_secs(60),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let target = |name: &str| Target {
        organization_id: "org_1".into(),
        model_id: format!("mdl_{name}"),
        model: name.into(),
        project_id: "prj_1".into(),
    };
    let key = Secret::new("lgw_secret".into());
    let hidden = check.model(&target("hidden"), &key).unwrap();
    assert_eq!(hidden["preview"]["error"], "http_404");
    assert_eq!(hidden["request"]["skipped_reason"], "preview_error");
    let broken = check.model(&target("broken"), &key).unwrap();
    assert_eq!(broken["request"]["status"], "error");
    assert_eq!(broken["request"]["http_status"], 502);
    assert_eq!(node_requests.try_iter().count(), 3);

    // The deadline has passed: one read, and the receipt is still missing.
    let keys = Keys {
        api: &api,
        keys: vec![Key {
            organization_id: "org_1".into(),
            project_id: "prj_1".into(),
            id: "key_1".into(),
            etag: None,
            secret: Secret::new("lgw_secret".into()),
        }],
        // Revoked already: nothing to do when dropped.
        revoked: true,
    };
    let late = Check {
        deadline: Instant::now(),
        ..check
    };
    let mut models = vec![hidden, broken];
    let missing = late.receipts(&keys, &mut models).unwrap();
    assert_eq!(missing, ["broken"]);
    assert_eq!(models[1]["receipt"], Value::Null);
}

#[test]
fn a_huge_retry_after_is_not_waited_and_does_not_overflow() {
    let (port, requests) = serve(vec![
        Reply::status(429).header("retry-after", "18446744073709551615"),
    ]);
    let node = Node { port, uid: uid() };
    let answer = node
        .post_with_retry(
            "/v1/chat/completions",
            &Secret::new("lgw_secret".into()),
            &json!({}),
            &[],
            Instant::now() + Duration::from_secs(30),
            false,
        )
        .unwrap()
        .expect("an answer");
    assert_eq!(answer.status, 429);
    assert_eq!(requests.try_iter().count(), 1);
}

#[test]
fn keys_dropped_without_revoke_are_revoked() {
    let token = Secret::new("lgw_adm_test_token".into());
    let (admin_port, admin_requests) = serve(vec![
        Reply::json(201, r#"{"id": "key_1", "secret": "lgw_secret_one"}"#).header("etag", "\"1\""),
        Reply::json(200, r#"{"id": "key_1", "status": "revoked"}"#),
    ]);
    let api = Admin {
        port: admin_port,
        uid: uid(),
        token: &token,
        command: COMMAND,
    };
    let target = Target {
        organization_id: "org_1".into(),
        model_id: "mdl_1".into(),
        model: "m".into(),
        project_id: "prj_1".into(),
    };
    // As after a panic between creation and revocation.
    drop(
        Keys::create(
            &api,
            &[target],
            at("2026-12-25T10:00:00Z"),
            Duration::from_secs(60),
        )
        .unwrap(),
    );
    let admin: Vec<Request> = admin_requests.try_iter().collect();
    assert_eq!(
        path(&admin[1]),
        "/admin/v1/organizations/org_1/projects/prj_1/keys/key_1/revoke"
    );
}

#[test]
fn the_key_goes_to_the_project_that_sees_the_model() {
    let active = ["prj_default", "prj_a", "prj_b"];
    let sees = |ids: Value| project_for(&json!({"project_ids": ids}), "prj_default", &active);
    assert_eq!(
        project_for(&json!({}), "prj_default", &active),
        "prj_default"
    );
    assert_eq!(sees(json!([])), "prj_default");
    assert_eq!(sees(json!(["prj_b", "prj_default"])), "prj_default");
    assert_eq!(sees(json!(["prj_archived", "prj_b"])), "prj_b");
    assert_eq!(sees(json!(["prj_archived"])), "prj_default");
}

fn outcome(error: Value, destinations: Value, status: &str, receipt: Value) -> Value {
    json!({
        "organization_id": "org_1", "model_id": "mdl_1", "model": "qwen", "project_id": "prj_1",
        "dialect": "chat_completions",
        "preview": {"error": error, "destinations": destinations},
        "request": {"status": status, "skipped_reason": null, "http_status": null, "request_id": null},
        "receipt": receipt, "comparison": null,
    })
}

fn dest(id: &str, local: bool) -> Value {
    json!({"deployment_id": id, "provider_family": "ollama", "local": local, "translated": false})
}

#[test]
fn the_comparison_tells_regressions_from_changes() {
    let local = json!({"local": true, "error_category": null, "warnings": []});
    let ok = outcome(
        Value::Null,
        json!([dest("dep_a", true), dest("dep_b", true)]),
        "success",
        local.clone(),
    );

    // The order of a weighted route changes from a request to the next.
    let swapped = outcome(
        Value::Null,
        json!([dest("dep_b", true), dest("dep_a", true)]),
        "success",
        local.clone(),
    );
    assert_eq!(compare(&ok, &swapped)["status"], "same");

    let failing = outcome(
        Value::Null,
        json!([dest("dep_a", true), dest("dep_b", true)]),
        "error",
        json!({"local": true, "error_category": "provider_unavailable", "warnings": []}),
    );
    let c = compare(&ok, &failing);
    assert_eq!(c["status"], "regression");
    assert_eq!(c["regressed"], json!(["request.status"]));
    assert_eq!(
        fields(&c, "changes"),
        ["request.status", "receipt.error_category"]
    );

    // It went out of the premises: a regression, though it still answers.
    let remote = outcome(
        Value::Null,
        json!([dest("dep_a", true), dest("dep_x", false)]),
        "success",
        Value::Null,
    );
    let c = compare(&ok, &remote);
    assert_eq!(c["regressed"], json!(["preview.destinations"]));
    // Without a receipt on one side, the receipts are not compared.
    assert_eq!(fields(&c, "changes"), ["preview.destinations"]);

    let translated = outcome(
        Value::Null,
        json!([{"deployment_id": "dep_a", "provider_family": "ollama", "local": true, "translated": true}, dest("dep_b", true)]),
        "success",
        local.clone(),
    );
    assert_eq!(compare(&ok, &translated)["status"], "changed");

    // Failing as before is not a regression.
    let gone = outcome(json!("http_404"), json!([]), "skipped", Value::Null);
    assert_eq!(compare(&gone, &gone)["status"], "same");
    let c = compare(&ok, &gone);
    assert_eq!(
        c["regressed"],
        json!(["preview.error", "preview.destinations"])
    );
}

#[test]
fn compared_models_give_warnings_a_summary_and_the_regressions() {
    let baseline = Baseline {
        file: PathBuf::from("/opt/lgw/verify/20261225T100000Z.json"),
        started_at: "2026-12-25T10:00:00Z".into(),
        installation_version: "0.8.1".into(),
        models: vec![
            outcome(
                Value::Null,
                json!([dest("dep_a", true)]),
                "success",
                Value::Null,
            ),
            json!({"organization_id": "org_1", "model_id": "mdl_old", "model": "old\u{1b}[2J"}),
        ],
    };
    let mut new = outcome(json!("http_404"), json!([]), "skipped", Value::Null);
    new["model_id"] = json!("mdl_new");
    new["model"] = json!("nuovo");
    let mut models = vec![
        outcome(
            Value::Null,
            json!([dest("dep_a", true)]),
            "error",
            Value::Null,
        ),
        new,
    ];
    let compared = compare_all(&mut models, Some(&baseline));
    let warnings = outcome_warnings(&models, &compared);
    let codes: Vec<&str> = warnings.iter().map(|w| w.code.as_str()).collect();
    assert_eq!(codes, ["verify.changed", "verify.model_failing"]);
    assert!(
        warnings[0].message.contains("old\\u{001B}[2J"),
        "{}",
        warnings[0].message
    );
    assert!(warnings[1].message.contains("nuovo"));
    assert_eq!(compared.removed[0]["model_id"], "mdl_old");

    let regressions = regressions(&mut models);
    assert_eq!(
        regressions,
        [json!({"organization_id": "org_1", "model": "qwen", "fields": ["request.status"]})]
    );
    assert!(models[0]["comparison"].get("regressed").is_none());
    assert_eq!(
        models[1]["comparison"],
        json!({"status": "new", "changes": []})
    );
    let failure = regression_failure(&regressions).unwrap();
    assert_eq!(failure.code, Code::VerifyRegression);
    assert_eq!(
        summary(&models),
        json!({"models": 2, "succeeded": 0, "failed": 2, "skipped": 1, "regressions": 1, "changed": 0})
    );
}

#[test]
fn outcomes_are_saved_private_and_the_last_twenty_kept() {
    let temp = Temp::new("save");
    let dir = temp.0.join("verify");
    private_dir(&dir).unwrap();
    for day in 1..=26 {
        fs::write(dir.join(format!("202612{day:02}T100000Z.json")), "{}").unwrap();
    }
    fs::write(dir.join("note.json"), "mine").unwrap();
    let started = at("2026-12-26T10:00:00Z");
    let report = |file: &Path| {
        Report::success(
            Command::Verify,
            false,
            json!({"saved_to": file.display().to_string()}),
            "",
        )
    };
    let (file, _) = save(&dir, started, report).unwrap();
    // The name of the 26th was taken: the next second.
    assert_eq!(file, dir.join("20261226T100001Z.json"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["command"], "verify");
    assert_eq!(saved["result"]["saved_to"], file.display().to_string());
    let files = saved_files(&dir);
    assert_eq!(files.len(), KEEP);
    assert_eq!(files.last(), Some(&file));
    assert!(dir.join("note.json").exists());
}

#[test]
fn the_reference_is_the_last_saved_outcome_of_lgw_verify() {
    let temp = Temp::new("baseline");
    let dir = temp.0.join("verify");
    let mut warnings = Vec::new();
    assert!(latest_baseline(&dir, &mut warnings).is_none());
    assert_eq!(warnings[0].code, WarningCode::VerifyNoBaseline);

    private_dir(&dir).unwrap();
    let saved = json!({"command": "verify", "ok": false, "result": {
        "started_at": "2026-12-25T10:00:00Z", "installation_version": "0.8.1", "models": []}});
    fs::write(dir.join("20261225T100000Z.json"), saved.to_string()).unwrap();
    let mut warnings = Vec::new();
    let baseline = latest_baseline(&dir, &mut warnings).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(
        baseline.reference(),
        json!({"file": dir.join("20261225T100000Z.json").display().to_string(),
               "started_at": "2026-12-25T10:00:00Z", "installation_version": "0.8.1"})
    );

    fs::write(
        dir.join("20261225T110000Z.json"),
        r#"{"command": "status", "result": {}}"#,
    )
    .unwrap();
    let mut warnings = Vec::new();
    assert!(latest_baseline(&dir, &mut warnings).is_none());
    assert!(warnings[0].message.contains("20261225T110000Z.json"));
    let failure = baseline_invalid(
        &dir.join("20261225T110000Z.json"),
        &read_baseline(&dir.join("20261225T110000Z.json")).unwrap_err(),
    );
    assert_eq!(failure.code, Code::VerifyBaselineInvalid);
    assert!(read_baseline(&dir.join("nothing.json")).is_err());
}

#[test]
fn only_installations_with_preview_and_receipts_are_verified() {
    assert!(supported("0.6.0").is_ok());
    assert!(supported("0.9.0").is_ok());
    for old in ["0.5.0", "0.5.9", "dev"] {
        assert_eq!(
            supported(old).unwrap_err().code,
            Code::VerifyUnsupported,
            "{old}"
        );
    }
    for version in ["0.9.0", "10.0.1-rc.1"] {
        assert!(version_like(version), "{version}");
    }
    for other in ["0.9", "0.9.0\u{1b}[2J", "v0.9.0", "0.9.0-", ""] {
        assert!(!version_like(other), "{other}");
    }
    assert!(saved_name("20261225T102000Z.json"));
    for other in [
        "20261225T102000Z.json.bak",
        "2026122xT102000Z.json",
        "note.json",
    ] {
        assert!(!saved_name(other), "{other}");
    }
}

const SCHEMA: &str = include_str!("../../../../spec/schemas/lgw/0.1/output.schema.json");

fn valid(output: &Value) {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(output)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}\n{output:#}");
}

#[test]
fn the_output_follows_the_contract_with_and_without_regressions() {
    let head = || Head {
        started: at("2026-12-25T10:20:00Z"),
        version: "0.9.0".into(),
        slot: Slot::B,
        allow_remote: false,
    };
    let receipt = json!({"local": true, "error_category": null, "warnings": []});
    let baseline = Baseline {
        file: PathBuf::from("/opt/lgw/verify/20261225T100500Z.json"),
        started_at: "2026-12-25T10:05:00Z".into(),
        installation_version: "0.8.1".into(),
        models: vec![outcome(
            Value::Null,
            json!([dest("dep_a", true)]),
            "success",
            receipt.clone(),
        )],
    };
    let broken = Checked {
        models: vec![outcome(
            Value::Null,
            json!([dest("dep_a", true)]),
            "error",
            json!({"local": true, "error_category": "provider_unavailable", "warnings": []}),
        )],
        missing: Vec::new(),
    };
    let file = Path::new("/opt/lgw/verify/20261225T102000Z.json");
    let report = Outcome::new(head(), broken, Some(baseline), Vec::new()).report(file);
    let output = report.to_json();
    valid(&output);
    assert_eq!(output["exit_code"], 8);
    assert_eq!(output["error"]["code"], "verify.regression");
    assert_eq!(
        output["result"]["models"][0]["comparison"]["status"],
        "regression"
    );
    assert!(report.text.contains("REGRESSIONE"), "{}", report.text);

    let first = Checked {
        models: vec![outcome(
            Value::Null,
            json!([dest("dep_a", true)]),
            "success",
            Value::Null,
        )],
        missing: vec!["qwen".into()],
    };
    let mut warnings = Vec::new();
    latest_baseline(Path::new("/nonexistent/verify"), &mut warnings);
    let output = Outcome::new(head(), first, None, warnings)
        .report(file)
        .to_json();
    valid(&output);
    assert_eq!(output["exit_code"], 0);
    let codes: Vec<&str> = output["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert_eq!(codes, ["verify.no_baseline", "verify.receipts_missing"]);
    assert_eq!(output["result"]["models"][0]["comparison"], Value::Null);

    valid(&no_models(&head()).to_json());
}
