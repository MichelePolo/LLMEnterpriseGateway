//! The catalog says what is true (phase 6.5a): capability defaults per family in the API
//! and in the snapshot, the real path of the traffic, the provider test that lists the
//! models of a self-hosted server or, for a vendor family, of Bifrost, and the context
//! window that deployments take from their server's default. Runs only with
//! `LGW_TEST_DATABASE_URL` (see `common`).

mod common;

use std::collections::HashMap;

use axum::extract::Query;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::harness_with_bifrost;
use serde_json::{Value, json};

/// An Ollama under `/ollama` that knows one chat model, loaded with the server default,
/// and a Bifrost under `/bifrost` that lists one OpenAI model.
async fn fake_servers() -> String {
    let app = Router::new()
        .route(
            "/bifrost/v1/models",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let data = if q.get("provider").map(String::as_str) == Some("openai") {
                    json!([{"id": "openai/gpt-5.4-nano", "context_length": 272000,
                        "max_output_tokens": 128000, "pricing": {"prompt": "0.0000002000"}}])
                } else {
                    json!([])
                };
                Json(json!({"data": data, "extra_fields": {"request_type": "list_models"}}))
            }),
        )
        .route(
            "/ollama/api/tags",
            get(|| async {
                Json(
                    json!({"models": [{"name": "qwen4:35b", "model": "qwen4:35b",
                    "details": {"parameter_size": "56.4B", "quantization_level": "Q4_K_M",
                        "context_length": 1048576},
                    "capabilities": ["completion", "tools", "thinking"]}]}),
                )
            }),
        )
        .route(
            "/ollama/api/show",
            post(|| async { Json(json!({"capabilities": ["completion", "tools", "thinking"]})) }),
        )
        .route(
            "/ollama/api/ps",
            get(|| async {
                Json(json!({"models": [{"name": "qwen4:35b", "context_length": 262144}]}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn catalog_defaults_traffic_and_provider_test() {
    let servers = fake_servers().await;
    let bifrost = format!("{servers}/bifrost");
    let Some(h) = harness_with_bifrost(&bifrost).await else {
        return;
    };
    let r = h
        .call(
            "POST",
            "/admin/v1/setup",
            &h.setup_token,
            &[],
            Some(json!({"administrator": {"email": "admin@example.com"}})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let token = r.body["access_token"]["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let org = r.body["organization_id"].as_str().unwrap().to_string();
    let base = format!("/admin/v1/organizations/{org}");
    let call = |method: &'static str, path: String, body: Option<Value>| {
        let h = &h;
        let token = token.clone();
        async move { h.call(method, &path, &token, &[], body).await }
    };
    let etag = h.etag("/admin/v1/installation/settings", &token).await;
    let r = h
        .call(
            "PUT",
            "/admin/v1/installation/settings",
            &token,
            &[("if-match", &etag)],
            Some(json!({"egress_allowlist": [{"cidr_or_host": "127.0.0.1/32"}]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Providers say how nodes reach them and which defaults their deployments take.
    let ollama_url = format!("{servers}/ollama");
    let r = call(
        "POST",
        format!("{base}/providers"),
        Some(json!({"name": "Ollama", "family": "ollama", "base_url": ollama_url})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(
        r.body["traffic"],
        json!({"via": "direct", "address": ollama_url})
    );
    assert_eq!(r.body["capability_defaults"]["tools"], json!(false));
    assert_eq!(
        r.body["capability_defaults"]["structured_output"],
        json!(true)
    );
    let ollama = r.body["id"].as_str().unwrap().to_string();
    let r = call(
        "POST",
        format!("{base}/providers"),
        Some(json!({"name": "OpenAI", "family": "openai"})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(
        r.body["traffic"],
        json!({"via": "bifrost", "address": bifrost})
    );
    assert_eq!(r.body["base_url"], json!("https://api.openai.com/v1"));
    let openai = r.body["id"].as_str().unwrap().to_string();

    // The provider test lists the models of a self-hosted server...
    let r = call("POST", format!("{base}/providers/{ollama}/test"), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["ok"], json!(true), "{}", r.body);
    assert_eq!(r.body["models"], json!(["qwen4:35b"]));
    // No num_ctx in the model file: no context of its own, only the model's maximum; the
    // loaded model shows the server default.
    assert_eq!(
        r.body["catalog"][0]["capabilities"],
        json!({"chat": true, "tools": true, "vision": false, "reasoning": true,
            "embeddings": false, "max_context_window": 1048576})
    );
    assert_eq!(
        r.body["default_context_window"],
        json!({"value": 262144, "model": "qwen4:35b"})
    );
    // ...and, for a vendor family, asks Bifrost, which holds the keys: names and token
    // limits only (its prices are not ours to read).
    let r = call("POST", format!("{base}/providers/{openai}/test"), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["models"], json!(["gpt-5.4-nano"]), "{}", r.body);
    assert_eq!(
        r.body["catalog"][0]["capabilities"],
        json!({"context_window": 272000, "max_output_tokens": 128000})
    );

    // Deployments left on "default" take the values of their family, in the API...
    let mut deployments = Vec::new();
    for (provider, model) in [(&openai, "gpt-5.4-nano"), (&ollama, "qwen4:35b")] {
        let r = call(
            "POST",
            format!("{base}/providers/{provider}/deployments"),
            Some(json!({"name": model, "upstream_model": model})),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["capability_overrides"], json!({}));
        deployments.push(r.body["id"].as_str().unwrap().to_string());
    }
    // The model's maximum, as the console fills it from the provider test.
    let r = call(
        "POST",
        format!("{base}/providers/{ollama}/deployments"),
        Some(json!({"name": "qwen-big", "upstream_model": "qwen4:35b",
            "capabilities": {"max_context_window": 1048576}})),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // No server default yet: the context is unknown.
    assert!(
        r.body["capabilities"].get("context_window").is_none(),
        "{}",
        r.body
    );
    let bounded = r.body["id"].as_str().unwrap().to_string();
    // A model that loses its tools in streaming, as some cloud models of Ollama do.
    let r = call(
        "POST",
        format!("{base}/providers/{ollama}/deployments"),
        Some(
            json!({"name": "cloud", "upstream_model": "qwen4:480b-cloud",
            "capabilities": {"tools": true, "streaming_tools": false}}),
        ),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["capabilities"]["streaming_tools"], json!(false));
    let lossy = r.body["id"].as_str().unwrap().to_string();
    let r = call(
        "GET",
        format!("{base}/providers/{openai}/deployments/{}", deployments[0]),
        None,
    )
    .await;
    assert_eq!(r.body["capabilities"]["tools"], json!(true), "{}", r.body);
    assert_eq!(r.body["capabilities"]["supports_n"], json!(true));
    // Not set, streaming_tools follows tools.
    assert_eq!(r.body["capabilities"]["streaming_tools"], json!(true));
    let r = call(
        "GET",
        format!("{base}/providers/{ollama}/deployments"),
        None,
    )
    .await;
    assert_eq!(
        r.body["data"][0]["capabilities"]["tools"],
        json!(false),
        "{}",
        r.body
    );

    // ...and in the snapshot the nodes route with.
    let snap = h.settled().await;
    let caps = &snap.deployment(&deployments[0]).unwrap().capabilities;
    assert!(caps.tools && caps.supports_n && caps.reasoning);
    // OpenAI receives the forwarded fields by default (snapshot 0.11, ADR-0058)...
    assert!(caps.logprobs);
    let caps = &snap.deployment(&deployments[1]).unwrap().capabilities;
    assert!(caps.chat && !caps.tools && caps.structured_output);
    assert_eq!(caps.context_window, None);
    // ...Ollama does not, until the administrator turns it on.
    assert!(!caps.logprobs);
    // streaming_tools reaches the nodes only when set: absent, they follow tools.
    assert_eq!(caps.streaming_tools, None);
    let caps = &snap.deployment(&lossy).unwrap().capabilities;
    assert!(caps.tools && !caps.streaming_tools());

    // The server default lives on the provider, and only self-hosted families have one.
    let vendor = format!("{base}/providers/{openai}");
    let etag = h.etag(&vendor, &token).await;
    let r = h
        .call(
            "PATCH",
            &vendor,
            &token,
            &[("if-match", &etag)],
            Some(json!({"default_context_window": 200000})),
        )
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(r.body["code"], json!("validation_failed"), "{}", r.body);
    let path = format!("{base}/providers/{ollama}");
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"default_context_window": 524288})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["default_context_window"], json!(524288));
    // Deployments without their own value follow it, up to the model's maximum...
    let r = call(
        "GET",
        format!("{base}/providers/{ollama}/deployments/{bounded}"),
        None,
    )
    .await;
    assert_eq!(r.body["capabilities"]["context_window"], json!(524288));
    let snap = h.settled().await;
    let window = |id: &str| snap.deployment(id).unwrap().capabilities.context_window;
    assert_eq!(window(&bounded), Some(524_288));
    // ...and without a known maximum the default is all there is.
    assert_eq!(window(&deployments[1]), Some(524_288));
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"default_context_window": 4194304})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let snap = h.settled().await;
    let window = |id: &str| snap.deployment(id).unwrap().capabilities.context_window;
    assert_eq!(window(&bounded), Some(1_048_576));
    // Removing it makes the context unknown again.
    let etag = h.etag(&path, &token).await;
    let r = h
        .call(
            "PATCH",
            &path,
            &token,
            &[("if-match", &etag)],
            Some(json!({"default_context_window": null})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["default_context_window"], json!(null));
    let snap = h.settled().await;
    assert_eq!(
        snap.deployment(&bounded)
            .unwrap()
            .capabilities
            .context_window,
        None
    );

    // Embedding deployments: a route serves embeddings from one vector space (rule 2 of
    // the embeddings), and a warning names the targets that never serve one.
    let mut embed = Vec::new();
    for model in ["nomic-embed-text", "all-minilm"] {
        let r = call(
            "POST",
            format!("{base}/providers/{ollama}/deployments"),
            Some(json!({"name": model, "upstream_model": model,
                "capabilities": {"chat": false, "embeddings": true}})),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        embed.push(r.body["id"].as_str().unwrap().to_string());
    }
    let r = call(
        "POST",
        format!("{base}/models"),
        Some(json!({
            "name": "embed-mixed",
            "route": {"strategy": "priority", "targets": [
                {"deployment_id": deployments[0], "priority": 0},
                {"deployment_id": embed[1], "priority": 2},
                {"deployment_id": embed[0], "priority": 1},
            ]},
            "allow_multiple_choices": true,
        })),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // gpt-5.4-nano has supports_n from its family: no warning about n.
    let warnings = r.body["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{}", r.body);
    let w = warnings[0].as_str().unwrap();
    assert!(
        w.contains("nomic-embed-text") && w.contains(&embed[1]) && !w.contains(&embed[0]),
        "{w}"
    );
}
