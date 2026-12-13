//! What a node serves from: the snapshot plus the adapters it needs, and the routing
//! decisions taken on it. Everything here is in memory (invariant 4).

use std::sync::Arc;

use lgw_adapter_bifrost::{BifrostAdapter, BifrostConfig};
use lgw_adapter_common::CONNECT_ERROR;
use lgw_adapter_openai_compatible::OpenAiCompatibleAdapter;
use lgw_canonical::{
    CanonicalError, CanonicalRequest, ErrorCategory, ProviderFamily as CanonicalFamily,
};
use lgw_config::{AdapterKind, FallbackOn, LogicalModel, ProviderFamily, Snapshot};
use lgw_policy::{Engine, EngineError, Principal, RequestContext};
use lgw_spi::{
    Candidate, Deployment, DeploymentHints, Health, ProviderAdapter, RoutingStrategy, Timeouts,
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
}

/// Snapshot and adapters of a node.
pub struct Runtime {
    pub snapshot: Snapshot,
    openai_compatible: Arc<OpenAiCompatibleAdapter>,
    bifrost: Option<Arc<BifrostAdapter>>,
    strategies: Vec<Box<dyn RoutingStrategy>>,
    /// Access policies of the snapshot, compiled once (ADR-0026).
    policies: Engine,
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

    fn rank(&self, _request: &CanonicalRequest, candidates: &[Candidate]) -> Vec<String> {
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
    }
}

impl Runtime {
    /// Fails if a policy of the snapshot does not compile against the schema of this node:
    /// the snapshot is then refused and the node keeps the one in use.
    pub fn new(snapshot: Snapshot) -> Result<Self, EngineError> {
        let policies = Engine::build(&snapshot.document.policies)?;
        let bifrost = snapshot.document.sidecars.bifrost.as_ref().map(|s| {
            Arc::new(BifrostAdapter::new(BifrostConfig {
                base_url: s.base_url.clone(),
            }))
        });
        Ok(Self {
            snapshot,
            openai_compatible: Arc::new(OpenAiCompatibleAdapter::new()),
            bifrost,
            strategies: vec![Box::new(PriorityStrategy)],
            policies,
        })
    }

    fn target(&self, deployment_id: &str) -> Option<Target> {
        let d = self.snapshot.deployment(deployment_id)?;
        let p = self.snapshot.provider(&d.provider_id)?;
        let adapter: Arc<dyn ProviderAdapter> = match p.adapter {
            AdapterKind::OpenaiCompatible => self.openai_compatible.clone(),
            AdapterKind::Bifrost => self.bifrost.clone()?,
        };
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
            },
            provider_family: p.family,
            adapter,
            price: self
                .snapshot
                .price_at(&d.id, time::OffsetDateTime::now_utc())
                .cloned(),
        })
    }

    /// Targets able to serve `request`, best first, at most `route.max_attempts`. The
    /// targets an access policy forbids leave the plan; if none is left, the request gets
    /// a permission error and `denied_by` the ids of the policies that forbade them.
    pub fn plan(
        &self,
        model: &LogicalModel,
        request: &CanonicalRequest,
        gate: &Gate<'_>,
        denied_by: &mut Vec<String>,
    ) -> Result<Vec<Target>, CanonicalError> {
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
        let candidates: Vec<Candidate> = model
            .route
            .targets
            .iter()
            .filter(|t| {
                self.snapshot.deployment(&t.deployment_id).is_some_and(|d| {
                    (n <= 1 || d.capabilities.supports_n) && (!wants_tools || d.capabilities.tools)
                })
            })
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
            })?;
        Ok(strategy
            .rank(request, &candidates)
            .iter()
            .filter_map(|id| self.target(id))
            .take(model.route.max_attempts as usize)
            .collect())
    }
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
            });
        }
        Ok(kept)
    }
}

/// True if the route moves on to the next target after this error.
pub fn should_fall_back(err: &CanonicalError, fallback_on: &[FallbackOn]) -> bool {
    let kind = match err.category {
        ErrorCategory::Timeout => FallbackOn::Timeout,
        ErrorCategory::RateLimited => FallbackOn::RateLimited,
        ErrorCategory::ProviderOverloaded => FallbackOn::Overloaded,
        ErrorCategory::ProviderError
            if err.provider.as_ref().and_then(|p| p.code.as_deref()) == Some(CONNECT_ERROR) =>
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
    use lgw_canonical::ProviderErrorDetail;

    #[test]
    fn priority_then_weight_unhealthy_last() {
        let c = |id: &str, priority, weight, health| Candidate {
            deployment_id: id.into(),
            priority,
            weight,
            health,
        };
        let req: CanonicalRequest = serde_json::from_str(include_str!("../../../spec/fixtures/canonical/0.1/01-text-simple/canonical.request.chat_completions.json")).unwrap();
        let ranked = PriorityStrategy.rank(
            &req,
            &[
                c("a", 1, 1, Health::Healthy),
                c("b", 0, 1, Health::Unhealthy),
                c("c", 0, 1, Health::Healthy),
                c("d", 0, 5, Health::Healthy),
            ],
        );
        assert_eq!(ranked, ["d", "c", "a", "b"]);
    }

    #[test]
    fn fallback_follows_the_route() {
        let connect = CanonicalError {
            category: ErrorCategory::ProviderError,
            retryable: true,
            retry_after: None,
            message: String::new(),
            field: None,
            provider: Some(Box::new(ProviderErrorDetail {
                family: None,
                http_status: None,
                code: Some(CONNECT_ERROR.into()),
                body: None,
            })),
        };
        assert!(should_fall_back(&connect, &[FallbackOn::ConnectError]));
        assert!(!should_fall_back(&connect, &[FallbackOn::Timeout]));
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
