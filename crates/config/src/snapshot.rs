//! Configuration snapshot of the data plane (schema `spec/schemas/snapshot/0.13`).
//!
//! A node keeps one [`Snapshot`] in memory and serves every request from it, without
//! touching a database (invariant 4). Loading validates the document against the JSON
//! Schema first, then checks the references the schema cannot express.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use lgw_guardrails::{Guardrails, Level, Patterns, Rule};
use lgw_spi::FindingLevel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

/// JSON Schema of the snapshot, compiled into the binary so that a node never accepts a
/// document the control plane could not have produced.
pub const SNAPSHOT_SCHEMA: &str =
    include_str!("../../../spec/schemas/snapshot/0.13/snapshot.schema.json");

/// The `schema_version` this release reads from the control plane and compiles.
pub const SNAPSHOT_SCHEMA_VERSION: &str = "0.13.0";

/// The previous minor version, read only from a node's own disk copy (ADR-0031): a minor
/// version only adds optional fields whose absence means the previous behaviour, so the
/// current schema accepts it once `schema_version` is replaced.
pub const PREVIOUS_SNAPSHOT_SCHEMA_VERSION: &str = "0.12.0";

/// Why a snapshot was refused.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("snapshot is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "snapshot schema_version {found} is not readable by this node (it reads {expected}): \
         the control plane and the node must run releases with the same snapshot schema"
    )]
    Version { found: String, expected: String },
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

    /// The self-hosted families. Before snapshot 0.9 they counted as hosted in house, and
    /// a provider without `on_premises` still does (ADR-0039).
    pub fn self_hosted(self) -> bool {
        matches!(
            self,
            Self::OpenaiCompatible | Self::Ollama | Self::Vllm | Self::Lmstudio
        )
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

/// Installation settings the nodes apply (0.6). Absent means the 0.5 behaviour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    /// Seconds without a successful contact with the control plane after which the node
    /// stops serving inference (ADR-0031); `None` means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_max_disconnected_seconds: Option<u64>,
    /// The console chat (0.8, ADR-0036). Absent: no chat token is accepted and the node
    /// answers no CORS, as in 0.7.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<ChatSettings>,
    /// The installation egress allowlist, with the organizations of each entry (0.9,
    /// ADR-0038). The node applies it at every connection to a self-hosted provider.
    /// Absent: no check, as in 0.8; empty: checked, and no private address is allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_allowlist: Option<Vec<EgressRule>>,
}

/// One entry of the egress allowlist (0.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressRule {
    /// A CIDR network, or a host name compared with the one in the provider URL.
    pub cidr_or_host: String,
    /// Allowed ports; empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<u16>,
    /// Organizations that may use the entry; empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization_ids: Vec<String>,
}

/// What a node needs to accept console chat tokens (0.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSettings {
    /// `GATEWAY_PUBLIC_URL` of the control plane: the `iss` of every token.
    pub issuer: String,
    /// Origin of the console, the only one the node answers CORS to.
    pub console_origin: String,
    /// Public keys of the tokens; more than one during a rotation.
    pub token_keys: Vec<ChatTokenKey>,
}

/// Public key of the chat tokens, as a JWK (RFC 8037): `kty` `OKP`, `crv` `Ed25519`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTokenKey {
    pub kty: String,
    pub crv: String,
    pub kid: String,
    /// The 32-byte public key, base64url without padding.
    pub x: String,
}

impl Installation {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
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
    /// Static headers sent to the provider with every request (0.7); not secrets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_headers: BTreeMap<String, String>,
    /// The provider has a credential, carried in `secrets` (0.7). A node that cannot open
    /// `secrets` answers `provider_not_configured` instead of calling it without a key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_credential: bool,
    /// The provider's server is hosted in house (0.9, ADR-0039). Absent: the family rule
    /// of 0.8; read it through [`Provider::on_premises`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_premises: Option<bool>,
}

impl Provider {
    /// Whether the provider's server is hosted in house, with the family rule of 0.8
    /// for a snapshot that does not say it.
    pub fn on_premises(&self) -> bool {
        self.on_premises
            .unwrap_or_else(|| self.family.self_hosted())
    }
}

/// Effective capabilities of a deployment; absent means false.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub chat: bool,
    pub tools: bool,
    /// Tools in streaming requests (0.10, ADR-0056). Absent: as `tools`, the behaviour of
    /// 0.9; read it through [`Capabilities::streaming_tools`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_tools: Option<bool>,
    pub parallel_tool_calls: bool,
    pub vision: bool,
    pub reasoning: bool,
    pub opaque_reasoning: bool,
    pub structured_output: bool,
    /// Receives the forwarded fields that ask for it, `logprobs` and `top_logprobs`
    /// (0.11, ADR-0058). Absent: false, the behaviour of 0.10, which forwarded none.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub logprobs: bool,
    pub prompt_caching: bool,
    pub supports_n: bool,
    pub supports_freeform_tools: bool,
    /// Serves `/v1/embeddings` (snapshot 0.5).
    pub embeddings: bool,
    /// Accepts documents (PDF), snapshot 0.8. Only the model list reads it: the router
    /// does not check it.
    pub documents: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
}

impl Capabilities {
    /// Whether the deployment takes tools in a streaming request: the value of 0.10, or
    /// `tools` when the snapshot does not set it.
    pub fn streaming_tools(&self) -> bool {
        self.streaming_tools.unwrap_or(self.tools)
    }
}

/// A model of a provider that a route can target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deployment {
    pub id: String,
    pub organization_id: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub capabilities: Capabilities,
    /// The model runs outside even though its provider is hosted in house, like the cloud
    /// models of Ollama (0.9, ADR-0039).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote_execution: bool,
}

/// `resource.local` of the access policies (ADR-0039): the provider is hosted in house
/// and the deployment runs there.
pub fn is_local(provider: &Provider, deployment: &Deployment) -> bool {
    provider.on_premises() && !deployment.remote_execution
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
    /// Effective payload logging policy; absent means metadata only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<LoggingPolicy>,
    /// The console user, only on the key a node builds for a chat token (ADR-0036).
    /// Never in a snapshot.
    #[serde(skip)]
    pub user_id: Option<String>,
}

/// An active project, for the requests without a key: those of the console chat (0.8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub organization_id: String,
    /// Effective payload logging policy of the project, already resolved (ADR-0005).
    pub logging: LoggingPolicy,
}

/// Payload logging mode, from the most open to the most restrictive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoggingMode {
    Full,
    Sampled,
    MetadataOnly,
}

/// Effective payload logging policy of a key (ADR-0005).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoggingPolicy {
    pub mode: LoggingMode,
    pub sample_percent: f64,
    pub retention_days: u32,
    pub redaction: bool,
}

/// Price of a deployment from a price list. Amounts are decimal strings per million
/// tokens (or per request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub deployment_id: String,
    pub organization_id: String,
    pub price_list_id: String,
    pub currency: String,
    pub effective_from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_per_mtok: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_request: Option<String>,
}

/// Token counts a price applies to (canonical usage: input fields do not overlap).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Billable {
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
}

impl Price {
    /// Cost of one request in 10^-10 currency units. Cache reads and writes without
    /// their own price are charged at the input price; a missing price is zero.
    pub fn cost(&self, u: Billable) -> crate::money::Amount {
        use crate::money::{parse, per_mtok};
        let p = |v: &Option<String>| v.as_deref().and_then(parse);
        let input = p(&self.input_per_mtok).unwrap_or(0);
        per_mtok(u.input_tokens, input)
            + per_mtok(
                u.cache_read_tokens,
                p(&self.cached_input_per_mtok).unwrap_or(input),
            )
            + per_mtok(
                u.cache_write_tokens,
                p(&self.cache_write_per_mtok).unwrap_or(input),
            )
            + per_mtok(u.output_tokens, p(&self.output_per_mtok).unwrap_or(0))
            + p(&self.per_request).unwrap_or(0)
    }
}

/// Level of a limit set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitLevel {
    Organization,
    Project,
    Key,
}

/// Budget period (calendar, UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetPeriod {
    Day,
    Week,
    Month,
}

impl BudgetPeriod {
    /// Start of the period that contains `at`: the UTC day, the ISO week (from Monday) or
    /// the month. The control plane and the nodes use the same boundaries.
    pub fn start(self, at: OffsetDateTime) -> OffsetDateTime {
        let at = at.to_offset(time::UtcOffset::UTC);
        let day = at.date();
        let first = match self {
            BudgetPeriod::Day => day,
            BudgetPeriod::Week => {
                day - time::Duration::days(i64::from(day.weekday().number_days_from_monday()))
            }
            BudgetPeriod::Month => day.replace_day(1).unwrap_or(day),
        };
        first.midnight().assume_utc()
    }

    /// Start of the next period, when a spent budget is available again.
    pub fn end(self, at: OffsetDateTime) -> OffsetDateTime {
        let start = self.start(at);
        match self {
            BudgetPeriod::Day => start + time::Duration::days(1),
            BudgetPeriod::Week => start + time::Duration::days(7),
            BudgetPeriod::Month => {
                let d = start.date();
                let (y, m) = if d.month() == time::Month::December {
                    (d.year() + 1, time::Month::January)
                } else {
                    (d.year(), d.month().next())
                };
                time::Date::from_calendar_date(y, m, 1)
                    .map(|d| d.midnight().assume_utc())
                    .unwrap_or(start + time::Duration::days(31))
            }
        }
    }
}

/// What happens when a budget is spent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnExhausted {
    #[default]
    Block,
    AlertOnly,
}

/// Spending cap of one level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub amount: String,
    pub currency: String,
    pub period: BudgetPeriod,
    #[serde(default)]
    pub on_exhausted: OnExhausted,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alert_thresholds: Vec<u8>,
}

/// Quantity a rate limit counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateMetric {
    Requests,
    InputTokens,
    OutputTokens,
    TotalTokens,
    ConcurrentRequests,
    /// Calls to MCP servers (0.13, ADR-0064), which are not in `Requests`.
    McpCalls,
}

/// A rate limit of one level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimit {
    pub metric: RateMetric,
    pub limit: u64,
    pub window_seconds: u64,
}

/// Limits set on one level of the chain organization, project, key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitSet {
    pub level: LimitLevel,
    pub id: String,
    pub organization_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rate_limits: Vec<RateLimit>,
}

/// Settings of an active organization that the hot path applies. The rest (currency,
/// switches of the Admin API) stays in the control plane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Organization {
    pub id: String,
    /// Send `x-gateway-deployment` on the inference responses of this organization's keys.
    #[serde(default)]
    pub disclose_deployment_header: bool,
    /// False when the organization turned the console chat off (0.8); absent means on.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub chat_enabled: bool,
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// The content rules of one level (0.12, ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardrailSet {
    pub level: LimitLevel,
    pub id: String,
    pub organization_id: String,
    pub rules: Vec<Rule>,
}

impl From<LimitLevel> for FindingLevel {
    fn from(level: LimitLevel) -> Self {
        match level {
            LimitLevel::Organization => Self::Organization,
            LimitLevel::Project => Self::Project,
            LimitLevel::Key => Self::Key,
        }
    }
}

/// An enabled Cedar access policy of an organization (ADR-0015).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub id: String,
    pub organization_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub source: String,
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
    #[serde(default, skip_serializing_if = "Installation::is_empty")]
    pub installation: Installation,
    /// Provider credentials encrypted for the active nodes (0.7, ADR-0032).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<crate::secrets::Jwe>,
    pub providers: Vec<Provider>,
    pub deployments: Vec<Deployment>,
    pub models: Vec<LogicalModel>,
    pub keys: Vec<ApiKey>,
    /// Active projects (0.8), for the console chat. Absent: no chat token is valid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<Project>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prices: Vec<Price>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<LimitSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policies: Vec<Policy>,
    /// Content rules, one entry for each level that has any (0.12).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guardrails: Vec<GuardrailSet>,
    /// Enabled MCP servers with their approved elements (0.13, ADR-0064).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<lgw_mcp::Server>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organizations: Vec<Organization>,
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
    /// Indexes into `prices` per deployment, oldest `effective_from` first.
    prices: HashMap<String, Vec<(time::OffsetDateTime, usize)>>,
    limits: HashMap<(LimitLevel, String), usize>,
    /// Content rules, compiled once for every request.
    guardrails: HashMap<(LimitLevel, String), Arc<Level>>,
    mcp_servers: HashMap<String, usize>,
    organizations: HashMap<String, usize>,
    projects: HashMap<String, usize>,
}

/// A name that is unique within its organization, not across the installation.
fn name_key(organization_id: &str, name: &str) -> String {
    format!("{organization_id}\u{0}{name}")
}

/// Hash format of client keys in the snapshot.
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
        Self::parse(raw, false)
    }

    /// The same for a node's own disk copy, which may also have the previous minor
    /// `schema_version`: after an upgrade the node restarts with the snapshot it was
    /// serving, without waiting for the control plane (ADR-0031).
    pub fn from_disk_copy(raw: &[u8]) -> Result<Self, SnapshotError> {
        Self::parse(raw, true)
    }

    fn parse(raw: &[u8], previous_minor: bool) -> Result<Self, SnapshotError> {
        let value: serde_json::Value = serde_json::from_slice(raw)?;
        let found = value["schema_version"].as_str().unwrap_or_default();
        let readable = found == SNAPSHOT_SCHEMA_VERSION
            || previous_minor && found == PREVIOUS_SNAPSHOT_SCHEMA_VERSION;
        if !readable {
            return Err(SnapshotError::Version {
                found: found.to_string(),
                expected: SNAPSHOT_SCHEMA_VERSION.to_string(),
            });
        }
        // The previous minor is checked against the current schema: it only lacks
        // optional fields (spec/tools/validate_documents.py checks the rule in CI).
        let mut checked = value.clone();
        checked["schema_version"] = SNAPSHOT_SCHEMA_VERSION.into();
        let schema: serde_json::Value =
            serde_json::from_str(SNAPSHOT_SCHEMA).expect("embedded schema is valid JSON");
        let validator = jsonschema::validator_for(&schema)
            .map_err(|e| SnapshotError::Schema(format!("embedded schema: {e}")))?;
        let errors: Vec<String> = validator
            .iter_errors(&checked)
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
        let model_keys: Vec<String> = document
            .models
            .iter()
            .map(|m| name_key(&m.organization_id, &m.name))
            .collect();
        let models = index(&model_keys, |k| k, "model")?;
        index(&document.mcp_servers, |s| &s.id, "MCP server")?;
        let mcp_names: Vec<String> = document
            .mcp_servers
            .iter()
            .map(|s| name_key(&s.organization_id, &s.name))
            .collect();
        let mcp_servers = index(&mcp_names, |k| k, "MCP server name")?;
        index(&document.keys, |k| &k.id, "key")?;
        let organizations = index(&document.organizations, |o| &o.id, "organization")?;
        let projects = index(&document.projects, |p| &p.id, "project")?;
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
        let mut prices: HashMap<String, Vec<(time::OffsetDateTime, usize)>> = HashMap::new();
        for (i, p) in document.prices.iter().enumerate() {
            let same_org = deployments
                .get(&p.deployment_id)
                .is_some_and(|&d| document.deployments[d].organization_id == p.organization_id);
            let from = time::OffsetDateTime::parse(
                &p.effective_from,
                &time::format_description::well_known::Rfc3339,
            );
            match (same_org, from) {
                (true, Ok(from)) => prices
                    .entry(p.deployment_id.clone())
                    .or_default()
                    .push((from, i)),
                _ => {
                    return Err(SnapshotError::Reference(format!(
                        "price of `{}` from `{}`: unknown or foreign deployment, or bad effective_from",
                        p.deployment_id, p.price_list_id
                    )));
                }
            }
        }
        prices.values_mut().for_each(|v| v.sort_by_key(|(t, _)| *t));
        let mut limits = HashMap::new();
        for (i, l) in document.limits.iter().enumerate() {
            if limits.insert((l.level, l.id.clone()), i).is_some() {
                return Err(SnapshotError::Reference(format!(
                    "two limit sets for {:?} `{}`",
                    l.level, l.id
                )));
            }
        }
        let mut guardrails = HashMap::new();
        let mut patterns = Patterns::default();
        for g in &document.guardrails {
            let of = format!("guardrails of {:?} `{}`", g.level, g.id);
            // A rule the node cannot run is not skipped: it would be a check that nobody
            // makes.
            let level = Level::compile(g.level.into(), &g.rules, &mut patterns)
                .map_err(|e| SnapshotError::Reference(format!("{of}: {e}")))?;
            let key = (g.level, g.id.clone());
            if guardrails.insert(key, Arc::new(level)).is_some() {
                return Err(SnapshotError::Reference(format!("{of}: two entries")));
            }
        }
        Ok(Self {
            document,
            hash,
            providers,
            deployments,
            models,
            keys_by_hash,
            prices,
            limits,
            guardrails,
            mcp_servers,
            organizations,
            projects,
        })
    }

    /// Configuration version.
    /// The limit without contact with the control plane set by the installation, if any.
    pub fn max_disconnected(&self) -> Option<std::time::Duration> {
        self.document
            .installation
            .node_max_disconnected_seconds
            .map(std::time::Duration::from_secs)
    }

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
            .get(&name_key(organization_id, name))
            .map(|&i| &self.document.models[i])
    }

    /// MCP server of an organization, by the name in its address `/mcp/{name}`.
    pub fn mcp_server(&self, organization_id: &str, name: &str) -> Option<&lgw_mcp::Server> {
        self.mcp_servers
            .get(&name_key(organization_id, name))
            .map(|&i| &self.document.mcp_servers[i])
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

    /// Price of a deployment in force at `at`: the entry with the latest
    /// `effective_from` not after it.
    pub fn price_at(&self, deployment_id: &str, at: time::OffsetDateTime) -> Option<&Price> {
        let entries = self.prices.get(deployment_id)?;
        let n = entries.partition_point(|(from, _)| *from <= at);
        n.checked_sub(1)
            .map(|i| &self.document.prices[entries[i].1])
    }

    /// Settings of an organization; `None` means the defaults.
    pub fn organization(&self, id: &str) -> Option<&Organization> {
        self.organizations
            .get(id)
            .map(|&i| &self.document.organizations[i])
    }

    /// An active project, by id (0.8).
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.get(id).map(|&i| &self.document.projects[i])
    }

    /// Settings of the console chat, if the snapshot has them.
    pub fn chat(&self) -> Option<&ChatSettings> {
        self.document.installation.chat.as_ref()
    }

    /// False when the organization turned the console chat off.
    pub fn chat_enabled(&self, organization_id: &str) -> bool {
        self.organization(organization_id)
            .is_none_or(|o| o.chat_enabled)
    }

    /// True if responses to this organization's keys carry `x-gateway-deployment`.
    pub fn discloses_deployment(&self, organization_id: &str) -> bool {
        self.organization(organization_id)
            .is_some_and(|o| o.disclose_deployment_header)
    }

    /// Limits set on one level, if any.
    pub fn limits(&self, level: LimitLevel, id: &str) -> Option<&LimitSet> {
        self.limits
            .get(&(level, id.to_string()))
            .map(|&i| &self.document.limits[i])
    }

    /// The content rules of a request: those of its organization, project and key. The
    /// console chat has no key (ADR-0036).
    pub fn guardrails(&self, organization: &str, project: &str, key: Option<&str>) -> Guardrails {
        let chain = [
            Some((LimitLevel::Organization, organization)),
            Some((LimitLevel::Project, project)),
            key.map(|k| (LimitLevel::Key, k)),
        ];
        let levels = chain.into_iter().flatten();
        let levels = levels.filter_map(|(l, id)| self.guardrails.get(&(l, id.to_string())));
        Guardrails::new(levels.cloned().collect())
    }

    /// Count of entities per kind, for logs.
    pub fn summary(&self) -> BTreeMap<&'static str, usize> {
        BTreeMap::from([
            ("providers", self.document.providers.len()),
            ("deployments", self.document.deployments.len()),
            ("models", self.document.models.len()),
            ("keys", self.document.keys.len()),
            ("prices", self.document.prices.len()),
            ("limits", self.document.limits.len()),
            ("policies", self.document.policies.len()),
            ("guardrails", self.document.guardrails.len()),
            ("mcp_servers", self.document.mcp_servers.len()),
            ("organizations", self.document.organizations.len()),
            ("projects", self.document.projects.len()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgw_spi::FindingSide;

    const EXAMPLE: &str = include_str!("../../../spec/fixtures/snapshot/0.13/example.json");
    const PREVIOUS: &str = include_str!("../../../spec/fixtures/snapshot/0.12/example.json");
    /// Two minors back: only its content, read as the current version, for the rules of
    /// the fields it lacks.
    const OLDER: &str = include_str!("../../../spec/fixtures/snapshot/0.8/example.json");

    fn with_key(key: &str) -> Vec<u8> {
        EXAMPLE
            .replace(
                "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                &hash_api_key(key),
            )
            .into_bytes()
    }

    #[test]
    fn the_previous_minor_is_read_only_from_the_disk_copy() {
        let from_cp = Snapshot::from_json(PREVIOUS.as_bytes()).unwrap_err();
        assert!(
            matches!(&from_cp, SnapshotError::Version { found, .. } if found == "0.12.0"),
            "{from_cp}"
        );
        let disk = Snapshot::from_disk_copy(PREVIOUS.as_bytes()).unwrap();
        assert_eq!(disk.document.schema_version, "0.12.0");
        assert!(
            disk.document.mcp_servers.is_empty(),
            "0.12 has no MCP servers"
        );

        let older = PREVIOUS.replace("\"0.12.0\"", "\"0.11.0\"");
        let err = Snapshot::from_disk_copy(older.as_bytes()).unwrap_err();
        assert!(matches!(err, SnapshotError::Version { .. }), "{err}");
    }

    #[test]
    fn the_installation_carries_the_egress_rules() {
        let snap = Snapshot::from_json(EXAMPLE.as_bytes()).unwrap();
        let rules = snap
            .document
            .installation
            .egress_allowlist
            .as_deref()
            .unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].cidr_or_host, "127.0.0.1/32");
        assert_eq!(rules[0].ports, [11434]);
        assert_eq!(rules[0].organization_ids, ["org_default01"]);
        assert!(rules[1].ports.is_empty() && rules[1].organization_ids.is_empty());
    }

    #[test]
    fn local_needs_a_provider_in_house_and_a_model_that_runs_there() {
        // The disk copy also accepts the previous minor.
        let local_of = |json: &str| {
            let snap = Snapshot::from_disk_copy(json.as_bytes()).unwrap();
            snap.document
                .deployments
                .iter()
                .map(|d| {
                    let p = snap.provider(&d.provider_id).unwrap();
                    (d.id.clone(), is_local(p, d))
                })
                .collect::<Vec<_>>()
        };
        let pairs = |v: &[(&str, bool)]| {
            v.iter()
                .map(|(id, l)| (id.to_string(), *l))
                .collect::<Vec<_>>()
        };
        // 0.9 on: Ollama in house, but its cloud model runs on ollama.com.
        assert_eq!(
            local_of(EXAMPLE),
            pairs(&[
                ("dep_claudehaiku", false),
                ("dep_ollamanimble", true),
                ("dep_ollamacloud", false),
            ])
        );
        // 0.8 has neither field: the family rule.
        assert_eq!(
            local_of(&OLDER.replace("\"0.8.0\"", "\"0.13.0\"")),
            pairs(&[("dep_claudehaiku", false), ("dep_ollamanimble", true)])
        );
        // A provider that is not in house stays outside whatever its deployments say.
        let third_party = EXAMPLE.replace(
            r#""family": "ollama",
      "adapter": "openai_compatible",
      "on_premises": true"#,
            r#""family": "ollama",
      "adapter": "openai_compatible",
      "on_premises": false"#,
        );
        assert_ne!(third_party, EXAMPLE);
        assert!(local_of(&third_party).iter().all(|(_, l)| !l));
    }

    #[test]
    fn the_installation_sets_the_limit_without_contact() {
        let snap = Snapshot::from_json(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(
            snap.max_disconnected(),
            Some(std::time::Duration::from_secs(86400))
        );
        let short = EXAMPLE.replace("86400", "60");
        assert!(matches!(
            Snapshot::from_json(short.as_bytes()),
            Err(SnapshotError::Schema(_))
        ));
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
    fn budget_periods_are_utc_calendar_periods() {
        let at = |s: &str| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
        };
        // Sunday 13 December 2026, late evening in Rome.
        let now = at("2026-12-13T23:30:00+01:00");
        assert_eq!(BudgetPeriod::Day.start(now), at("2026-12-13T00:00:00Z"));
        assert_eq!(BudgetPeriod::Day.end(now), at("2026-12-14T00:00:00Z"));
        assert_eq!(BudgetPeriod::Week.start(now), at("2026-12-07T00:00:00Z"));
        assert_eq!(BudgetPeriod::Week.end(now), at("2026-12-14T00:00:00Z"));
        assert_eq!(BudgetPeriod::Month.start(now), at("2026-12-01T00:00:00Z"));
        assert_eq!(BudgetPeriod::Month.end(now), at("2027-01-01T00:00:00Z"));
        let monday = at("2026-12-14T00:00:00Z");
        assert_eq!(BudgetPeriod::Week.start(monday), monday);
    }

    #[test]
    fn prices_follow_effective_from() {
        let mut doc: serde_json::Value = serde_json::from_slice(&with_key("k")).unwrap();
        let mut later = doc["prices"][0].clone();
        later["price_list_id"] = "prl_2027list".into();
        later["effective_from"] = "2027-01-01T00:00:00Z".into();
        later["input_per_mtok"] = "2".into();
        doc["prices"].as_array_mut().unwrap().push(later);
        let snap = Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
        let at = |s: &str| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
        };
        assert!(
            snap.price_at("dep_claudehaiku", at("2026-11-30T23:59:59Z"))
                .is_none()
        );
        let dec = snap
            .price_at("dep_claudehaiku", at("2026-12-15T00:00:00Z"))
            .unwrap();
        assert_eq!(dec.price_list_id, "prl_2026q4list");
        let jan = snap
            .price_at("dep_claudehaiku", at("2027-01-01T00:00:00Z"))
            .unwrap();
        assert_eq!(jan.price_list_id, "prl_2027list");
        // 1000 input, 2000 cache reads, 0 writes, 500 output at 1 / 0.1 / 1.25 / 5
        let cost = dec.cost(Billable {
            input_tokens: 1000,
            cache_read_tokens: 2000,
            cache_write_tokens: 0,
            output_tokens: 500,
        });
        assert_eq!(crate::money::format(cost), "0.0037");
        assert_eq!(
            snap.limits(LimitLevel::Key, "key_example0001")
                .unwrap()
                .rate_limits
                .len(),
            3
        );
        doc["prices"][0]["deployment_id"] = "dep_missing".into();
        assert!(Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).is_err());
    }

    #[test]
    fn organization_settings_default_to_off() {
        let mut doc: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        let snap = Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(!snap.discloses_deployment("org_default01"));
        assert!(
            !snap.discloses_deployment("org_unknown001"),
            "absent means defaults"
        );
        doc["organizations"][0]["disclose_deployment_header"] = true.into();
        let snap = Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(snap.discloses_deployment("org_default01"));
        let twice = doc["organizations"][0].clone();
        doc["organizations"].as_array_mut().unwrap().push(twice);
        let err = Snapshot::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap_err();
        assert!(err.to_string().contains("duplicate organization"), "{err}");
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
    fn guardrails_of_the_chain_apply_together() {
        let snap = Snapshot::from_json(EXAMPLE.as_bytes()).unwrap();
        let on = |key, side| {
            let rules = snap.guardrails("org_default01", "prj_default01", key);
            rules.looks_at(side)
        };
        assert!(on(Some("key_example0001"), FindingSide::Request));
        assert!(on(None, FindingSide::Response));
        assert!(
            !snap
                .guardrails("org_second0001", "prj_second0001", None)
                .looks_at(FindingSide::Request)
        );

        let mut doc: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        doc["guardrails"][1]["rules"][0]["check"]["pattern"] = "(".into();
        let err = Snapshot::from_json(doc.to_string().as_bytes()).unwrap_err();
        assert!(err.to_string().contains("does not compile"), "{err}");
        doc["guardrails"][1] = doc["guardrails"][0].clone();
        let err = Snapshot::from_json(doc.to_string().as_bytes()).unwrap_err();
        assert!(err.to_string().contains("two entries"), "{err}");
    }

    #[test]
    fn mcp_servers_are_found_by_name_in_their_organization() {
        let snap = Snapshot::from_json(EXAMPLE.as_bytes()).unwrap();
        let first = snap.document.mcp_servers[0].clone();
        let found = snap.mcp_server(&first.organization_id, &first.name);
        assert_eq!(found, Some(&first));
        assert!(snap.mcp_server("org_second0001", &first.name).is_none());

        let mut doc: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        let mut twin = doc["mcp_servers"][0].clone();
        twin["id"] = "mcp_twin0000001".into();
        doc["mcp_servers"].as_array_mut().unwrap().push(twin);
        let err = Snapshot::from_json(doc.to_string().as_bytes()).unwrap_err();
        assert!(err.to_string().contains("duplicate MCP server"), "{err}");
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
