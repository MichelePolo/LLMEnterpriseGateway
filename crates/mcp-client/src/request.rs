//! The reading of a catalog as the control plane asks it to one node: encrypted for that
//! node, with everything it needs, so it does not depend on the snapshot the node applied.
//! The plaintext lives only in memory
//! (`spec/schemas/distribution/0.1/mcp-read-request.schema.json`).

use std::fmt;

use lgw_config::secrets::{Jwe, MCP_READ_TYP, NodeKey, SecretsError};
use lgw_egress::AllowRule;
use serde::{Deserialize, Serialize};

/// JSON Schema of the plaintext, checked after every opening.
pub const REQUEST_SCHEMA: &str =
    include_str!("../../../spec/schemas/distribution/0.1/mcp-read-request.schema.json");

/// The plaintext of `McpReadJob.request`. `Debug` never prints the credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRequest {
    pub organization_id: String,
    pub server_id: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_header: Option<String>,
    pub egress_allowlist: Vec<AllowRule>,
}

impl fmt::Debug for ReadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadRequest")
            .field("organization_id", &self.organization_id)
            .field("server_id", &self.server_id)
            .field("url", &self.url)
            .field("credential", &self.credential.as_ref().map(|_| "***"))
            .field("credential_header", &self.credential_header)
            .field("egress_allowlist", &self.egress_allowlist)
            .finish()
    }
}

impl ReadRequest {
    /// The JWE for node `node_id` only, with `"typ":"lgw-mcp-read"`.
    pub fn seal(&self, node_id: &str, key: &NodeKey) -> Jwe {
        let plain = serde_json::to_vec(self).expect("a request serializes");
        Jwe::seal_bytes(&plain, Some(MCP_READ_TYP), &[(node_id, key)])
    }

    /// Opens a request with the key of this node and checks it against its schema.
    pub fn open(jwe: &Jwe, key: &NodeKey) -> Result<Self, SecretsError> {
        let (_, request) = jwe.open_as(key, Some(MCP_READ_TYP), REQUEST_SCHEMA)?;
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_the_example_and_only_that_kind() {
        let job: serde_json::Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/distribution/0.1/mcp-read-job.json"
        ))
        .unwrap();
        let jwe: Jwe = serde_json::from_value(job["request"].clone()).unwrap();
        let key = NodeKey::from_token("lgw_node_fixture-not-a-secret-0001");
        let request = ReadRequest::open(&jwe, &key).unwrap();
        assert!(request.url.starts_with("https://") && request.credential.is_some());
        let printed = format!("{request:?}");
        assert!(!printed.contains(request.credential.as_deref().unwrap()));

        let again = request.seal("node_a0000001", &key);
        assert_eq!(ReadRequest::open(&again, &key).unwrap(), request);
        let plain = serde_json::to_vec(&request).unwrap();
        let other = Jwe::seal_bytes(
            &plain,
            Some("lgw-provider-test"),
            &[("node_a0000001", &key)],
        );
        assert!(ReadRequest::open(&other, &key).is_err());
    }
}
