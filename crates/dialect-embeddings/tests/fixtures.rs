//! The embeddings translation checked against contract case 12 in
//! `spec/fixtures/canonical/0.2`.

use std::path::PathBuf;

use lgw_canonical::{
    ClientContext, EmbeddingRequest, EmbeddingResponse, ErrorCategory, ProviderOrigin, UsageSource,
    VectorEncoding,
};
use lgw_dialect_embeddings::{
    check_dimensions, decode_vector, egress, encode_vector, estimated_usage, ingress,
};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};

const CASE: &str = "12-embeddings";

fn json(file: &str) -> Value {
    let p: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "../../spec/fixtures/canonical/0.2",
        CASE,
        file,
    ]
    .iter()
    .collect();
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&text).unwrap()
}

fn canonical_request(file: &str) -> EmbeddingRequest {
    serde_json::from_value(json(file)).unwrap()
}

fn canonical_response() -> EmbeddingResponse {
    serde_json::from_value(json("canonical.embedding-response.json")).unwrap()
}

/// Parses a client body with the same client context and id as the canonical file.
fn parse(body: &Value, like: &EmbeddingRequest) -> (EmbeddingRequest, Vec<String>) {
    ingress::parse_request(body, like.id.clone(), like.client.clone()).unwrap()
}

fn client() -> ClientContext {
    canonical_request("canonical.embedding-request.json").client
}

fn parse_err(body: Value) -> lgw_canonical::CanonicalError {
    ingress::parse_request(&body, "req".into(), client()).unwrap_err()
}

#[test]
fn ingress_requests_match_the_canonical_form() {
    for (client_file, canonical_file) in [
        (
            "embeddings.request.json",
            "canonical.embedding-request.json",
        ),
        (
            "embeddings.request.tokens.json",
            "canonical.embedding-request.tokens.json",
        ),
    ] {
        let expected = canonical_request(canonical_file);
        let (got, dropped) = parse(&json(client_file), &expected);
        assert_eq!(got, expected, "{client_file}");
        assert!(dropped.is_empty(), "{client_file}: {dropped:?}");
    }
}

#[test]
fn a_single_string_or_token_list_is_one_input() {
    let like = canonical_request("canonical.embedding-request.json");
    let (text, _) = parse(&json!({"model": "m", "input": "ciao"}), &like);
    assert_eq!(text.inputs.len(), 1);
    let (tokens, _) = parse(&json!({"model": "m", "input": [1, 2, 3]}), &like);
    assert_eq!(
        serde_json::to_value(&tokens.inputs).unwrap(),
        json!([{"type": "tokens", "tokens": [1, 2, 3]}])
    );
}

#[test]
fn unknown_fields_are_reported_and_user_is_ignored() {
    let like = canonical_request("canonical.embedding-request.json");
    let (_, dropped) = parse(
        &json!({"model": "m", "input": "x", "user": "u1", "truncate": true}),
        &like,
    );
    assert_eq!(dropped, vec!["truncate".to_string()]);
}

#[test]
fn malformed_requests_name_the_field() {
    for (body, field) in [
        (json!({"input": "x"}), "model"),
        (json!({"model": "m"}), "input"),
        (json!({"model": "m", "input": []}), "input"),
        (json!({"model": "m", "input": ["a", [1]]}), "input"),
        (json!({"model": "m", "input": [[1], []]}), "input[1]"),
        (json!({"model": "m", "input": [-1]}), "input"),
        (
            json!({"model": "m", "input": "x", "encoding_format": "int8"}),
            "encoding_format",
        ),
        (
            json!({"model": "m", "input": "x", "dimensions": 0}),
            "dimensions",
        ),
        (
            json!({"model": "m", "input": "x", "dimensions": "4"}),
            "dimensions",
        ),
    ] {
        let err = parse_err(body.clone());
        assert_eq!(err.category, ErrorCategory::InvalidRequest, "{body}");
        assert_eq!(err.field.as_deref(), Some(field), "{body}");
    }
}

#[test]
fn egress_always_asks_for_base64() {
    let req = canonical_request("canonical.embedding-request.json");
    assert_eq!(
        egress::build_request(&req, "nomic-embed-text"),
        json("embeddings.provider-request.json")
    );
    let tokens = canonical_request("canonical.embedding-request.tokens.json");
    assert_eq!(
        egress::build_request(&tokens, "text-embedding-3-small"),
        json!({
            "model": "text-embedding-3-small",
            "input": [[791, 8415, 374, 22549, 13]],
            "encoding_format": "base64",
        })
    );
}

fn origin() -> ProviderOrigin {
    canonical_response().deployment.unwrap()
}

#[test]
fn egress_decodes_base64_into_the_canonical_vectors() {
    let req = canonical_request("canonical.embedding-request.json");
    let got = egress::parse_response(
        &json("embeddings.provider-response.json"),
        &req,
        "resp_12".into(),
        origin(),
    )
    .unwrap();
    assert_eq!(got, canonical_response());
}

#[test]
fn egress_accepts_numbers_out_of_order_and_estimates_missing_usage() {
    let req = canonical_request("canonical.embedding-request.json");
    let body = json!({"data": [
        {"index": 1, "embedding": [-0.5, 0.375, 0.0625, -0.625]},
        {"index": 0, "embedding": [0.5, -0.25, 0.125, 0.75]},
    ]});
    let got = egress::parse_response(&body, &req, "resp_12".into(), origin()).unwrap();
    assert_eq!(got.embeddings, canonical_response().embeddings);
    assert_eq!(got.usage.source, UsageSource::Estimated);
    // 26 + 22 bytes of text, four per token.
    assert_eq!(got.usage.input_tokens, 12);
    assert_eq!(got.usage, estimated_usage(&req));
}

#[test]
fn egress_refuses_a_response_that_does_not_match_the_inputs() {
    let req = canonical_request("canonical.embedding-request.json");
    for body in [
        json!({"data": [{"index": 0, "embedding": [0.5]}]}),
        json!({"data": [{"index": 0, "embedding": [0.5]}, {"index": 0, "embedding": [0.5]}]}),
        json!({"data": [{"index": 0, "embedding": "AAA"}, {"index": 1, "embedding": [0.5]}]}),
        json!({"object": "list"}),
    ] {
        let err = egress::parse_response(&body, &req, "r".into(), origin()).unwrap_err();
        assert_eq!(err.category, ErrorCategory::ProviderError, "{body}");
        assert!(!err.retryable);
    }
}

#[test]
fn the_client_gets_the_encoding_it_asked_for() {
    let resp = canonical_response();
    let base64: Value =
        serde_json::from_slice(&ingress::render_response(&resp, VectorEncoding::Base64)).unwrap();
    assert_eq!(base64, json("embeddings.response.json"));
    let float = String::from_utf8(ingress::render_response(&resp, VectorEncoding::Float)).unwrap();
    assert!(
        float.contains(r#""embedding":[0.5,-0.25,0.125,0.75]"#),
        "{float}"
    );
}

#[test]
fn float32_numbers_are_written_short() {
    let mut resp = canonical_response();
    resp.embeddings[0].vector = vec![0.1, -0.007_013_421];
    let text = String::from_utf8(ingress::render_response(&resp, VectorEncoding::Float)).unwrap();
    assert!(text.contains("[0.1,-0.007013421]"), "{text}");
}

#[test]
fn base64_round_trips_float32() {
    let v = vec![0.1f32, -3.5, f32::MIN_POSITIVE, 1e30];
    assert_eq!(decode_vector(&encode_vector(&v)), Some(v));
    assert_eq!(decode_vector("AAA="), None);
    assert_eq!(decode_vector("not base64"), None);
}

#[test]
fn the_payload_keeps_the_dimensions_not_the_vectors() {
    assert_eq!(
        ingress::render_without_vectors(&canonical_response()),
        json!({
            "object": "list",
            "data": [
                {"object": "embedding", "index": 0, "dimensions": 4},
                {"object": "embedding", "index": 1, "dimensions": 4},
            ],
            "model": "embed-local",
            "usage": {"prompt_tokens": 17, "total_tokens": 17},
        })
    );
}

#[test]
fn vectors_of_another_length_are_not_retryable() {
    let req = canonical_request("canonical.embedding-request.json");
    let mut resp = canonical_response();
    assert!(check_dimensions(&req, &resp).is_ok());
    resp.embeddings[1].vector.push(0.0);
    let err = check_dimensions(&req, &resp).unwrap_err();
    assert_eq!(err.category, ErrorCategory::UnsupportedFeature);
    assert!(!err.retryable);
    assert_eq!(err.field.as_deref(), Some("dimensions"));
    let unconstrained = canonical_request("canonical.embedding-request.tokens.json");
    assert!(check_dimensions(&unconstrained, &resp).is_ok());
}
