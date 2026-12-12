//! The Responses translation checked against the canonical contract cases.

use std::path::PathBuf;

use lgw_canonical::{CanonicalRequest, ProviderFamily, ProviderOrigin};
use pretty_assertions::assert_eq;
use serde_json::Value;

fn case(name: &str, file: &str) -> String {
    let p: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "../../spec/fixtures/canonical/0.1",
        name,
        file,
    ]
    .iter()
    .collect();
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn client_requests_become_canonical() {
    let origin = ProviderOrigin {
        family: ProviderFamily::Openai,
        deployment: "dep_openai_main".into(),
        model: Some("gpt-x".into()),
    };
    for (name, expected) in [
        ("01-text-simple", "canonical.request.responses.json"),
        ("04-parallel-tool-calls", "canonical.request.responses.json"),
        ("05-freeform-apply-patch", "canonical.request.json"),
        (
            "06-reasoning-opaque-roundtrip",
            "canonical.request.responses.json",
        ),
        ("08-structured-output", "canonical.request.responses.json"),
    ] {
        let want: CanonicalRequest = serde_json::from_str(&case(name, expected)).unwrap();
        let body: Value = serde_json::from_str(&case(name, "responses.request.json")).unwrap();
        let got = lgw_dialect_responses::ingress::parse_request(
            &body,
            want.id.clone(),
            want.client.clone(),
            &origin,
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(got.request, want, "{name}");
        assert!(
            got.dropped_fields.is_empty(),
            "{name}: {:?}",
            got.dropped_fields
        );
    }
}
