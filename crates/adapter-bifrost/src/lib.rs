//! `ProviderAdapter` backed by the Bifrost sidecar.
//!
//! Invariant 2: this is the only crate that knows Bifrost exists. Token counts, costs
//! and quotas are never read from Bifrost; they come from our metering.
//!
//! Skeleton only: every call returns `unsupported_feature` until the translation is
//! written and the pass-through checks of phase 4 are done (encrypted reasoning,
//! freeform tools, beta headers).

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
