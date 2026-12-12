//! Canonical error, the only error shape that crosses the gateway's internals.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_with::skip_serializing_none;

use crate::ProviderFamily;

/// An error in canonical form, translated to the client's dialect at the edge.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalError {
    pub category: ErrorCategory,
    pub retryable: bool,
    /// Seconds to wait before retrying.
    pub retry_after: Option<u64>,
    pub message: String,
    pub field: Option<String>,
    /// Boxed: rarely set, and it keeps `CanonicalError` small on the `Err` path.
    pub provider: Option<Box<ProviderErrorDetail>>,
}

/// Error categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Authentication,
    Permission,
    NotFound,
    InvalidRequest,
    UnsupportedFeature,
    RateLimited,
    QuotaExceeded,
    ContextExceeded,
    ProviderError,
    ProviderOverloaded,
    Timeout,
    ContentFilter,
    Internal,
}

/// What the upstream provider said, for diagnosis.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderErrorDetail {
    pub family: Option<ProviderFamily>,
    pub http_status: Option<u16>,
    pub code: Option<String>,
    pub body: Option<Value>,
}

impl std::fmt::Display for CanonicalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.category, self.message)
    }
}

impl std::error::Error for CanonicalError {}
