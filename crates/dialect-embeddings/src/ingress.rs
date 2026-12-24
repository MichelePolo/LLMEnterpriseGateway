//! The client side: `POST /v1/embeddings` in, vectors out.

use lgw_canonical::{
    CanonicalError, ClientContext, EmbeddingInput, EmbeddingRequest, EmbeddingResponse,
    VectorEncoding,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{encode_vector, invalid};

/// Request fields the gateway understands. `user` is accepted and ignored, as in Chat
/// Completions; anything else is reported as dropped.
const KNOWN: &[&str] = &["model", "input", "encoding_format", "dimensions", "user"];

/// Translates a client request. `client` is filled by the gateway (key, tenant, headers)
/// and its `dialect` should be `embeddings`. Also returns the fields it dropped.
pub fn parse_request(
    body: &Value,
    id: String,
    mut client: ClientContext,
) -> Result<(EmbeddingRequest, Vec<String>), CanonicalError> {
    let obj = body
        .as_object()
        .ok_or_else(|| invalid("body must be a JSON object", "body"))?;
    client.unknown_fields = lgw_canonical::unknown_fields(
        obj.keys()
            .map(String::as_str)
            .filter(|k| !KNOWN.contains(k)),
    );
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| invalid("model is required", "model"))?;
    let encoding = match body.get("encoding_format") {
        None | Some(Value::Null) => None,
        Some(v) => Some(match v.as_str() {
            Some("float") => VectorEncoding::Float,
            Some("base64") => VectorEncoding::Base64,
            _ => {
                return Err(invalid(
                    "encoding_format must be float or base64",
                    "encoding_format",
                ));
            }
        }),
    };
    let dimensions = match body.get("dimensions") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|d| *d >= 1)
                .and_then(|d| u32::try_from(d).ok())
                .ok_or_else(|| invalid("dimensions must be a positive integer", "dimensions"))?,
        ),
    };
    let request = EmbeddingRequest {
        id,
        model: model.to_string(),
        inputs: inputs(body.get("input"))?,
        dimensions,
        encoding,
        client,
        ext: None,
    };
    let dropped = obj
        .keys()
        .filter(|k| !KNOWN.contains(&k.as_str()))
        .cloned()
        .collect();
    Ok((request, dropped))
}

/// `input`: a string, a list of strings, a list of tokens or a list of token lists. OpenAI
/// does not mix them, and neither does the gateway.
fn inputs(input: Option<&Value>) -> Result<Vec<EmbeddingInput>, CanonicalError> {
    const FIELD: &str = "input";
    let items = match input {
        Some(Value::String(s)) => return Ok(vec![EmbeddingInput::Text { text: s.clone() }]),
        Some(Value::Array(items)) => items,
        _ => {
            return Err(invalid(
                "input is required: a string, a list of strings or a list of token lists",
                FIELD,
            ));
        }
    };
    if items.is_empty() {
        return Err(invalid("input must not be empty", FIELD));
    }
    if items.iter().all(Value::is_string) {
        return Ok(items
            .iter()
            .filter_map(Value::as_str)
            .map(|s| EmbeddingInput::Text {
                text: s.to_string(),
            })
            .collect());
    }
    if items.iter().all(Value::is_number) {
        return Ok(vec![EmbeddingInput::Tokens {
            tokens: tokens(items, FIELD)?,
        }]);
    }
    if items.iter().all(Value::is_array) {
        return items
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let list = v.as_array().map(Vec::as_slice).unwrap_or_default();
                Ok(EmbeddingInput::Tokens {
                    tokens: tokens(list, &format!("{FIELD}[{i}]"))?,
                })
            })
            .collect();
    }
    Err(invalid(
        "input must not mix strings, tokens and token lists",
        FIELD,
    ))
}

fn tokens(list: &[Value], field: &str) -> Result<Vec<u32>, CanonicalError> {
    if list.is_empty() {
        return Err(invalid("a token list must not be empty", field));
    }
    list.iter()
        .map(|t| {
            t.as_u64()
                .and_then(|t| u32::try_from(t).ok())
                .ok_or_else(|| invalid("tokens must be non-negative integers", field))
        })
        .collect()
}

#[derive(Serialize)]
struct ListOut<'a, T> {
    object: &'static str,
    data: Vec<T>,
    model: &'a str,
    usage: Value,
}

#[derive(Serialize)]
struct EmbeddingOut<'a> {
    object: &'static str,
    index: u32,
    embedding: VectorOut<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum VectorOut<'a> {
    /// Serialized as float32, so each number is the shortest text that reads back as the
    /// same float32.
    Float(&'a [f32]),
    Base64(String),
}

fn wire_usage(resp: &EmbeddingResponse) -> Value {
    let prompt = resp.usage.input_tokens + resp.usage.cache_read_tokens.unwrap_or(0);
    json!({"prompt_tokens": prompt, "total_tokens": prompt})
}

/// Renders a response in the encoding the client asked for. The body is written straight
/// to bytes: a batch can hold hundreds of thousands of numbers, and building a JSON tree
/// first would also turn every float32 into a longer float64.
pub fn render_response(resp: &EmbeddingResponse, encoding: VectorEncoding) -> Vec<u8> {
    let data = resp
        .embeddings
        .iter()
        .map(|e| EmbeddingOut {
            object: "embedding",
            index: e.index,
            embedding: match encoding {
                VectorEncoding::Float => VectorOut::Float(&e.vector),
                VectorEncoding::Base64 => VectorOut::Base64(encode_vector(&e.vector)),
            },
        })
        .collect();
    let out = ListOut {
        object: "list",
        data,
        model: &resp.model,
        usage: wire_usage(resp),
    };
    // Serializing borrowed strings, numbers and a small Value cannot fail.
    serde_json::to_vec(&out).unwrap_or_default()
}

/// The response as the payload store keeps it (rule 7): every item keeps `index` and
/// carries `dimensions` instead of `embedding`.
pub fn render_without_vectors(resp: &EmbeddingResponse) -> Value {
    let data: Vec<Value> = resp
        .embeddings
        .iter()
        .map(|e| json!({"object": "embedding", "index": e.index, "dimensions": e.vector.len()}))
        .collect();
    json!({"object": "list", "data": data, "model": resp.model, "usage": wire_usage(resp)})
}
