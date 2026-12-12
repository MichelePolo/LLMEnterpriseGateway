//! `ProviderAdapter` backed by the Bifrost sidecar.
//!
//! Invariant 2: this is the only crate that knows Bifrost exists. Token counts, costs
//! and quotas are never read from Bifrost; they come from our metering.
//!
//! Routing rules (ADR-0018, docs/spec/bifrost.md):
//! - `anthropic` and `openai` families go only to Bifrost's passthrough routes
//!   (`/anthropic_passthrough/...`, `/openai_passthrough/...`): this adapter translates the
//!   canonical model to the provider's native format itself. The integration routes
//!   silently retry without replayed reasoning and drop unknown fields and beta headers.
//! - other remote families use the unified `/v1/chat/completions` route.
//! - local models (Ollama, vLLM, LM Studio) do not go through Bifrost: the native
//!   `openai-compatible` adapter serves them.
//! - response headers from Bifrost and the provider never reach the client (allow-list).
//!
//! Skeleton only: every call returns `unsupported_feature` until the translation is
//! written.

use async_trait::async_trait;
use lgw_canonical::{CanonicalError, CanonicalRequest, CanonicalResponse, ProviderFamily};
use lgw_spi::{AdapterDescriptor, Deployment, EventStream, Health, ProviderAdapter, unsupported};

/// Adapter configuration.
#[derive(Debug, Clone)]
pub struct BifrostConfig {
    /// Local address of the sidecar, e.g. `http://127.0.0.1:8080`.
    pub base_url: String,
}

/// The Bifrost adapter.
#[derive(Debug, Clone)]
pub struct BifrostAdapter {
    config: BifrostConfig,
}

impl BifrostAdapter {
    /// Creates the adapter.
    pub fn new(config: BifrostConfig) -> Self {
        Self { config }
    }

    /// Address of the sidecar.
    pub fn base_url(&self) -> &str {
        &self.config.base_url
    }
}

#[async_trait]
impl ProviderAdapter for BifrostAdapter {
    fn descriptor(&self) -> AdapterDescriptor {
        AdapterDescriptor {
            name: "bifrost".into(),
            families: vec![
                ProviderFamily::Openai,
                ProviderFamily::Anthropic,
                ProviderFamily::Xai,
                ProviderFamily::Google,
                ProviderFamily::OpenaiCompatible,
            ],
            supports_streaming: true,
            supports_embeddings: true,
        }
    }

    async fn complete(
        &self,
        _d: &Deployment,
        _r: CanonicalRequest,
    ) -> Result<CanonicalResponse, CanonicalError> {
        Err(unsupported(
            "bifrost adapter: completion not implemented yet",
        ))
    }

    async fn stream(
        &self,
        _d: &Deployment,
        _r: CanonicalRequest,
    ) -> Result<EventStream, CanonicalError> {
        Err(unsupported(
            "bifrost adapter: streaming not implemented yet",
        ))
    }

    async fn health(&self, _d: &Deployment) -> Health {
        Health::Unhealthy
    }
}
