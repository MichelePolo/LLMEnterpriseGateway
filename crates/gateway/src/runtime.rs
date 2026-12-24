//! What a node serves from: the snapshot plus the adapters it needs, and the routing
//! decisions taken on it. Everything here is in memory (invariant 4), the provider
//! credentials too: the node opens them from the snapshot and never writes them down.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;

use lgw_adapter_bifrost::{BifrostAdapter, BifrostConfig};
use lgw_adapter_common::{CONNECT_ERROR, EGRESS_DENIED};
use lgw_adapter_openai_compatible::OpenAiCompatibleAdapter;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, CanonicalResponse, ConstraintMode, DeploymentFamily, Dialect,
    EmbeddingRequest, EmbeddingResponse, ErrorCategory, GatewayCode, ProviderErrorDetail,
    ProviderFamily as CanonicalFamily, RequestConstraints, Warning,
};
use lgw_config::secrets::NodeKey;
use lgw_config::{AdapterKind, FallbackOn, LogicalModel, ProviderFamily, RouteTarget, Snapshot};
use lgw_egress::{AllowEntry, Rules};
use lgw_policy::{Engine, EngineError, Principal, RequestContext};
use lgw_spi::{
    AdapterDescriptor, Candidate, Credential, Deployment, DeploymentHints, EventStream, Health,
    ProviderAdapter, RawRequest, RawResponse, RouteRequest, RoutingStrategy, Timeouts,
};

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

    /// The warnings born on `request` going to this target, empty when nothing is
    /// translated: a body forwarded unchanged, or embeddings. `None` when the adapter
    /// cannot tell before the call (SPI `request_warnings`).
    pub fn request_warnings(&self, request: RouteRequest<'_>) -> Option<Vec<Warning>> {
        match request {
            RouteRequest::Embeddings(_) => Some(Vec::new()),
            RouteRequest::Chat(r) if self.forwards(r.client.dialect) => Some(Vec::new()),
            RouteRequest::Chat(r) => self.adapter.request_warnings(&self.deployment, r),
        }
    }
}

/// The adapter of the self-hosted providers. With the egress rules of the snapshot there is
/// one per organization, because the rules depend on the organization that owns the
/// provider (ADR-0038); a snapshot without them (before 0.9) gets one for all, unchecked.
enum SelfHosted {
    Unchecked(Arc<OpenAiCompatibleAdapter>),
    PerOrganization(HashMap<String, Arc<OpenAiCompatibleAdapter>>),
}

impl SelfHosted {
    fn new(snapshot: &Snapshot) -> Self {
        let Some(list) = &snapshot.document.installation.egress_allowlist else {
            return Self::Unchecked(Arc::new(OpenAiCompatibleAdapter::new()));
        };
        let allowlist: Arc<[AllowEntry]> = list
            .iter()
            .map(|r| AllowEntry {
                cidr_or_host: r.cidr_or_host.clone(),
                ports: r.ports.clone(),
                organization_ids: r.organization_ids.clone(),
                note: None,
            })
            .collect();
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
    credentials: HashMap<String, Credential>,
}

/// Who sends a request and what the access policies can read about it.
pub struct Gate<'a> {
    pub who: Principal<'a>,
    pub context: RequestContext,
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

/// The provider credentials of `snapshot`, opened with the key of this node. A node that
/// cannot open them still serves the snapshot: the providers that have a credential then
/// answer `provider_not_configured` ([`Unconfigured`]), and the log says why at every
/// snapshot (ADR-0032).
fn credentials(snapshot: &Snapshot, key: Option<&NodeKey>) -> HashMap<String, Credential> {
    let Some(jwe) = &snapshot.document.secrets else {
        return HashMap::new();
    };
    let Some(key) = key else {
        tracing::error!(
            "the snapshot carries provider credentials but this node has no GATEWAY_NODE_TOKEN \
             to open them: providers with a credential answer provider_not_configured"
        );
        return HashMap::new();
    };
    match jwe.open(key) {
        Ok(opened) => {
            tracing::info!(node = %opened.kid, providers = opened.content.providers.len(), "provider credentials opened");
            opened
                .content
                .providers
                .into_iter()
                .map(|(id, s)| (id, Credential::new(s.credential)))
                .collect()
        }
        Err(e) => {
            tracing::error!(error = %e, "cannot open the provider credentials of the snapshot: providers with a credential answer provider_not_configured");
            HashMap::new()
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
                code: Some("provider_not_configured".into()),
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

    fn target(&self, deployment_id: &str) -> Option<Target> {
        let d = self.snapshot.deployment(deployment_id)?;
        let p = self.snapshot.provider(&d.provider_id)?;
        let mut adapter: Arc<dyn ProviderAdapter> = match p.adapter {
            AdapterKind::OpenaiCompatible => {
                self.self_hosted.for_organization(&p.organization_id)?
            }
            AdapterKind::Bifrost => self.bifrost.clone()?,
        };
        let credential = self.credentials.get(&p.id).cloned();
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

    /// Targets able to serve `request`, best first, at most `route.max_attempts`. The
    /// targets an access policy forbids leave the plan; if none is left, the request gets
    /// a permission error and `denied_by` the ids of the policies that forbade them. Then
    /// the request's constraints remove targets (ADR-0054); if none is left, the request
    /// gets `constraints_unsatisfiable`. With `fallback=?0` the plan has one target.
    pub fn plan(
        &self,
        model: &LogicalModel,
        request: RouteRequest<'_>,
        gate: &Gate<'_>,
        denied_by: &mut Vec<String>,
    ) -> Result<Vec<Target>, CanonicalError> {
        let targets = match request {
            RouteRequest::Chat(req) => self.chat_targets(model, req)?,
            RouteRequest::Embeddings(_) => self.embedding_targets(model)?,
        };
        let candidates: Vec<Candidate> = targets
            .into_iter()
            .map(|t| Candidate {
                deployment_id: t.deployment_id.clone(),
                priority: t.priority,
                weight: t.weight,
                health: Health::Healthy,
            })
            .collect();
        let candidates = self.allowed(model, candidates, gate, denied_by)?;
        if candidates.is_empty() {
            return Err(no_target(
                format!(
                    "nessun deployment del modello {} supporta questa richiesta",
                    model.name
                ),
                None,
            ));
        }
        let constraints = match request {
            RouteRequest::Chat(r) => r.client.constraints.as_ref(),
            RouteRequest::Embeddings(r) => r.client.constraints.as_ref(),
        };
        let candidates = match constraints {
            Some(c) => self.constrained(model, request, c, candidates)?,
            None => candidates,
        };
        let attempts = if constraints.is_some_and(|c| !c.fallback) {
            1
        } else {
            model.route.max_attempts as usize
        };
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
        Ok(strategy
            .rank(request, &candidates)
            .iter()
            .filter_map(|id| self.target(id))
            .take(attempts)
            .collect())
    }
}

impl Runtime {
    /// Route targets that can serve a conversation: chat deployments, with `n` and tools
    /// when the request asks for them.
    fn chat_targets<'m>(
        &self,
        model: &'m LogicalModel,
        request: &lgw_canonical::CanonicalRequest,
    ) -> Result<Vec<&'m RouteTarget>, CanonicalError> {
        let n = request.generation.as_ref().and_then(|g| g.n).unwrap_or(1);
        if n > 1 {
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
        }
        let wants_tools = request.tools.as_ref().is_some_and(|t| !t.is_empty());
        Ok(model
            .route
            .targets
            .iter()
            .filter(|t| {
                self.snapshot.deployment(&t.deployment_id).is_some_and(|d| {
                    d.capabilities.chat
                        && (n <= 1 || d.capabilities.supports_n)
                        && (!wants_tools || d.capabilities.tools)
                })
            })
            .collect())
    }

    /// Route targets that can serve an embedding request: deployments with the
    /// `embeddings` capability, then only those in the vector space of the route (rule 2
    /// of `docs/spec/canonical-model.md#embedding`).
    fn embedding_targets<'m>(
        &self,
        model: &'m LogicalModel,
    ) -> Result<Vec<&'m RouteTarget>, CanonicalError> {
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
        if embedding.is_empty() {
            return Err(no_target(
                format!(
                    "Il modello logico {} non ha deployment di embedding",
                    model.name
                ),
                Some("model"),
            ));
        }
        Ok(same_vector_space(&embedding))
    }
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

impl Runtime {
    /// Drops the candidates that an access policy forbids.
    fn allowed(
        &self,
        model: &LogicalModel,
        candidates: Vec<Candidate>,
        gate: &Gate<'_>,
        denied_by: &mut Vec<String>,
    ) -> Result<Vec<Candidate>, CanonicalError> {
        if candidates.is_empty() || !self.policies.applies_to(gate.who.organization_id) {
            return Ok(candidates);
        }
        let mut forbidden = Vec::new();
        let kept: Vec<Candidate> = candidates
            .into_iter()
            .filter(|c| {
                let Some(d) = self.snapshot.deployment(&c.deployment_id) else {
                    return false;
                };
                let Some(p) = self.snapshot.provider(&d.provider_id) else {
                    return false;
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
                forbidden.extend(verdict.policy_ids);
                verdict.allowed
            })
            .collect();
        if kept.is_empty() {
            forbidden.sort();
            forbidden.dedup();
            *denied_by = forbidden;
            return Err(CanonicalError {
                category: ErrorCategory::Permission,
                retryable: false,
                retry_after: None,
                message: format!(
                    "Le policy dell'organizzazione non consentono il modello {} per questa richiesta ({})",
                    model.name,
                    denied_by.join(", ")
                ),
                field: Some("model".into()),
                provider: None,
                code: None,
            });
        }
        Ok(kept)
    }
}

/// Why the constraints of a request remove a target, by stage of the plan
/// (docs/spec/inference-api.md#vincoli-della-richiesta).
#[derive(Debug, Clone, PartialEq)]
pub enum Removal {
    /// Not hosted in house (`local`).
    Local,
    /// Not of an allowed family (`families`).
    Families,
    /// It does not speak the client's dialect (`mode=native`).
    Native,
    /// The request would get warnings there (`mode=strict` or `native`); `None` when the
    /// adapter cannot tell before the call.
    Strict(Option<Vec<Warning>>),
}

impl Runtime {
    /// The candidates that the constraints `c` keep, in their order. If none is left, the
    /// error says how many targets each stage removed and, for `strict`, the warnings.
    fn constrained(
        &self,
        model: &LogicalModel,
        request: RouteRequest<'_>,
        c: &RequestConstraints,
        candidates: Vec<Candidate>,
    ) -> Result<Vec<Candidate>, CanonicalError> {
        let mut removed = Vec::new();
        let kept: Vec<Candidate> = candidates
            .into_iter()
            .filter(|cand| match self.removal(request, c, &cand.deployment_id) {
                Some(r) => {
                    removed.push(r);
                    false
                }
                None => true,
            })
            .collect();
        if kept.is_empty() {
            return Err(unsatisfiable(model, &removed));
        }
        Ok(kept)
    }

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
/// the warnings as `code:field`.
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
    let mut warnings: Vec<String> = Vec::new();
    let mut unknown = false;
    for r in removed {
        match r {
            Removal::Strict(Some(w)) => {
                for label in w.iter().map(Warning::label) {
                    if !warnings.contains(&label) {
                        warnings.push(label);
                    }
                }
            }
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
        message.push_str(&format!(" (avvisi: {})", warnings.join(", ")));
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
        // A connection the egress rules refused is a connection that could not be made.
        ErrorCategory::ProviderError
            if matches!(
                err.provider.as_ref().and_then(|p| p.code.as_deref()),
                Some(CONNECT_ERROR | EGRESS_DENIED)
            ) =>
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
        let mut egress = connect.clone();
        if let Some(p) = egress.provider.as_mut() {
            p.code = Some(EGRESS_DENIED.into());
        }
        assert!(should_fall_back(&egress, &[FallbackOn::ConnectError]));
        assert!(!should_fall_back(&egress, &[FallbackOn::ServerError]));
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
