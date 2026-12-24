//! The provider side: the gateway asks an OpenAI-compatible server for vectors.

use lgw_canonical::{
    CanonicalError, Embedding, EmbeddingInput, EmbeddingRequest, EmbeddingResponse, ErrorCategory,
    ProviderOrigin, UsageSource,
};
use serde_json::{Value, json};

use crate::{decode_vector, estimated_usage, input_usage};

/// The request body for the server. Vectors are always asked in base64, whatever the
/// client chose: about a third of the bytes, with no loss.
pub fn build_request(req: &EmbeddingRequest, upstream_model: &str) -> Value {
    let input: Vec<Value> = req
        .inputs
        .iter()
        .map(|i| match i {
            EmbeddingInput::Text { text } => json!(text),
            EmbeddingInput::Tokens { tokens } => json!(tokens),
        })
        .collect();
    let mut body = json!({
        "model": upstream_model,
        "input": input,
        "encoding_format": "base64",
    });
    if let Some(d) = req.dimensions {
        body["dimensions"] = json!(d);
    }
    body
}

fn malformed(message: String) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::ProviderError,
        retryable: false,
        retry_after: None,
        message,
        field: None,
        provider: None,
        code: None,
    }
}

fn vector(v: &Value, i: usize) -> Result<Vec<f32>, CanonicalError> {
    match v {
        Value::String(s) => decode_vector(s)
            .ok_or_else(|| malformed(format!("data[{i}].embedding is not base64 of float32"))),
        Value::Array(numbers) => numbers
            .iter()
            .map(|n| n.as_f64().map(|n| n as f32))
            .collect::<Option<Vec<f32>>>()
            .ok_or_else(|| malformed(format!("data[{i}].embedding has a non-number"))),
        _ => Err(malformed(format!("data[{i}].embedding is missing"))),
    }
}

/// Parses the server's response: one vector per input, in base64 or as numbers, put back
/// in input order. `id` is the gateway's response id and `origin` the deployment that
/// answered; the model in the response is the logical one the client asked for.
pub fn parse_response(
    body: &Value,
    req: &EmbeddingRequest,
    id: String,
    origin: ProviderOrigin,
) -> Result<EmbeddingResponse, CanonicalError> {
    let data = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("the response has no data list".into()))?;
    let mut embeddings = data
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let index = match item.get("index") {
                None => i as u32,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| malformed(format!("data[{i}].index is not an index")))?,
            };
            Ok(Embedding {
                index,
                vector: vector(item.get("embedding").unwrap_or(&Value::Null), i)?,
            })
        })
        .collect::<Result<Vec<_>, CanonicalError>>()?;
    embeddings.sort_by_key(|e| e.index);
    let in_order = embeddings
        .iter()
        .enumerate()
        .all(|(i, e)| e.index as usize == i);
    if embeddings.len() != req.inputs.len() || !in_order {
        return Err(malformed(format!(
            "the provider returned {} vectors for {} inputs",
            embeddings.len(),
            req.inputs.len()
        )));
    }
    let usage = body
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .map_or_else(
            || estimated_usage(req),
            |n| input_usage(n, UsageSource::Provider),
        );
    Ok(EmbeddingResponse {
        id,
        model: req.model.clone(),
        deployment: Some(origin),
        embeddings,
        usage,
        warnings: None,
        ext: None,
    })
}
