//! Request constraints (ADR-0054): where the data of one request may go and how much the
//! gateway may adapt it. The gateway reads them from the `x-gateway-constraints` header;
//! they can only remove destinations from the plan, never add one.

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

/// The constraints of a request, normalized (`RequestConstraints` in the schema).
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestConstraints {
    /// Only destinations hosted in house: the rule of `resource.local` (ADR-0039).
    pub local: bool,
    /// Only destinations of these families, sorted by name and without repetitions.
    /// `None`: any family.
    pub families: Option<Vec<DeploymentFamily>>,
    /// False: only the first destination of the plan, no fallback.
    pub fallback: bool,
    pub mode: ConstraintMode,
}

impl Default for RequestConstraints {
    /// The constraints of a request without the header: none.
    fn default() -> Self {
        Self {
            local: false,
            families: None,
            fallback: true,
            mode: ConstraintMode::Compatible,
        }
    }
}

/// How much the gateway may adapt a request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintMode {
    /// Translate between dialects, drop and approximate, with a warning for each.
    #[default]
    Compatible,
    /// Only destinations the request reaches without a warning.
    Strict,
    /// As `Strict`, and only destinations that speak the client's dialect.
    Native,
}

impl ConstraintMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compatible => "compatible",
            Self::Strict => "strict",
            Self::Native => "native",
        }
    }

    /// True for the modes that refuse any request-side warning.
    pub fn lossless(self) -> bool {
        self != Self::Compatible
    }
}

/// The family of a deployment's provider as configured in the snapshot, finer than
/// [`crate::ProviderFamily`]: the self-hosted servers are told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentFamily {
    Anthropic,
    Openai,
    Xai,
    Google,
    OpenaiCompatible,
    Ollama,
    Vllm,
    Lmstudio,
}

impl DeploymentFamily {
    pub const ALL: [Self; 8] = [
        Self::Anthropic,
        Self::Openai,
        Self::Xai,
        Self::Google,
        Self::OpenaiCompatible,
        Self::Ollama,
        Self::Vllm,
        Self::Lmstudio,
    ];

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

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_serde() {
        for f in DeploymentFamily::ALL {
            assert_eq!(serde_json::to_value(f).unwrap(), f.as_str());
            assert_eq!(DeploymentFamily::from_name(f.as_str()), Some(f));
        }
        for m in [
            ConstraintMode::Compatible,
            ConstraintMode::Strict,
            ConstraintMode::Native,
        ] {
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        }
    }
}
