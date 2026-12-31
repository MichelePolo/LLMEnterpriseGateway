//! Provider and MCP server credentials in the snapshot (ADR-0032, docs/spec/configuration.md, section
//! «Credenziali dei provider»; reference implementation `spec/tools/snapshot_secrets.py`).
//!
//! The credentials travel as one JWE (RFC 7516, general JSON serialization): the content is
//! encrypted once with A256GCM, and the content key is wrapped with A256KW (RFC 3394) for each
//! active node, `kid` = node id. A node's key-wrapping key is derived from its token with
//! HKDF-SHA256. A node does not know its own id: it finds its entry by trying the recipients,
//! since A256KW checks integrity and fails with any other key.

use std::collections::BTreeMap;
use std::fmt;

use aes_gcm::aead::{Aead, KeyInit as _, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use aes_kw::KwAes256;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// JSON Schema of the plaintext content, checked after every opening.
pub const SECRETS_SCHEMA: &str =
    include_str!("../../../spec/schemas/snapshot/0.13/secrets.schema.json");

/// Longest credential the content schema accepts, in characters.
pub const MAX_CREDENTIAL_CHARS: usize = 8192;

/// `typ` of the protected header of a connection test request for one node (ADR-0035).
/// The snapshot `secrets` carry no `typ`: each kind opens only as itself.
pub const PROVIDER_TEST_TYP: &str = "lgw-provider-test";

/// The same for the reading of the catalog of an MCP server (ADR-0064).
pub const MCP_READ_TYP: &str = "lgw-mcp-read";

const SALT: &[u8] = b"lgw-node-secrets-v1";
const INFO: &[u8] = b"A256KW";
const ALG: &str = "A256KW";
const TAG_LEN: usize = 16;

/// The protected header, with `typ` when the JWE is not the snapshot `secrets`. Written by
/// hand to keep the member order of the reference implementation.
fn protected_header(typ: Option<&str>) -> String {
    match typ {
        None => r#"{"enc":"A256GCM","cty":"application/json"}"#.to_string(),
        Some(t) => format!(
            r#"{{"enc":"A256GCM","cty":"application/json","typ":{}}}"#,
            serde_json::Value::from(t)
        ),
    }
}

/// The key-wrapping key of a node. `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct NodeKey([u8; 32]);

impl NodeKey {
    /// The key of the node holding `token` (`GATEWAY_NODE_TOKEN`).
    pub fn from_token(token: &str) -> Self {
        let mut okm = [0u8; 32];
        Hkdf::<Sha256>::new(Some(SALT), token.as_bytes())
            .expand(INFO, &mut okm)
            .expect("32 bytes is a valid HKDF output length");
        Self(okm)
    }

    /// The key from its raw bytes, as the control plane stores it.
    pub fn from_bytes(raw: [u8; 32]) -> Self {
        Self(raw)
    }

    /// The raw bytes, to store sealed with the master key.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }

    fn wrapper(&self) -> KwAes256 {
        KwAes256::new_from_slice(&self.0).expect("a node key is 32 bytes")
    }
}

impl fmt::Debug for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NodeKey(***)")
    }
}

/// `secrets` of the snapshot: a JWE with only the members the gateway uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Jwe {
    pub protected: String,
    pub recipients: Vec<Recipient>,
    pub iv: String,
    pub ciphertext: String,
    pub tag: String,
}

/// One node that can open the JWE.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipient {
    pub header: RecipientHeader,
    pub encrypted_key: String,
}

/// Unprotected header of a recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipientHeader {
    pub alg: String,
    /// Id of the node.
    pub kid: String,
}

/// The plaintext of `secrets`: the credential of each provider and MCP server that has one. It
/// lives only in memory; `Debug` lists the ids, never the credentials.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsContent {
    pub providers: BTreeMap<String, ProviderSecret>,
    /// By MCP server id (0.13, ADR-0064).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_servers: BTreeMap<String, ProviderSecret>,
}

impl SecretsContent {
    /// The credential of `provider_id`, if it has one.
    pub fn credential(&self, provider_id: &str) -> Option<&str> {
        self.providers
            .get(provider_id)
            .map(|p| p.credential.as_str())
    }

    /// The credential of an MCP server, if it has one.
    pub fn mcp_credential(&self, server_id: &str) -> Option<&str> {
        self.mcp_servers
            .get(server_id)
            .map(|s| s.credential.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty() && self.mcp_servers.is_empty()
    }
}

impl fmt::Debug for SecretsContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretsContent")
            .field("providers", &self.providers.keys().collect::<Vec<_>>())
            .field("mcp_servers", &self.mcp_servers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// The secret of one provider or MCP server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSecret {
    pub credential: String,
}

impl fmt::Debug for ProviderSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProviderSecret(***)")
    }
}

/// What a node finds in `secrets`.
#[derive(Debug, Clone)]
pub struct Opened {
    /// Id of the matching recipient, that is of this node.
    pub kid: String,
    pub content: SecretsContent,
}

/// Why `secrets` could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error(
        "this node is not a recipient: it was revoked, it was registered before snapshot 0.7, or \
         GATEWAY_NODE_TOKEN is not its token"
    )]
    NotRecipient,
    #[error("malformed: {0}")]
    Malformed(String),
}

fn b64(raw: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(raw)
}

fn unb64(field: &str, text: &str) -> Result<Vec<u8>, SecretsError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|e| SecretsError::Malformed(format!("{field}: {e}")))
}

/// Random bytes from a cryptographic generator seeded by the operating system.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::rng().fill(&mut b);
    b
}

impl Jwe {
    /// Encrypts `content` for `recipients` (node id and key), with a new content key.
    pub fn seal(content: &SecretsContent, recipients: &[(&str, &NodeKey)]) -> Self {
        let plain = serde_json::to_vec(content).expect("secrets content serializes");
        Self::seal_bytes(&plain, None, recipients)
    }

    /// Encrypts `plain` for `recipients`, with `typ` in the protected header (`None` for
    /// the snapshot `secrets`).
    pub fn seal_bytes(plain: &[u8], typ: Option<&str>, recipients: &[(&str, &NodeKey)]) -> Self {
        let cek: [u8; 32] = random();
        let iv: [u8; 12] = random();
        let protected = b64(protected_header(typ).as_bytes());
        let mut sealed = Aes256Gcm::new(&Key::<Aes256Gcm>::from(cek))
            .encrypt(
                &Nonce::from(iv),
                Payload {
                    msg: plain,
                    aad: protected.as_bytes(),
                },
            )
            .expect("AES-GCM encryption does not fail on in-memory input");
        let tag = sealed.split_off(sealed.len() - TAG_LEN);
        let mut sorted: Vec<_> = recipients.to_vec();
        sorted.sort_by_key(|(kid, _)| *kid);
        let recipients = sorted
            .into_iter()
            .map(|(kid, key)| {
                let mut buf = [0u8; 40];
                let wrapped = key
                    .wrapper()
                    .wrap_key(&cek, &mut buf)
                    .expect("a 32-byte key fits a 40-byte buffer");
                Recipient {
                    header: RecipientHeader {
                        alg: ALG.into(),
                        kid: kid.into(),
                    },
                    encrypted_key: b64(wrapped),
                }
            })
            .collect();
        Self {
            protected,
            recipients,
            iv: b64(&iv),
            ciphertext: b64(&sealed),
            tag: b64(&tag),
        }
    }

    /// Opens the snapshot `secrets` with the key of a node, trying each recipient, and
    /// checks the content against its schema.
    pub fn open(&self, key: &NodeKey) -> Result<Opened, SecretsError> {
        let (kid, content) = self.open_as(key, None, SECRETS_SCHEMA)?;
        Ok(Opened { kid, content })
    }

    /// Opens the JWE like [`Jwe::open_bytes`] and checks the content against `schema`.
    pub fn open_as<T: serde::de::DeserializeOwned>(
        &self,
        key: &NodeKey,
        typ: Option<&str>,
        schema: &str,
    ) -> Result<(String, T), SecretsError> {
        let (kid, plain) = self.open_bytes(key, typ)?;
        let value: serde_json::Value = serde_json::from_slice(&plain)
            .map_err(|e| SecretsError::Malformed(format!("content: {e}")))?;
        let schema: serde_json::Value =
            serde_json::from_str(schema).expect("embedded schema is valid JSON");
        let validator = jsonschema::validator_for(&schema)
            .map_err(|e| SecretsError::Malformed(format!("embedded schema: {e}")))?;
        if let Some(e) = validator.iter_errors(&value).next() {
            // The message would quote the offending value, possibly a credential.
            return Err(SecretsError::Malformed(format!(
                "content does not match the schema at {}",
                e.instance_path()
            )));
        }
        let content = serde_json::from_value(value)
            .map_err(|e| SecretsError::Malformed(format!("content: {e}")))?;
        Ok((kid, content))
    }

    /// Opens the JWE with the key of a node, trying each recipient: the id of the matching
    /// recipient and the plaintext. The protected header must carry exactly `typ`.
    pub fn open_bytes(
        &self,
        key: &NodeKey,
        typ: Option<&str>,
    ) -> Result<(String, Vec<u8>), SecretsError> {
        let header: serde_json::Value =
            serde_json::from_slice(&unb64("protected", &self.protected)?)
                .map_err(|e| SecretsError::Malformed(format!("protected: {e}")))?;
        if header["enc"] != "A256GCM" {
            return Err(SecretsError::Malformed(format!(
                "unsupported enc {}",
                header["enc"]
            )));
        }
        let found_typ = header.get("typ").and_then(serde_json::Value::as_str);
        if found_typ != typ {
            return Err(SecretsError::Malformed(format!(
                "protected header typ {found_typ:?}, expected {typ:?}"
            )));
        }
        let wrapper = key.wrapper();
        let mut found = None;
        for r in self.recipients.iter().filter(|r| r.header.alg == ALG) {
            let mut cek = [0u8; 32];
            let wrapped = unb64("encrypted_key", &r.encrypted_key)?;
            if wrapper.unwrap_key(&wrapped, &mut cek).is_ok() {
                found = Some((r.header.kid.clone(), cek));
                break;
            }
        }
        let (kid, cek) = found.ok_or(SecretsError::NotRecipient)?;
        let iv: [u8; 12] = unb64("iv", &self.iv)?
            .try_into()
            .map_err(|_| SecretsError::Malformed("iv is not 12 bytes".into()))?;
        let mut sealed = unb64("ciphertext", &self.ciphertext)?;
        sealed.extend(unb64("tag", &self.tag)?);
        let plain = Aes256Gcm::new(&Key::<Aes256Gcm>::from(cek))
            .decrypt(
                &Nonce::from(iv),
                Payload {
                    msg: &sealed,
                    aad: self.protected.as_bytes(),
                },
            )
            .map_err(|_| SecretsError::Malformed("content does not decrypt".into()))?;
        Ok((kid, plain))
    }

    /// Ids of the recipient nodes.
    pub fn kids(&self) -> impl Iterator<Item = &str> {
        self.recipients.iter().map(|r| r.header.kid.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../../spec/fixtures/snapshot/0.13/example.json");

    fn fixture_jwe() -> Jwe {
        let doc: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        serde_json::from_value(doc["secrets"].clone()).unwrap()
    }

    fn content() -> SecretsContent {
        SecretsContent {
            providers: BTreeMap::from([(
                "prv_anthropic01".to_string(),
                ProviderSecret {
                    credential: "sk-ant-test".into(),
                },
            )]),
            mcp_servers: BTreeMap::new(),
        }
    }

    #[test]
    fn opens_the_fixture_sealed_by_the_reference_implementation() {
        let jwe = fixture_jwe();
        for (kid, token) in [
            ("node_fixture0001", "lgw_node_fixture-not-a-secret-0001"),
            ("node_fixture0002", "lgw_node_fixture-not-a-secret-0002"),
        ] {
            let opened = jwe.open(&NodeKey::from_token(token)).unwrap();
            assert_eq!(opened.kid, kid);
            assert_eq!(
                opened.content.credential("prv_anthropic01"),
                Some("sk-ant-fixture-not-a-secret")
            );
            assert_eq!(
                opened.content.credential("prv_ollama0001"),
                Some("fixture-vllm-token-not-a-secret")
            );
            let server = opened.content.mcp_servers.keys().next().unwrap();
            assert!(opened.content.mcp_credential(server).is_some());
        }
        let other = jwe.open(&NodeKey::from_token("lgw_node_other"));
        assert!(matches!(other, Err(SecretsError::NotRecipient)));
    }

    #[test]
    fn seals_for_each_recipient_and_only_for_them() {
        let (a, b) = (
            NodeKey::from_token("token-a"),
            NodeKey::from_token("token-b"),
        );
        let jwe = Jwe::seal(&content(), &[("node_b0000001", &b), ("node_a0000001", &a)]);
        assert_eq!(
            jwe.kids().collect::<Vec<_>>(),
            ["node_a0000001", "node_b0000001"]
        );
        assert_eq!(jwe.open(&b).unwrap().kid, "node_b0000001");
        assert_eq!(jwe.open(&a).unwrap().content, content());
        assert!(matches!(
            jwe.open(&NodeKey::from_token("token-c")),
            Err(SecretsError::NotRecipient)
        ));
        // A new seal has a new content key and IV.
        let again = Jwe::seal(&content(), &[("node_a0000001", &a)]);
        assert_ne!(again.ciphertext, jwe.ciphertext);
    }

    #[test]
    fn a_tampered_jwe_does_not_open() {
        let key = NodeKey::from_token("token-a");
        let mut jwe = Jwe::seal(&content(), &[("node_a0000001", &key)]);
        jwe.protected = b64(br#"{"enc":"A256GCM"}"#);
        assert!(matches!(jwe.open(&key), Err(SecretsError::Malformed(_))));
    }

    #[test]
    fn each_kind_of_jwe_opens_only_as_itself() {
        let key = NodeKey::from_token("token-a");
        let test = Jwe::seal_bytes(b"{}", Some(PROVIDER_TEST_TYP), &[("node_a0000001", &key)]);
        let (kid, plain) = test.open_bytes(&key, Some(PROVIDER_TEST_TYP)).unwrap();
        assert_eq!(
            (kid.as_str(), plain.as_slice()),
            ("node_a0000001", &b"{}"[..])
        );
        // A test request is not snapshot secrets, and the other way round.
        assert!(matches!(test.open(&key), Err(SecretsError::Malformed(_))));
        let secrets = Jwe::seal(&content(), &[("node_a0000001", &key)]);
        assert!(matches!(
            secrets.open_bytes(&key, Some(PROVIDER_TEST_TYP)),
            Err(SecretsError::Malformed(_))
        ));
        // The header of the snapshot secrets is unchanged.
        assert_eq!(
            URL_SAFE_NO_PAD.decode(&secrets.protected).unwrap(),
            br#"{"enc":"A256GCM","cty":"application/json"}"#
        );
    }

    #[test]
    fn debug_never_prints_credentials_or_keys() {
        let key = NodeKey::from_token("token-a");
        let printed = format!("{:?} {:?}", content(), key);
        assert!(printed.contains("prv_anthropic01"));
        assert!(!printed.contains("sk-ant-test"));
        assert!(!printed.contains(&format!("{:?}", key.to_bytes())));
    }
}
