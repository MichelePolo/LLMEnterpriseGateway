//! What a node serves from: the snapshot plus the adapters it needs, and the routing
//! decisions taken on it. Everything here is in memory (invariant 4), the provider
//! credentials too: the node opens them from the snapshot and never writes them down.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;

use lgw_adapter_bifrost::{BifrostAdapter, BifrostConfig};
use lgw_adapter_common::{HttpClients, never_connected};
use lgw_adapter_openai_compatible::OpenAiCompatibleAdapter;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ConstraintMode, DeploymentFamily, Dialect,
    EmbeddingRequest, EmbeddingResponse, ErrorCategory, GatewayCode, ProviderErrorDetail,
    ProviderFamily as CanonicalFamily, RequestConstraints, Warning, WarningCode,
};
use lgw_config::secrets::NodeKey;
use lgw_config::{AdapterKind, FallbackOn, LogicalModel, ProviderFamily, RouteTarget, Snapshot};
use lgw_egress::{AllowEntry, Refusal, Rules};
use lgw_mcp_client::transport::{Failure, Upstream};
use lgw_policy::{Engine, EngineError, McpElement, McpTarget, Principal, RequestContext, Scope};
use lgw_spi::{
    AdapterDescriptor, Candidate, Credential, Deployment, DeploymentHints, EventStream, Health,
    ProviderAdapter, RawRequest, RawResponse, RouteRequest, RoutingStrategy, Timeouts,
};

/// `provider.code` of a call this node did not make because it cannot read the provider's
/// credential.
pub(crate) const NOT_CONFIGURED: &str = "provider_not_configured";

/// A deployment ready to call.
#[derive(Clone)]
pub struct Target {
    pub deployment: Deployment,
    /// Provider family as configured (`ollama`, `anthropic`...), for events and traces.
    pub provider_family: ProviderFamily,
    pub adapter: Arc<dyn ProviderAdapter>,
    /// Price in force when the request was admitted, for the cost in the usage event.
    pub price: Option<lgw_config::Price>,
    /// Hosted in house: the rule of `resource.local` (ADR-0039).
    pub local: bool,
}

impl Target {
    /// True if the client's body goes to this target unchanged (faithful mode): only the
    /// dialects that have it.
    pub fn forwards(&self, dialect: Dialect) -> bool {
        matches!(dialect, Dialect::Messages | Dialect::Responses)
            && self.adapter.can_forward(&self.deployment, dialect)
    }

    /// True if this target speaks the client's dialect (docs/spec/inference-api.md#modalità):
    /// Messages and Responses only in faithful mode.
    pub fn speaks(&self, dialect: Dialect) -> bool {
        use ProviderFamily as F;
        let family = self.provider_family;
        match dialect {
            Dialect::Messages => family == F::Anthropic && self.forwards(dialect),
            Dialect::Responses => family == F::Openai && self.forwards(dialect),
            Dialect::ChatCompletions => matches!(
                family,
                F::Openai | F::Xai | F::OpenaiCompatible | F::Ollama | F::Vllm | F::Lmstudio
            ),
            Dialect::Embeddings => matches!(
                family,
                F::Openai | F::OpenaiCompatible | F::Ollama | F::Vllm | F::Lmstudio
            ),
        }
    }

    /// The warnings born on `request` going to this target: those of the translation (SPI
    /// `request_warnings`), a `parameter_dropped` for each forwarded field the body does not
    /// carry (SPI `extra_fields`, docs/spec/inference-api.md#campi-inoltrati), and one for
    /// each field of the body the gateway does not understand, which only a body forwarded
    /// unchanged carries (docs/spec/inference-api.md#campi-sconosciuti). Empty for a body
    /// forwarded unchanged. `None` when the adapter cannot tell before the call.
    pub fn request_warnings(&self, request: RouteRequest<'_>) -> Option<Vec<Warning>> {
        let (client, mut out) = match request {
            RouteRequest::Chat(r) if self.forwards(r.client.dialect) => return Some(Vec::new()),
            RouteRequest::Chat(r) => {
                let mut out = self.adapter.request_warnings(&self.deployment, r)?;
                let carried = self.adapter.extra_fields(&self.deployment, r);
                out.extend(
                    lgw_dialect_chat::forwarded::requested(r)
                        .into_iter()
                        .filter(|f| !carried.contains(f))
                        .map(|f| Warning {
                            code: WarningCode::ParameterDropped,
                            message: "this destination does not receive this forwarded field"
                                .into(),
                            field: Some(f.to_string()),
                        }),
                );
                (&r.client, out)
            }
            RouteRequest::Embeddings(r) => (&r.client, Vec::new()),
        };
        out.extend(client.unknown_fields.iter().flatten().map(|f| {
            Warning {
                code: WarningCode::ParameterDropped,
                message: "the gateway does not understand this field: only a body forwarded \
                      unchanged carries it"
                    .into(),
                field: Some(f.clone()),
            }
        }));
        Some(out)
    }
}

/// The adapter of the self-hosted providers. With the egress rules of the snapshot there is
/// one per organization, because the rules depend on the organization that owns the
/// provider (ADR-0038); a snapshot without them (before 0.9) gets one for all, unchecked.
enum SelfHosted {
    Unchecked(Arc<OpenAiCompatibleAdapter>),
    PerOrganization(HashMap<String, Arc<OpenAiCompatibleAdapter>>),
}

fn allowlist(list: &[lgw_config::EgressRule]) -> Arc<[AllowEntry]> {
    list.iter()
        .map(|r| AllowEntry {
            cidr_or_host: r.cidr_or_host.clone(),
            ports: r.ports.clone(),
            organization_ids: r.organization_ids.clone(),
            note: None,
        })
        .collect()
}

/// The HTTP clients towards the MCP servers, one set for each organization that has some: the
/// egress rules depend on it (ADR-0038). Without rules in the snapshot nothing is allowed
/// that needs one.
fn mcp_clients(snapshot: &Snapshot) -> HashMap<String, HttpClients> {
    let document = &snapshot.document;
    let list = document.installation.egress_allowlist.as_deref();
    let allowlist = allowlist(list.unwrap_or_default());
    let mut clients = HashMap::new();
    for server in &document.mcp_servers {
        let org = &server.organization_id;
        clients.entry(org.clone()).or_insert_with(|| {
            let rules = Rules::new(allowlist.clone(), org);
            HttpClients::with_rules(rules)
        });
    }
    clients
}

impl SelfHosted {
    fn new(snapshot: &Snapshot) -> Self {
        let Some(list) = &snapshot.document.installation.egress_allowlist else {
            return Self::Unchecked(Arc::new(OpenAiCompatibleAdapter::new()));
        };
        let allowlist = allowlist(list);
        let adapters = snapshot
            .document
            .providers
            .iter()
            .filter(|p| p.adapter == AdapterKind::OpenaiCompatible)
            .map(|p| p.organization_id.as_str())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .map(|org| {
                let rules = Rules::new(allowlist.clone(), org);
                (
                    org.to_string(),
                    Arc::new(OpenAiCompatibleAdapter::with_egress(rules)),
                )
            })
            .collect();
        Self::PerOrganization(adapters)
    }

    fn for_organization(&self, org_id: &str) -> Option<Arc<OpenAiCompatibleAdapter>> {
        match self {
            Self::Unchecked(a) => Some(a.clone()),
            Self::PerOrganization(map) => map.get(org_id).cloned(),
        }
    }
}

/// Snapshot and adapters of a node.
pub struct Runtime {
    pub snapshot: Snapshot,
    self_hosted: SelfHosted,
    bifrost: Option<Arc<BifrostAdapter>>,
    /// The address of the Bifrost sidecar in use: the snapshot's, or this node's own.
    bifrost_url: Option<String>,
    strategies: Vec<Box<dyn RoutingStrategy>>,
    /// Access policies of the snapshot, compiled once (ADR-0026).
    policies: Engine,
    /// Provider credentials from the snapshot `secrets`, by provider id (ADR-0032).
    credentials: Credentials,
    /// Clients towards the MCP servers, by organization.
    mcp_clients: HashMap<String, HttpClients>,
}

/// The credentials of the snapshot this node could open.
#[derive(Default)]
struct Credentials {
    providers: HashMap<String, Credential>,
    mcp_servers: HashMap<String, Credential>,
}

/// Connection timeout towards an MCP server, in milliseconds.
const MCP_CONNECT_MS: u64 = 5000;

/// Who sends a request and what the access policies can read about it.
pub struct Gate<'a> {
    pub who: Principal<'a>,
    pub context: RequestContext,
    /// A content rule keeps the request on premises: the error when no target is.
    pub keep_local: Option<CanonicalError>,
}

fn canonical_family(f: ProviderFamily) -> CanonicalFamily {
    match f {
        ProviderFamily::Anthropic => CanonicalFamily::Anthropic,
        ProviderFamily::Openai => CanonicalFamily::Openai,
        ProviderFamily::Xai => CanonicalFamily::Xai,
        ProviderFamily::Google => CanonicalFamily::Google,
        ProviderFamily::OpenaiCompatible
        | ProviderFamily::Ollama
        | ProviderFamily::Vllm
        | ProviderFamily::Lmstudio => CanonicalFamily::OpenaiCompatible,
    }
}

/// Built-in strategy `priority`: lowest priority first, then highest weight; unhealthy
/// targets go last instead of disappearing, so a wrong health reading never empties a
/// route.
pub struct PriorityStrategy;

impl RoutingStrategy for PriorityStrategy {
    fn name(&self) -> &str {
        "priority"
    }

    fn rank(&self, _request: RouteRequest<'_>, candidates: &[Candidate]) -> Vec<String> {
        let mut c: Vec<&Candidate> = candidates.iter().collect();
        c.sort_by_key(|c| {
            (
                c.health == Health::Unhealthy,
                c.priority,
                std::cmp::Reverse(c.weight),
            )
        });
        c.into_iter().map(|c| c.deployment_id.clone()).collect()
    }
}

/// Error the client gets when no target can take the request.
fn no_target(message: impl Into<String>, field: Option<&str>) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::UnsupportedFeature,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: field.map(str::to_string),
        provider: None,
        code: None,
    }
}

/// The credentials of `snapshot`, opened with the key of this node. A node that cannot open
/// them still serves the snapshot: the providers that have a credential then answer
/// `provider_not_configured` ([`Unconfigured`]), the MCP servers `server_unavailable`, and
/// the log says why at every snapshot (ADR-0032).
fn credentials(snapshot: &Snapshot, key: Option<&NodeKey>) -> Credentials {
    let Some(jwe) = &snapshot.document.secrets else {
        return Credentials::default();
    };
    let Some(key) = key else {
        tracing::error!(
            "the snapshot carries provider credentials but this node has no GATEWAY_NODE_TOKEN \
             to open them: providers with a credential answer provider_not_configured"
        );
        return Credentials::default();
    };
    let readable = |secrets: std::collections::BTreeMap<String, _>| {
        let secrets = secrets.into_iter();
        secrets
            .map(|(id, s): (_, lgw_config::secrets::ProviderSecret)| {
                (id, Credential::new(s.credential))
            })
            .collect()
    };
    match jwe.open(key) {
        Ok(opened) => {
            tracing::info!(node = %opened.kid, providers = opened.content.providers.len(), mcp_servers = opened.content.mcp_servers.len(), "credentials opened");
            Credentials {
                providers: readable(opened.content.providers),
                mcp_servers: readable(opened.content.mcp_servers),
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "cannot open the provider credentials of the snapshot: providers with a credential answer provider_not_configured, MCP servers server_unavailable");
            Credentials::default()
        }
    }
}

/// Stands in for the adapter of a provider whose credential this node cannot read: every
/// call fails with the provider error `provider_not_configured`, so the route falls back,
/// and the provider is never called without its key.
struct Unconfigured {
    inner: Arc<dyn ProviderAdapter>,
    family: CanonicalFamily,
    provider_id: String,
}

impl Unconfigured {
    fn error(&self) -> CanonicalError {
        CanonicalError {
            category: ErrorCategory::ProviderError,
            retryable: false,
            retry_after: None,
            message: format!(
                "this gateway node cannot read the credential of provider {}: a gateway \
                 configuration problem",
                self.provider_id
            ),
            field: None,
            code: None,
            provider: Some(Box::new(ProviderErrorDetail {
                family: Some(self.family),
                http_status: None,
                code: Some(NOT_CONFIGURED.into()),
                body: None,
            })),
        }
    }
}

#[async_trait]
impl ProviderAdapter for Unconfigured {
    fn descriptor(&self) -> AdapterDescriptor {
        self.inner.descriptor()
    }

    async fn complete(
        &self,
        _: &Deployment,
        _: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError> {
        Err(self.error())
    }

    async fn stream(
        &self,
        _: &Deployment,
        _: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError> {
        Err(self.error())
    }

    async fn health(&self, _: &Deployment) -> Health {
        Health::Unhealthy
    }

    async fn embed(
        &self,
        _: &Deployment,
        _: EmbeddingRequest,
    ) -> Result<EmbeddingResponse, CanonicalError> {
        Err(self.error())
    }

    fn can_forward(&self, d: &Deployment, dialect: Dialect) -> bool {
        self.inner.can_forward(d, dialect)
    }

    fn request_warnings(&self, d: &Deployment, request: &CanonicalRequest) -> Option<Vec<Warning>> {
        self.inner.request_warnings(d, request)
    }

    fn extra_fields(&self, d: &Deployment, request: &CanonicalRequest) -> Vec<&'static str> {
        self.inner.extra_fields(d, request)
    }

    async fn forward(&self, _: &Deployment, _: RawRequest) -> Result<RawResponse, CanonicalError> {
        Err(self.error())
    }
}

fn bifrost_adapter(base_url: &str) -> Arc<BifrostAdapter> {
    Arc::new(BifrostAdapter::new(BifrostConfig {
        base_url: base_url.to_string(),
    }))
}

impl Runtime {
    /// Fails if a policy of the snapshot does not compile against the schema of this node:
    /// the snapshot is then refused and the node keeps the one in use. `key` opens the
    /// provider credentials (`GATEWAY_NODE_TOKEN`); without it, or if it does not open
    /// them, the snapshot is served anyway.
    pub fn new(snapshot: Snapshot, key: Option<&NodeKey>) -> Result<Self, EngineError> {
        let policies = Engine::build(&snapshot.document.policies)?;
        let credentials = credentials(&snapshot, key);
        let bifrost_url = snapshot
            .document
            .sidecars
            .bifrost
            .as_ref()
            .map(|s| s.base_url.clone());
        Ok(Self {
            self_hosted: SelfHosted::new(&snapshot),
            mcp_clients: mcp_clients(&snapshot),
            snapshot,
            bifrost: bifrost_url.as_deref().map(bifrost_adapter),
            bifrost_url,
            strategies: vec![Box::new(PriorityStrategy)],
            policies,
            credentials,
        })
    }

    /// Uses the node's own Bifrost (`GATEWAY_BIFROST_URL`) instead of the snapshot's. A
    /// snapshot without Bifrost stays without: no provider needs it.
    pub fn with_bifrost_url(mut self, own: Option<&str>) -> Self {
        if let Some(url) = own
            && self.bifrost_url.is_some()
        {
            self.bifrost = Some(bifrost_adapter(url));
            self.bifrost_url = Some(url.to_string());
        }
        self
    }

    /// The Bifrost sidecar this node calls, if a provider of the snapshot needs one.
    pub fn bifrost_url(&self) -> Option<&str> {
        self.bifrost_url.as_deref()
    }

    /// The deployment `deployment_id` ready to call, without routing: what a capability
    /// test calls. `None` without the deployment, or without an adapter for its provider.
    pub(crate) fn target(&self, deployment_id: &str) -> Option<Target> {
        let d = self.snapshot.deployment(deployment_id)?;
        let p = self.snapshot.provider(&d.provider_id)?;
        let mut adapter: Arc<dyn ProviderAdapter> = match p.adapter {
            AdapterKind::OpenaiCompatible => {
                self.self_hosted.for_organization(&p.organization_id)?
            }
            AdapterKind::Bifrost => self.bifrost.clone()?,
        };
        let credential = self.credentials.providers.get(&p.id).cloned();
        if p.has_credential && credential.is_none() {
            adapter = Arc::new(Unconfigured {
                inner: adapter,
                family: canonical_family(p.family),
                provider_id: p.id.clone(),
            });
        }
        Some(Target {
            deployment: Deployment {
                id: d.id.clone(),
                family: canonical_family(p.family),
                upstream_model: d.upstream_model.clone(),
                base_url: p.base_url.clone(),
                timeouts: Timeouts {
                    connect_ms: p.timeouts.connect_ms,
                    first_byte_ms: p.timeouts.first_byte_ms,
                    stream_idle_ms: p.timeouts.stream_idle_ms,
                    total_ms: p.timeouts.total_ms,
                },
                hints: DeploymentHints {
                    reasoning: d.capabilities.reasoning,
                    supports_n: d.capabilities.supports_n,
                    max_output_tokens: d.capabilities.max_output_tokens,
                    logprobs: d.capabilities.logprobs,
                },
                credential,
                extra_headers: p.extra_headers.clone(),
            },
            provider_family: p.family,
            adapter,
            price: self
                .snapshot
                .price_at(&d.id, time::OffsetDateTime::now_utc())
                .cloned(),
            local: lgw_config::is_local(p, d),
        })
    }

    /// The plan of `request` and how it came about: every target of the route with the
    /// first stage that removed it or its attempt (docs/spec/inference-api.md#anteprima).
    /// The stages, in order: capabilities (and the vector space of an embedding route),
    /// access policies, the request's constraints (ADR-0054) with the `local` a content rule
    /// may add (ADR-0063), then the routing strategy
    /// and the attempts the route allows, one with `fallback=?0`. A stage that removes
    /// every target ends the plan with the error the request gets: `unsupported_feature`,
    /// a permission error with the ids of the policies, `constraints_unsatisfiable` or
    /// `guardrail_blocked`.
    ///
    /// `Err` is for what comes before any target: an `n` the logical model does not allow,
    /// an unknown strategy.
    pub fn route(
        &self,
        model: &LogicalModel,
        request: RouteRequest<'_>,
        gate: &Gate<'_>,
    ) -> Result<Routed, CanonicalError> {
        if let RouteRequest::Chat(req) = request {
            check_choices(model, req)?;
        }
        let strategy = self
            .strategies
            .iter()
            .find(|s| s.name() == model.route.strategy)
            .ok_or_else(|| CanonicalError {
                category: ErrorCategory::Internal,
                retryable: false,
                retry_after: None,
                message: format!("unknown routing strategy {}", model.route.strategy),
                field: None,
                provider: None,
                code: None,
            })?;
        let mut routed = Routed {
            targets: Vec::new(),
            steps: self.steps(model),
            error: None,
            denied_by: Vec::new(),
        };

        for s in &mut routed.steps {
            let missing = self.missing(request, &s.deployment_id);
            if !missing.is_empty() {
                s.removed = Some(Removal::Capability(missing));
            }
        }
        if let RouteRequest::Embeddings(_) = request {
            self.keep_vector_space(model, &mut routed.steps);
        }
        if open(&mut routed.steps).next().is_none() {
            let no_embeddings = matches!(request, RouteRequest::Embeddings(_))
                && routed.steps.iter().all(|s| {
                    matches!(&s.removed, Some(Removal::Capability(c)) if c.contains(&"embeddings"))
                });
            routed.error = Some(if no_embeddings {
                no_target(
                    format!(
                        "Il modello logico {} non ha deployment di embedding",
                        model.name
                    ),
                    Some("model"),
                )
            } else {
                no_target(
                    format!(
                        "nessun deployment del modello {} supporta questa richiesta",
                        model.name
                    ),
                    None,
                )
            });
            return Ok(routed);
        }

        if self
            .policies
            .applies_to(gate.who.organization_id, Scope::Models)
        {
            let mut forbidden = Vec::new();
            for s in open(&mut routed.steps) {
                let ids = self.forbidden_by(model, gate, &s.deployment_id);
                if !ids.is_empty() {
                    forbidden.extend(ids.iter().cloned());
                    s.removed = Some(Removal::Policy(ids));
                }
            }
            if open(&mut routed.steps).next().is_none() {
                forbidden.sort();
                forbidden.dedup();
                routed.error = Some(CanonicalError {
                    category: ErrorCategory::Permission,
                    retryable: false,
                    retry_after: None,
                    message: format!(
                        "Le policy dell'organizzazione non consentono il modello {} per questa richiesta ({})",
                        model.name,
                        forbidden.join(", ")
                    ),
                    field: Some("model".into()),
                    provider: None,
                    code: None,
                });
                routed.denied_by = forbidden;
                return Ok(routed);
            }
        }

        let constraints = match request {
            RouteRequest::Chat(r) => r.client.constraints.as_ref(),
            RouteRequest::Embeddings(r) => r.client.constraints.as_ref(),
        };
        let added = gate
            .keep_local
            .as_ref()
            .filter(|_| !constraints.is_some_and(|c| c.local));
        if constraints.is_some() || added.is_some() {
            let mut c = constraints.cloned().unwrap_or_default();
            c.local |= added.is_some();
            let mut removed = Vec::new();
            for s in open(&mut routed.steps) {
                if let Some(r) = self.removal(request, &c, &s.deployment_id) {
                    removed.push(r.clone());
                    s.removed = Some(r);
                }
            }
            if open(&mut routed.steps).next().is_none() {
                routed.error = Some(match added {
                    Some(e) if removed.contains(&Removal::Local) => e.clone(),
                    _ => unsatisfiable(model, &removed),
                });
                return Ok(routed);
            }
        }

        let one = constraints.is_some_and(|c| !c.fallback);
        let (attempts, past) = if one {
            (1, Removal::Fallback)
        } else {
            (model.route.max_attempts as usize, Removal::MaxAttempts)
        };
        let candidates: Vec<Candidate> = open(&mut routed.steps)
            .map(|s| Candidate {
                deployment_id: s.deployment_id.clone(),
                priority: s.priority,
                weight: s.weight,
                health: Health::Healthy,
            })
            .collect();
        for id in strategy.rank(request, &candidates) {
            let Some(s) = routed
                .steps
                .iter_mut()
                .find(|s| s.deployment_id == id && s.removed.is_none() && s.attempt.is_none())
            else {
                continue;
            };
            if routed.targets.len() >= attempts {
                s.removed = Some(past.clone());
                continue;
            }
            match self.target(&id) {
                Some(t) => {
                    routed.targets.push(t);
                    s.attempt = Some(routed.targets.len());
                }
                None => s.removed = Some(Removal::Capability(vec!["adapter"])),
            }
        }
        // A candidate the strategy did not rank is not tried.
        for s in open(&mut routed.steps) {
            if s.attempt.is_none() {
                s.removed = Some(past.clone());
            }
        }
        if routed.targets.is_empty() {
            routed.error = Some(no_target(
                format!(
                    "nessun deployment del modello {} supporta questa richiesta",
                    model.name
                ),
                None,
            ));
        }
        Ok(routed)
    }

    /// The targets of the route whose deployment and provider are in the snapshot, in
    /// route order, none removed yet.
    fn steps(&self, model: &LogicalModel) -> Vec<Step> {
        model
            .route
            .targets
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let d = self.snapshot.deployment(&t.deployment_id)?;
                let p = self.snapshot.provider(&d.provider_id)?;
                Some(Step {
                    position: i + 1,
                    deployment_id: d.id.clone(),
                    provider_family: p.family,
                    local: lgw_config::is_local(p, d),
                    priority: t.priority,
                    weight: t.weight,
                    attempt: None,
                    removed: None,
                })
            })
            .collect()
    }

    /// What the deployment lacks for `request`, with the names of the Admin API
    /// capabilities, and `adapter` when this node cannot call its provider.
    fn missing(&self, request: RouteRequest<'_>, deployment_id: &str) -> Vec<&'static str> {
        let Some(d) = self.snapshot.deployment(deployment_id) else {
            return vec!["adapter"];
        };
        let c = &d.capabilities;
        let mut out = Vec::new();
        match request {
            RouteRequest::Chat(req) => {
                let n = req.generation.as_ref().and_then(|g| g.n).unwrap_or(1);
                let wants_tools = req.tools.as_ref().is_some_and(|t| !t.is_empty());
                if !c.chat {
                    out.push("chat");
                }
                if wants_tools && !c.tools {
                    out.push("tools");
                } else if wants_tools && req.stream && !c.streaming_tools() {
                    // Tools without streaming work, with streaming they get lost (ADR-0056).
                    out.push("streaming_tools");
                }
                if n > 1 && !c.supports_n {
                    out.push("supports_n");
                }
            }
            RouteRequest::Embeddings(_) => {
                if !c.embeddings {
                    out.push("embeddings");
                }
            }
        }
        let adapter = self
            .snapshot
            .provider(&d.provider_id)
            .is_some_and(|p| match p.adapter {
                AdapterKind::OpenaiCompatible => self
                    .self_hosted
                    .for_organization(&p.organization_id)
                    .is_some(),
                AdapterKind::Bifrost => self.bifrost.is_some(),
            });
        if !adapter {
            out.push("adapter");
        }
        out
    }

    /// Rule 2 of embeddings: the targets outside the vector space of the route leave it.
    /// The reference comes from the configuration, never from this node: every target
    /// with the `embeddings` capability counts, even one this node cannot call.
    fn keep_vector_space(&self, model: &LogicalModel, steps: &mut [Step]) {
        let embedding: Vec<(&RouteTarget, &str)> = model
            .route
            .targets
            .iter()
            .filter_map(|t| {
                self.snapshot
                    .deployment(&t.deployment_id)
                    .filter(|d| d.capabilities.embeddings)
                    .map(|d| (t, d.upstream_model.as_str()))
            })
            .collect();
        let kept: Vec<&str> = same_vector_space(&embedding)
            .iter()
            .map(|t| t.deployment_id.as_str())
            .collect();
        for s in open(steps) {
            if !kept.contains(&s.deployment_id.as_str()) {
                s.removed = Some(Removal::VectorSpace);
            }
        }
    }

    /// The access policies that forbid an element of an MCP server at a Unix time; none when
    /// it is allowed. `name` is the one of the element, or the decoded address that is read.
    pub fn mcp_forbidden_by(
        &self,
        who: Principal<'_>,
        server: &lgw_mcp::Server,
        kind: lgw_mcp::Kind,
        name: &str,
        unix: i64,
    ) -> Vec<String> {
        let element = match kind {
            lgw_mcp::Kind::Tool => McpElement::Tool(name),
            lgw_mcp::Kind::Prompt => McpElement::Prompt(name),
            lgw_mcp::Kind::Resource | lgw_mcp::Kind::ResourceTemplate => McpElement::Resource(name),
        };
        let target = McpTarget {
            server_id: &server.id,
            server: &server.name,
            local: server.on_premises,
            element,
        };
        let verdict = self.policies.check_mcp(who, target, unix);
        for e in &verdict.errors {
            tracing::warn!(server = %server.id, error = %e, "access policy rule skipped");
        }
        match verdict.allowed {
            true => Vec::new(),
            false => verdict.policy_ids,
        }
    }

    /// An MCP server ready to call: its address with the egress rules of its organization, and
    /// its credential. The server is never called without the credential it has.
    pub async fn mcp_upstream(&self, server: &lgw_mcp::Server) -> Result<Upstream, Failure> {
        let clients = self.mcp_clients_of(server)?;
        let client = clients.checked(MCP_CONNECT_MS, &server.url).await;
        self.mcp_upstream_with(server, client)
    }

    fn mcp_clients_of(&self, server: &lgw_mcp::Server) -> Result<&HttpClients, Failure> {
        let clients = self.mcp_clients.get(&server.organization_id);
        clients.ok_or(Failure::Egress("no egress rules".into()))
    }

    fn mcp_upstream_with(
        &self,
        server: &lgw_mcp::Server,
        client: Result<reqwest::Client, Refusal>,
    ) -> Result<Upstream, Failure> {
        let credential = self.credentials.mcp_servers.get(&server.id);
        if server.has_credential && credential.is_none() {
            let what = "this node cannot read the credential of the server";
            return Err(Failure::Unexpected(what.into()));
        }
        let client = client.map_err(|refusal| match refusal {
            Refusal::Denied(why) => Failure::Egress(why),
            Refusal::Unresolved(_) => Failure::Dns,
            Refusal::Invalid(_) => Failure::Unexpected("the address is not valid".into()),
        })?;
        let header = server.credential_header.as_deref();
        Upstream::new(
            client,
            &server.url,
            header,
            credential.map(Credential::expose),
        )
    }

    /// The address and the credential of the server with this id, if the snapshot has it:
    /// to compare with those in use, not to call.
    pub fn mcp_upstream_of(&self, id: &str) -> Option<Upstream> {
        let mut servers = self.snapshot.document.mcp_servers.iter();
        let server = servers.find(|s| s.id == id)?;
        let clients = self.mcp_clients_of(server).ok()?;
        let client = clients.unrouted(MCP_CONNECT_MS, &server.url);
        self.mcp_upstream_with(server, client).ok()
    }

    /// The access policies that forbid the deployment for this request; none when it is
    /// allowed.
    fn forbidden_by(
        &self,
        model: &LogicalModel,
        gate: &Gate<'_>,
        deployment_id: &str,
    ) -> Vec<String> {
        let Some(d) = self.snapshot.deployment(deployment_id) else {
            return Vec::new();
        };
        let Some(p) = self.snapshot.provider(&d.provider_id) else {
            return Vec::new();
        };
        let verdict = self.policies.check(
            gate.who,
            lgw_policy::Target {
                deployment_id: &d.id,
                model: &model.name,
                family: p.family,
                upstream_model: &d.upstream_model,
                local: lgw_config::is_local(p, d),
            },
            &gate.context,
        );
        for e in &verdict.errors {
            tracing::warn!(deployment = %d.id, error = %e, "access policy rule skipped");
        }
        if verdict.allowed {
            Vec::new()
        } else {
            verdict.policy_ids
        }
    }
}

/// The targets not removed yet.
fn open(steps: &mut [Step]) -> impl Iterator<Item = &mut Step> {
    steps.iter_mut().filter(|s| s.removed.is_none())
}

/// What the logical model allows of `n`, before any target.
fn check_choices(
    model: &LogicalModel,
    request: &lgw_canonical::CanonicalRequest,
) -> Result<(), CanonicalError> {
    let n = request.generation.as_ref().and_then(|g| g.n).unwrap_or(1);
    if n <= 1 {
        return Ok(());
    }
    if !model.allow_multiple_choices {
        return Err(no_target(
            format!("Il modello logico {} non consente n > 1", model.name),
            Some("n"),
        ));
    }
    if n > model.max_n.unwrap_or(4) {
        return Err(no_target(
            format!(
                "Il modello logico {} consente al massimo n = {}",
                model.name,
                model.max_n.unwrap_or(4)
            ),
            Some("n"),
        ));
    }
    Ok(())
}

/// Rule 2 of embeddings: one vector space per route. The reference is the upstream model
/// of the first target in route order (lowest `priority`, then highest `weight`): the
/// configuration fixes it, never health, so a vector is always comparable with the ones
/// stored before it. Keeps the targets with that same upstream model, compared by name, in
/// their route order; the routing strategy ranks them afterwards.
///
/// `targets` is never empty: each item is a route target with the `embeddings`
/// capability and the upstream model of its deployment.
fn same_vector_space<'m>(targets: &[(&'m RouteTarget, &str)]) -> Vec<&'m RouteTarget> {
    // `min_by_key` returns the first of equal minima: a tie goes to the route order.
    let Some((_, reference)) = targets
        .iter()
        .min_by_key(|(t, _)| (t.priority, std::cmp::Reverse(t.weight)))
    else {
        return Vec::new();
    };
    targets
        .iter()
        .filter(|(_, model)| model == reference)
        .map(|(t, _)| *t)
        .collect()
}

/// Why the plan leaves a target of the route out: the first stage that removed it, in the
/// order of the plan (docs/spec/inference-api.md#anteprima).
#[derive(Debug, Clone, PartialEq)]
pub enum Removal {
    /// The deployment lacks what the request needs (names of the Admin API
    /// capabilities), or `adapter` when this node cannot call its provider.
    Capability(Vec<&'static str>),
    /// An embedding deployment outside the vector space of the route.
    VectorSpace,
    /// Forbidden by these access policies.
    Policy(Vec<String>),
    /// Not hosted in house (`local`).
    Local,
    /// Not of an allowed family (`families`).
    Families,
    /// It does not speak the client's dialect (`mode=native`).
    Native,
    /// The request would get warnings there (`mode=strict` or `native`); `None` when the
    /// adapter cannot tell before the call.
    Strict(Option<Vec<Warning>>),
    /// Past the first target, with `fallback=?0`.
    Fallback,
    /// Past the attempts the route allows.
    MaxAttempts,
}

impl Removal {
    /// The `reason` of the plan document.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Capability(_) => "capability",
            Self::VectorSpace => "vector_space",
            Self::Policy(_) => "policy",
            Self::Local => "local",
            Self::Families => "families",
            Self::Native => "native",
            Self::Strict(_) => "strict",
            Self::Fallback => "fallback",
            Self::MaxAttempts => "max_attempts",
        }
    }
}

/// A target of the route and what the plan did with it.
#[derive(Debug, Clone)]
pub struct Step {
    /// Position in the route, from 1.
    pub position: usize,
    pub deployment_id: String,
    pub provider_family: ProviderFamily,
    pub local: bool,
    priority: u32,
    weight: u32,
    /// The attempt, from 1, when the target is in the plan.
    pub attempt: Option<usize>,
    pub removed: Option<Removal>,
}

/// The plan of a request and how it came about: the real request takes `targets` or
/// `error`, the dry run shows `steps` (ADR-0054).
pub struct Routed {
    /// The targets to try, in order.
    pub targets: Vec<Target>,
    /// Every target of the route, in route order.
    pub steps: Vec<Step>,
    /// Why the plan has no target.
    pub error: Option<CanonicalError>,
    /// The policies that forbade every target, when they emptied the plan.
    pub denied_by: Vec<String>,
}

impl Routed {
    /// The plan of a request refused before looking at any target.
    pub fn refused(error: CanonicalError) -> Self {
        Self {
            targets: Vec::new(),
            steps: Vec::new(),
            error: Some(error),
            denied_by: Vec::new(),
        }
    }
}

impl Runtime {
    /// The first stage of the constraints that removes this target, or `None` if it stays.
    pub fn removal(
        &self,
        request: RouteRequest<'_>,
        c: &RequestConstraints,
        deployment_id: &str,
    ) -> Option<Removal> {
        let d = self.snapshot.deployment(deployment_id)?;
        let p = self.snapshot.provider(&d.provider_id)?;
        if c.local && !lgw_config::is_local(p, d) {
            return Some(Removal::Local);
        }
        if c.families
            .as_ref()
            .is_some_and(|f| !f.contains(&deployment_family(p.family)))
        {
            return Some(Removal::Families);
        }
        if !c.mode.lossless() {
            return None;
        }
        let Some(t) = self.target(deployment_id) else {
            return Some(Removal::Strict(None));
        };
        let dialect = match request {
            RouteRequest::Chat(r) => r.client.dialect,
            RouteRequest::Embeddings(r) => r.client.dialect,
        };
        if c.mode == ConstraintMode::Native && !t.speaks(dialect) {
            return Some(Removal::Native);
        }
        match t.request_warnings(request) {
            Some(w) if w.is_empty() => None,
            w => Some(Removal::Strict(w)),
        }
    }
}

/// The family of the constraints for a family of the snapshot: the same names.
fn deployment_family(f: ProviderFamily) -> DeploymentFamily {
    match f {
        ProviderFamily::Anthropic => DeploymentFamily::Anthropic,
        ProviderFamily::Openai => DeploymentFamily::Openai,
        ProviderFamily::Xai => DeploymentFamily::Xai,
        ProviderFamily::Google => DeploymentFamily::Google,
        ProviderFamily::OpenaiCompatible => DeploymentFamily::OpenaiCompatible,
        ProviderFamily::Ollama => DeploymentFamily::Ollama,
        ProviderFamily::Vllm => DeploymentFamily::Vllm,
        ProviderFamily::Lmstudio => DeploymentFamily::Lmstudio,
    }
}

/// `400 constraints_unsatisfiable`: how many targets each stage removed, without naming
/// them (the deployment is disclosed only by the organization's choice), and for `strict`
/// the warnings as `code:field`, as the receipt writes them.
fn unsatisfiable(model: &LogicalModel, removed: &[Removal]) -> CanonicalError {
    let count = |stage: fn(&Removal) -> bool| removed.iter().filter(|r| stage(r)).count();
    let mut parts = Vec::new();
    for (name, n) in [
        ("local", count(|r| *r == Removal::Local)),
        ("families", count(|r| *r == Removal::Families)),
        ("native", count(|r| *r == Removal::Native)),
        ("strict", count(|r| matches!(r, Removal::Strict(_)))),
    ] {
        if n > 0 {
            parts.push(format!("{name} ne toglie {n}"));
        }
    }
    let mut warnings = crate::receipt::Warnings::default();
    let mut unknown = false;
    for r in removed {
        match r {
            Removal::Strict(Some(w)) => warnings.extend(w),
            Removal::Strict(None) => unknown = true,
            _ => {}
        }
    }
    let mut message = format!(
        "Nessuna destinazione del modello {} rispetta i vincoli della richiesta: {}",
        model.name,
        parts.join(", ")
    );
    if !warnings.is_empty() {
        let labels: Vec<String> = warnings.labels().collect();
        message.push_str(&format!(" (avvisi: {})", labels.join(", ")));
    }
    if unknown {
        message.push_str(" (traduzione non verificabile prima della chiamata)");
    }
    CanonicalError {
        category: ErrorCategory::InvalidRequest,
        retryable: false,
        retry_after: None,
        message,
        field: Some(crate::constraints::HEADER.into()),
        code: Some(GatewayCode::ConstraintsUnsatisfiable),
        provider: None,
    }
}

/// True if the route moves on to the next target after this error.
pub fn should_fall_back(err: &CanonicalError, fallback_on: &[FallbackOn]) -> bool {
    let kind = match err.category {
        ErrorCategory::Timeout => FallbackOn::Timeout,
        ErrorCategory::RateLimited => FallbackOn::RateLimited,
        ErrorCategory::ProviderOverloaded => FallbackOn::Overloaded,
        // A connection the egress rules or the proxy refused could not be made either.
        ErrorCategory::ProviderError
            if err
                .provider
                .as_ref()
                .and_then(|p| p.code.as_deref())
                .is_some_and(never_connected) =>
        {
            FallbackOn::ConnectError
        }
        ErrorCategory::ProviderError if err.retryable => FallbackOn::ServerError,
        _ => return false,
    };
    fallback_on.contains(&kind)
}

#[cfg(test)]
mod tests {
    use lgw_adapter_common::{CONNECT_ERROR, EGRESS_DENIED, PROXY_REFUSED, PROXY_UNREACHABLE};

    use super::*;

    #[test]
    fn priority_then_weight_unhealthy_last() {
        let c = |id: &str, priority, weight, health| Candidate {
            deployment_id: id.into(),
            priority,
            weight,
            health,
        };
        let req: lgw_canonical::CanonicalRequest = serde_json::from_str(include_str!("../../../spec/fixtures/canonical/0.2/01-text-simple/canonical.request.chat_completions.json")).unwrap();
        let ranked = PriorityStrategy.rank(
            RouteRequest::Chat(&req),
            &[
                c("a", 1, 1, Health::Healthy),
                c("b", 0, 1, Health::Unhealthy),
                c("c", 0, 1, Health::Healthy),
                c("d", 0, 5, Health::Healthy),
            ],
        );
        assert_eq!(ranked, ["d", "c", "a", "b"]);
    }

    fn route_target(id: &str, priority: u32, weight: u32) -> RouteTarget {
        RouteTarget {
            deployment_id: id.into(),
            priority,
            weight,
        }
    }

    fn ids(targets: &[&RouteTarget]) -> Vec<String> {
        targets.iter().map(|t| t.deployment_id.clone()).collect()
    }

    #[test]
    fn the_best_target_fixes_the_vector_space() {
        let (a, b, c, d) = (
            route_target("a", 1, 1),
            route_target("b", 0, 1),
            route_target("c", 0, 5),
            route_target("d", 2, 1),
        );
        // c is first in route order (priority 0, the higher weight): its model wins, even
        // though b has the same priority and a comes first in the list.
        let kept =
            same_vector_space(&[(&a, "nomic"), (&b, "minilm"), (&c, "nomic"), (&d, "nomic")]);
        assert_eq!(ids(&kept), ["a", "c", "d"]);
        // A single target is its own vector space.
        assert_eq!(ids(&same_vector_space(&[(&b, "minilm")])), ["b"]);
    }

    #[test]
    fn a_tie_goes_to_the_first_target_of_the_route() {
        let (a, b) = (route_target("a", 0, 1), route_target("b", 0, 1));
        assert_eq!(ids(&same_vector_space(&[(&a, "m1"), (&b, "m2")])), ["a"]);
        assert_eq!(ids(&same_vector_space(&[(&b, "m2"), (&a, "m1")])), ["b"]);
    }

    #[test]
    fn fallback_follows_the_route() {
        let connect = CanonicalError {
            category: ErrorCategory::ProviderError,
            retryable: true,
            retry_after: None,
            message: String::new(),
            field: None,
            code: None,
            provider: Some(Box::new(ProviderErrorDetail {
                family: None,
                http_status: None,
                code: Some(CONNECT_ERROR.into()),
                body: None,
            })),
        };
        assert!(should_fall_back(&connect, &[FallbackOn::ConnectError]));
        assert!(!should_fall_back(&connect, &[FallbackOn::Timeout]));
        for code in [EGRESS_DENIED, PROXY_UNREACHABLE, PROXY_REFUSED] {
            let mut not_made = connect.clone();
            if let Some(p) = not_made.provider.as_mut() {
                p.code = Some(code.into());
            }
            assert!(should_fall_back(&not_made, &[FallbackOn::ConnectError]));
            assert!(!should_fall_back(&not_made, &[FallbackOn::ServerError]));
        }
        let bad = CanonicalError {
            category: ErrorCategory::InvalidRequest,
            retryable: false,
            provider: None,
            ..connect
        };
        assert!(!should_fall_back(
            &bad,
            &[FallbackOn::ConnectError, FallbackOn::ServerError]
        ));
    }
}
