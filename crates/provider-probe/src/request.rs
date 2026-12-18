//! The request of a connection test for one node (ADR-0035): what the control plane
//! encrypts for the chosen node, and what the node opens and runs. It carries everything
//! the test needs, so the node does not depend on the snapshot version it applied. The
//! plaintext lives only in memory (`spec/schemas/distribution/0.1/provider-test-request.schema.json`).

use std::collections::BTreeMap;
use std::fmt;

use lgw_config::secrets::{Jwe, NodeKey, PROVIDER_TEST_TYP, SecretsError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::egress::AllowEntry;
use crate::probe::{self, Runner, Target, Via};

/// JSON Schema of the plaintext, checked after every opening.
pub const REQUEST_SCHEMA: &str =
    include_str!("../../../spec/schemas/distribution/0.1/provider-test-request.schema.json");

/// Self-hosted families are reached at their `base_url`; vendor families through Bifrost.
pub fn self_hosted(family: &str) -> bool {
    matches!(family, "openai_compatible" | "ollama" | "vllm" | "lmstudio")
}

/// One entry of the allowlist that applies to the organization of the test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowRule {
    pub cidr_or_host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
}

/// The plaintext of `ProviderTestJob.request`. `Debug` never prints the credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderTestRequest {
    pub organization_id: String,
    /// The saved provider; absent in the test before saving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    pub family: String,
    /// Only for the self-hosted families.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
    pub connect_ms: u64,
    pub egress_allowlist: Vec<AllowRule>,
}

impl fmt::Debug for ProviderTestRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderTestRequest")
            .field("organization_id", &self.organization_id)
            .field("provider_id", &self.provider_id)
            .field("family", &self.family)
            .field("base_url", &self.base_url)
            .field("credential", &self.credential.as_ref().map(|_| "***"))
            .field(
                "extra_headers",
                &self.extra_headers.keys().collect::<Vec<_>>(),
            )
            .field("connect_ms", &self.connect_ms)
            .field("egress_allowlist", &self.egress_allowlist)
            .finish()
    }
}

/// Why a node could not open a request.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    Jwe(#[from] SecretsError),
    #[error("test request is malformed: {0}")]
    Malformed(String),
}

impl ProviderTestRequest {
    /// The JWE for node `node_id` only, with `"typ":"lgw-provider-test"`.
    pub fn seal(&self, node_id: &str, key: &NodeKey) -> Jwe {
        let plain = serde_json::to_vec(self).expect("a test request serializes");
        Jwe::seal_bytes(&plain, Some(PROVIDER_TEST_TYP), &[(node_id, key)])
    }

    /// Opens a request with the key of this node and checks it against its schema.
    pub fn open(jwe: &Jwe, key: &NodeKey) -> Result<Self, OpenError> {
        let (_, plain) = jwe.open_bytes(key, Some(PROVIDER_TEST_TYP))?;
        let value: Value = serde_json::from_slice(&plain)
            .map_err(|e| OpenError::Malformed(format!("content: {e}")))?;
        let schema: Value =
            serde_json::from_str(REQUEST_SCHEMA).expect("embedded schema is valid JSON");
        let validator = jsonschema::validator_for(&schema)
            .map_err(|e| OpenError::Malformed(format!("embedded schema: {e}")))?;
        if let Some(e) = validator.iter_errors(&value).next() {
            // The message would quote the offending value, possibly the credential.
            return Err(OpenError::Malformed(format!(
                "content does not match the schema at {}",
                e.instance_path()
            )));
        }
        serde_json::from_value(value).map_err(|e| OpenError::Malformed(format!("content: {e}")))
    }

    /// Runs the test. `bifrost` is the address of Bifrost for the vendor families: the
    /// control plane's `GATEWAY_BIFROST_URL`, or the one in the node's snapshot.
    pub async fn run(&self, runner: Runner, bifrost: Option<&str>) -> Value {
        let via = if self_hosted(&self.family) {
            match self.base_url.as_deref() {
                Some(base_url) => Via::Direct { base_url },
                None => {
                    return probe::not_started(
                        "unexpected_response",
                        "The test request has no address for a self-hosted provider.",
                    );
                }
            }
        } else {
            match bifrost {
                Some(address) => Via::Bifrost { address },
                None => {
                    return probe::not_started(
                        "unreachable",
                        "The node has no Bifrost address in its snapshot.",
                    );
                }
            }
        };
        let allowlist: Vec<AllowEntry> = self
            .egress_allowlist
            .iter()
            .map(|r| AllowEntry {
                cidr_or_host: r.cidr_or_host.clone(),
                ports: r.ports.clone(),
                organization_ids: Vec::new(),
                note: None,
            })
            .collect();
        let target = Target {
            runner,
            org_id: &self.organization_id,
            family: &self.family,
            via,
            connect_ms: self.connect_ms,
            credential: self.credential.as_deref(),
            extra_headers: &self.extra_headers,
        };
        probe::run(&allowlist, target).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: &str = "node_fixture0001";
    const TOKEN: &str = "lgw_node_fixture-not-a-secret-0001";

    fn fixture(name: &str) -> (Value, Jwe) {
        let path = format!(
            "{}/../../spec/fixtures/distribution/0.1/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let job: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let jwe = serde_json::from_value(job["request"].clone()).unwrap();
        (job, jwe)
    }

    fn request() -> ProviderTestRequest {
        ProviderTestRequest {
            organization_id: "org_0000000001".into(),
            provider_id: Some("prv_0000000001".into()),
            family: "vllm".into(),
            base_url: Some("http://10.0.0.5:8000".into()),
            credential: Some("vllm-token-not-a-secret".into()),
            extra_headers: BTreeMap::from([("x-tenant".into(), "acme".into())]),
            connect_ms: 5_000,
            egress_allowlist: vec![AllowRule {
                cidr_or_host: "10.0.0.0/8".into(),
                ports: vec![8000],
            }],
        }
    }

    #[test]
    fn opens_the_examples_sealed_by_the_reference_implementation() {
        let key = NodeKey::from_token(TOKEN);
        let (_, jwe) = fixture("provider-test-vllm.json");
        assert_eq!(jwe.kids().collect::<Vec<_>>(), [NODE]);
        let vllm = ProviderTestRequest::open(&jwe, &key).unwrap();
        assert_eq!(vllm.family, "vllm");
        assert!(vllm.base_url.is_some() && vllm.credential.is_some());
        let (_, jwe) = fixture("provider-test-anthropic-draft.json");
        let draft = ProviderTestRequest::open(&jwe, &key).unwrap();
        assert_eq!(
            (draft.family.as_str(), draft.provider_id),
            ("anthropic", None)
        );
        // Encrypted for that node only.
        let other = ProviderTestRequest::open(&jwe, &NodeKey::from_token("lgw_node_other"));
        assert!(matches!(
            other,
            Err(OpenError::Jwe(SecretsError::NotRecipient))
        ));
    }

    #[test]
    fn what_the_control_plane_seals_the_node_opens() {
        let key = NodeKey::from_token("lgw_node_a");
        let jwe = request().seal("node_a0000001", &key);
        assert_eq!(jwe.kids().collect::<Vec<_>>(), ["node_a0000001"]);
        assert_eq!(ProviderTestRequest::open(&jwe, &key).unwrap(), request());
    }

    #[test]
    fn a_request_outside_its_schema_is_refused_without_quoting_it() {
        let key = NodeKey::from_token("lgw_node_a");
        let mut bad = request();
        bad.base_url = None; // a self-hosted family needs an address
        let err = ProviderTestRequest::open(&bad.seal("node_a0000001", &key), &key).unwrap_err();
        assert!(matches!(err, OpenError::Malformed(_)), "{err}");
        let mut bad = request();
        bad.connect_ms = 1;
        bad.credential = Some("secret-in-error".into());
        let err = ProviderTestRequest::open(&bad.seal("node_a0000001", &key), &key).unwrap_err();
        assert!(!err.to_string().contains("secret-in-error"), "{err}");
        // Snapshot secrets are not a test request.
        let secrets = Jwe::seal(&Default::default(), &[("node_a0000001", &key)]);
        assert!(ProviderTestRequest::open(&secrets, &key).is_err());
    }

    #[test]
    fn debug_never_prints_the_credential_or_header_values() {
        let printed = format!("{:?}", request());
        assert!(printed.contains("x-tenant") && printed.contains("vllm"));
        assert!(!printed.contains("vllm-token-not-a-secret") && !printed.contains("acme"));
    }

    #[tokio::test]
    async fn without_an_address_the_test_does_not_start() {
        let mut vendor = request();
        vendor.family = "anthropic".into();
        vendor.base_url = None;
        let out = vendor.run(Runner::Node, None).await;
        assert_eq!(out["error"]["code"], "unreachable", "{out}");
    }
}
