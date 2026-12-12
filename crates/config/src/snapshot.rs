//! Configuration snapshot of the data plane (schema `spec/schemas/snapshot/0.2`).
//!
//! A node keeps one [`Snapshot`] in memory and serves every request from it, without
//! touching a database (invariant 4). Loading validates the document against the JSON
//! Schema first, then checks the references the schema cannot express.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// JSON Schema of the snapshot, compiled into the binary so that a node never accepts a
/// document the control plane could not have produced.
pub const SNAPSHOT_SCHEMA: &str =
    include_str!("../../../spec/schemas/snapshot/0.2/snapshot.schema.json");

/// Supported `schema_version`.
pub const SNAPSHOT_SCHEMA_VERSION: &str = "0.2.0";

/// Why a snapshot was refused.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("snapshot is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("snapshot does not match the schema: {0}")]
    Schema(String),
    #[error("snapshot is inconsistent: {0}")]
    Reference(String),
}

/// Provider family, as in the Admin API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFamily {
    Anthropic,
    Openai,
    Xai,
    Google,
    OpenaiCompatible,
    Ollama,
    Vllm,
    Lmstudio,
}

impl ProviderFamily {
    /// Name used in events and traces.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
            Self::Xai => "xai",
            Self::Google => "google",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Ollama => "ollama",
            Self::Vllm => "vllm",
            Self::Lmstudio => "lmstudio",
        }
    }
}

/// Which `ProviderAdapter` serves a provider (ADR-0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    Bifrost,
    OpenaiCompatible,
}

/// Timeouts towards a provider, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeouts {
    pub connect_ms: u64,
    pub first_byte_ms: u64,
    pub stream_idle_ms: u64,
    pub total_ms: u64,
}

/// Local sidecars, the same on every node.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sidecars {
    pub bifrost: Option<SidecarAddress>,
}

/// Address of a sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarAddress {
    pub base_url: String,
}

/// An upstream provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub organization_id: String,
    pub family: ProviderFamily,
    pub adapter: AdapterKind,
    pub base_url: Option<String>,
    pub timeouts: Timeouts,
}

/// Effective capabilities of a deployment; absent means false.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub chat: bool,
    pub tools: bool,
    pub parallel_tool_calls: bool,
    pub vision: bool,
    pub reasoning: bool,
    pub opaque_reasoning: bool,
    pub structured_output: bool,
    pub prompt_caching: bool,
    pub supports_n: bool,
    pub supports_freeform_tools: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
}

/// A model of a provider that a route can target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deployment {
    pub id: String,
    pub organization_id: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub capabilities: Capabilities,
}

/// Failures that move a request to the next target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackOn {
    ConnectError,
    Timeout,
    RateLimited,
    Overloaded,
    ServerError,
}

/// One target of a route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteTarget {
    pub deployment_id: String,
    pub priority: u32,
    pub weight: u32,
}

/// How a logical model is served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub strategy: String,
    pub targets: Vec<RouteTarget>,
    pub fallback_on: Vec<FallbackOn>,
    pub max_attempts: u32,
}

/// What to do with free-form tools without a capable target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeformFallback {
    #[default]
    Translate,
    Reject,
}

/// A model name that clients use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogicalModel {
    pub name: String,
    pub organization_id: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub allow_multiple_choices: bool,
    pub max_n: Option<u32>,
    #[serde(default)]
    pub freeform_fallback: FreeformFallback,
    pub project_ids: Option<Vec<String>>,
    pub route: Route,
}

/// Status of a client key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyStatus {
    Active,
    Expiring,
    Expired,
    Revoked,
}

/// A client key, known only by its hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiKey {
    pub id: String,
    pub hash: String,
    pub organization_id: String,
    pub project_id: String,
    pub status: KeyStatus,
    pub expires_at: Option<String>,
    pub allowed_models: Option<Vec<String>>,
}

impl ApiKey {
    /// True if the key may call `model` (visibility of the model is checked apart).
    pub fn allows(&self, model: &str) -> bool {
        self.allowed_models
            .as_ref()
            .is_none_or(|m| m.iter().any(|n| n == model))
    }

    /// Active or in its rotation overlap. Expiry dates are enforced by the control plane,
    /// which republishes the key as `expired`.
    pub fn is_usable(&self) -> bool {
        self.is_usable_at(time::OffsetDateTime::now_utc())
    }

    /// Like [`ApiKey::is_usable`] at a given instant. A key past `expires_at` is refused
    /// even if the snapshot still marks it active (snapshots can be old); an `expires_at`
    /// that does not parse refuses the key (fail closed).
    pub fn is_usable_at(&self, now: time::OffsetDateTime) -> bool {
        if !matches!(self.status, KeyStatus::Active | KeyStatus::Expiring) {
            return false;
        }
        match &self.expires_at {
            None => true,
            Some(t) => {
                time::OffsetDateTime::parse(t, &time::format_description::well_known::Rfc3339)
                    .is_ok_and(|exp| now < exp)
            }
        }
    }
}

impl LogicalModel {
    /// True if the model is visible to `project_id`.
    pub fn visible_to(&self, project_id: &str) -> bool {
        self.project_ids
            .as_ref()
            .is_none_or(|p| p.iter().any(|id| id == project_id))
    }
}

/// The snapshot document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDocument {
    pub schema_version: String,
    pub version: u64,
    pub generated_at: String,
    #[serde(default)]
    pub sidecars: Sidecars,
    pub providers: Vec<Provider>,
    pub deployments: Vec<Deployment>,
    pub models: Vec<LogicalModel>,
    pub keys: Vec<ApiKey>,
}

/// A validated snapshot with the indexes the hot path needs.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub document: SnapshotDocument,
    /// SHA-256 of the raw document, also the HTTP `ETag` (ADR-0014).
    pub hash: String,
    providers: HashMap<String, usize>,
    deployments: HashMap<String, usize>,
    models: HashMap<String, usize>,
    keys_by_hash: HashMap<String, usize>,
}

/// Hash format of client keys in the snapshot.
fn model_key(organization_id: &str, name: &str) -> String {
    format!("{organization_id}\u{0}{name}")
}

pub fn hash_api_key(key: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(key.as_bytes())))
}

fn index<T>(
    items: &[T],
    id: impl Fn(&T) -> &str,
    what: &str,
) -> Result<HashMap<String, usize>, SnapshotError> {
    let mut map = HashMap::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        if map.insert(id(item).to_string(), i).is_some() {
            return Err(SnapshotError::Reference(format!(
                "duplicate {what} `{}`",
                id(item)
            )));
        }
    }
    Ok(map)
}

impl Snapshot {
    /// Parses and validates a snapshot.
    pub fn from_json(raw: &[u8]) -> Result<Self, SnapshotError> {
        let value: serde_json::Value = serde_json::from_slice(raw)?;
        let schema: serde_json::Value =
            serde_json::from_str(SNAPSHOT_SCHEMA).expect("embedded schema is valid JSON");
        let validator = jsonschema::validator_for(&schema)
            .map_err(|e| SnapshotError::Schema(format!("embedded schema: {e}")))?;
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .take(5)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect();
        if !errors.is_empty() {
            return Err(SnapshotError::Schema(errors.join("; ")));
        }
        let document: SnapshotDocument = serde_json::from_value(value)?;
        let hash = format!("sha256:{}", hex::encode(Sha256::digest(raw)));
        Self::index(document, hash)
    }

    fn index(document: SnapshotDocument, hash: String) -> Result<Self, SnapshotError> {
        let providers = index(&document.providers, |p| &p.id, "provider")?;
        let deployments = index(&document.deployments, |d| &d.id, "deployment")?;
        // A model name is unique within its organization, not across the installation.
        let model_keys: Vec<String> = document
            .models
            .iter()
            .map(|m| model_key(&m.organization_id, &m.name))
            .collect();
        let models = index(&model_keys, |k| k, "model")?;
        index(&document.keys, |k| &k.id, "key")?;
        let keys_by_hash = index(&document.keys, |k| &k.hash, "key hash")?;
        let mut bifrost_needed = false;
        for p in &document.providers {
            match p.adapter {
                AdapterKind::Bifrost => bifrost_needed = true,
                AdapterKind::OpenaiCompatible if p.base_url.is_none() => {
                    return Err(SnapshotError::Reference(format!(
                        "provider `{}` uses openai_compatible without base_url",
                        p.id
                    )));
                }
                AdapterKind::OpenaiCompatible => {}
            }
        }
        if bifrost_needed && document.sidecars.bifrost.is_none() {
            return Err(SnapshotError::Reference(
                "a provider uses bifrost but sidecars.bifrost is missing".into(),
            ));
        }
        for d in &document.deployments {
            let same_org = providers
                .get(&d.provider_id)
                .is_some_and(|&i| document.providers[i].organization_id == d.organization_id);
            if !same_org {
                return Err(SnapshotError::Reference(format!(
                    "deployment `{}` references unknown provider `{}` or one of another organization",
                    d.id, d.provider_id
                )));
            }
        }
        for m in &document.models {
            let mut seen = HashSet::new();
            for t in &m.route.targets {
                // A route never crosses organizations (ADR-0004).
                let same_org = deployments
                    .get(&t.deployment_id)
                    .is_some_and(|&i| document.deployments[i].organization_id == m.organization_id);
                if !same_org || !seen.insert(&t.deployment_id) {
                    return Err(SnapshotError::Reference(format!(
                        "model `{}` has an unknown, foreign or repeated target `{}`",
                        m.name, t.deployment_id
                    )));
                }
            }
        }
        Ok(Self {
            document,
            hash,
            providers,
            deployments,
            models,
            keys_by_hash,
        })
    }

    /// Configuration version.
    pub fn version(&self) -> u64 {
        self.document.version
    }

    /// Key whose hash matches `presented_key`.
    pub fn key(&self, presented_key: &str) -> Option<&ApiKey> {
        self.keys_by_hash
            .get(&hash_api_key(presented_key))
            .map(|&i| &self.document.keys[i])
    }

    /// Logical model of an organization, by name.
    pub fn model(&self, organization_id: &str, name: &str) -> Option<&LogicalModel> {
        self.models
            .get(&model_key(organization_id, name))
            .map(|&i| &self.document.models[i])
    }

    /// Deployment by id.
    pub fn deployment(&self, id: &str) -> Option<&Deployment> {
        self.deployments
            .get(id)
            .map(|&i| &self.document.deployments[i])
    }

    /// Provider by id.
    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.get(id).map(|&i| &self.document.providers[i])
    }

    /// Models visible to a key, in snapshot order.
    pub fn models_for(&self, key: &ApiKey) -> Vec<&LogicalModel> {
        self.document
            .models
            .iter()
            .filter(|m| {
                m.organization_id == key.organization_id
                    && m.visible_to(&key.project_id)
                    && key.allows(&m.name)
            })
            .collect()
    }

    /// Count of entities per kind, for logs.
    pub fn summary(&self) -> BTreeMap<&'static str, usize> {
        BTreeMap::from([
            ("providers", self.document.providers.len()),
            ("deployments", self.document.deployments.len()),
            ("models", self.document.models.len()),
            ("keys", self.document.keys.len()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../spec/fixtures/snapshot/0.2/example.json");

    fn with_key(key: &str) -> Vec<u8> {
        EXAMPLE
            .replace(
                "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                &hash_api_key(key),
            )
            .into_bytes()
    }

    #[test]
    fn example_loads_and_resolves_keys() {
        let snap = Snapshot::from_json(&with_key("lgw_test_value")).unwrap();
        assert_eq!(snap.version(), 1);
        let key = snap.key("lgw_test_value").unwrap();
        assert_eq!(key.project_id, "prj_default01");
        assert!(snap.key("lgw_other").is_none());
        assert_eq!(snap.models_for(key).len(), 2);
        assert_eq!(
            snap.model("org_default01", "local-chat")
                .unwrap()
                .route
                .targets[0]
                .deployment_id,
            "dep_ollamanimble"
        );
        assert!(snap.hash.starts_with("sha256:"));
    }

    #[test]
    fn schema_errors_are_reported() {
        let raw = EXAMPLE.replace("\"version\": 1,", "\"version\": 0,");
        assert!(matches!(
            Snapshot::from_json(raw.as_bytes()),
            Err(SnapshotError::Schema(_))
        ));
    }

    #[test]
    fn dangling_targets_are_refused() {
        let mut doc: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        doc["models"][0]["route"]["targets"][0]["deployment_id"] = "dep_missing0001".into();
        let raw = doc.to_string();
        assert!(matches!(
            Snapshot::from_json(raw.as_bytes()),
            Err(SnapshotError::Reference(_))
        ));
    }

    #[test]
    fn key_hash_format() {
        assert_eq!(
            hash_api_key("abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn expired_keys_are_refused() {
        let snap = Snapshot::from_json(&with_key("k")).unwrap();
        let mut key = snap.key("k").unwrap().clone();
        let now = time::OffsetDateTime::parse(
            "2026-12-12T12:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        key.expires_at = None;
        assert!(key.is_usable_at(now));
        key.expires_at = Some("2026-12-13T00:00:00Z".into());
        assert!(key.is_usable_at(now));
        key.expires_at = Some("2026-12-12T11:59:59Z".into());
        assert!(!key.is_usable_at(now), "past expires_at");
        key.expires_at = Some("not a date".into());
        assert!(!key.is_usable_at(now), "unparsable expires_at fails closed");
        key.expires_at = None;
        key.status = KeyStatus::Revoked;
        assert!(!key.is_usable_at(now));
    }

    /// The example with a second organization that copies the first one's entities.
    fn two_orgs(cross: bool) -> Vec<u8> {
        let mut doc: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        for kind in ["providers", "deployments", "models"] {
            let copies: Vec<serde_json::Value> = doc[kind]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let mut e = e.clone();
                    e["organization_id"] = "org_second0001".into();
                    if let Some(id) = e["id"].as_str() {
                        e["id"] = format!("{id}x").into();
                    }
                    if let Some(p) = e["provider_id"].as_str() {
                        e["provider_id"] = format!("{p}x").into();
                    }
                    if !cross && e.get("route").is_some() {
                        for t in e["route"]["targets"].as_array_mut().into_iter().flatten() {
                            let d = t["deployment_id"].as_str().unwrap().to_string();
                            t["deployment_id"] = format!("{d}x").into();
                        }
                    }
                    e
                })
                .collect();
            doc[kind].as_array_mut().unwrap().extend(copies);
        }
        serde_json::to_vec(&doc).unwrap()
    }

    #[test]
    fn model_names_are_scoped_by_organization() {
        let snap = Snapshot::from_json(&two_orgs(false)).unwrap();
        let mine = snap.model("org_default01", "local-chat").unwrap();
        let theirs = snap.model("org_second0001", "local-chat").unwrap();
        assert_ne!(
            mine.route.targets[0].deployment_id,
            theirs.route.targets[0].deployment_id
        );
        let key = snap.document.keys[0].clone();
        assert!(
            snap.models_for(&key)
                .iter()
                .all(|m| m.organization_id == "org_default01")
        );
    }

    #[test]
    fn routes_never_cross_organizations() {
        // The second organization's models target the first one's deployments.
        let err = Snapshot::from_json(&two_orgs(true)).unwrap_err();
        assert!(err.to_string().contains("foreign"), "{err}");
    }
}
