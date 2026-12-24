//! OpenAI embeddings dialect (`POST /v1/embeddings`).
//!
//! As for Chat Completions, the same wire format sits on both edges of the gateway:
//! - [`ingress`]: a client asks the gateway for vectors;
//! - [`egress`]: the gateway asks an OpenAI-compatible server for them (OpenAI through
//!   Bifrost, Ollama, vLLM).
//!
//! Inside the gateway vectors are float32 numbers; base64 exists only on the wire.
//! Mappings: `docs/spec/canonical-mappings.md#embedding`; rules:
//! `docs/spec/canonical-model.md#embedding`.

pub mod egress;
pub mod ingress;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use lgw_canonical::{
    CanonicalError, EmbeddingInput, EmbeddingRequest, EmbeddingResponse, ErrorCategory, Usage,
    UsageSource,
};

/// Little-endian float32, base64-encoded: what OpenAI sends with `encoding_format: base64`.
pub fn encode_vector(vector: &[f32]) -> String {
    let bytes: Vec<u8> = vector.iter().flat_map(|x| x.to_le_bytes()).collect();
    STANDARD.encode(bytes)
}

/// The inverse of [`encode_vector`]; `None` when the text is not base64 of whole float32
/// values.
pub fn decode_vector(text: &str) -> Option<Vec<f32>> {
    let bytes = STANDARD.decode(text).ok()?;
    let (values, rest) = bytes.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    Some(values.iter().map(|v| f32::from_le_bytes(*v)).collect())
}

/// Usage with input tokens only, as every embedding response has.
pub fn input_usage(input_tokens: u64, source: UsageSource) -> Usage {
    Usage {
        input_tokens,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cache_write_ttl_seconds: None,
        output_tokens: 0,
        reasoning_tokens: None,
        units: None,
        source,
    }
}

/// Usage when the provider sends none: texts count about four bytes per token, as the
/// metering estimates them; token inputs count exactly.
pub fn estimated_usage(req: &EmbeddingRequest) -> Usage {
    let (bytes, tokens) = req
        .inputs
        .iter()
        .fold((0usize, 0usize), |(b, t), input| match input {
            EmbeddingInput::Text { text } => (b + text.len(), t),
            EmbeddingInput::Tokens { tokens } => (b, t + tokens.len()),
        });
    input_usage(
        bytes.div_ceil(4) as u64 + tokens as u64,
        UsageSource::Estimated,
    )
}

/// With `dimensions`, every returned vector must have that length (rule 3): another
/// length is not retryable, because the same model elsewhere would do the same.
pub fn check_dimensions(
    req: &EmbeddingRequest,
    resp: &EmbeddingResponse,
) -> Result<(), CanonicalError> {
    let Some(asked) = req.dimensions else {
        return Ok(());
    };
    match resp
        .embeddings
        .iter()
        .find(|e| e.vector.len() != asked as usize)
    {
        None => Ok(()),
        Some(e) => Err(CanonicalError {
            category: ErrorCategory::UnsupportedFeature,
            retryable: false,
            retry_after: None,
            message: format!(
                "Il modello ha restituito vettori di {} dimensioni invece delle {asked} chieste",
                e.vector.len()
            ),
            field: Some("dimensions".into()),
            provider: None,
            code: None,
        }),
    }
}

pub(crate) fn invalid(message: impl Into<String>, field: &str) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::InvalidRequest,
        retryable: false,
        retry_after: None,
        message: message.into(),
        field: Some(field.to_string()),
        provider: None,
        code: None,
    }
}
