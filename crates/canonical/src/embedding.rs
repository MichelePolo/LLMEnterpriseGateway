//! Embeddings, added in canonical model 0.2.

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::{ClientContext, Extensions, ProviderOrigin, Usage, Warning};

/// A request for one vector per input, in the order of `inputs`.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingRequest {
    pub id: String,
    /// Logical model asked by the client.
    pub model: String,
    pub inputs: Vec<EmbeddingInput>,
    /// Length of the vectors the client asked for: another length is an error.
    pub dimensions: Option<u32>,
    /// How the client wants the vectors. Inside the gateway they are always numbers.
    pub encoding: Option<VectorEncoding>,
    pub client: ClientContext,
    pub ext: Option<Extensions>,
}

/// One input to embed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EmbeddingInput {
    Text {
        text: String,
    },
    /// Tokens computed by the client: only meaningful with the tokenizer of the target
    /// model, and passed on unchanged.
    Tokens {
        tokens: Vec<u32>,
    },
}

/// How the client wants the vectors on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorEncoding {
    #[default]
    Float,
    /// Little-endian float32, base64-encoded, as OpenAI sends it.
    Base64,
}

/// The vectors, one per input.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingResponse {
    pub id: String,
    /// Logical model asked by the client.
    pub model: String,
    pub deployment: Option<ProviderOrigin>,
    pub embeddings: Vec<Embedding>,
    /// Input tokens only: `output_tokens` is always 0.
    pub usage: Usage,
    pub warnings: Option<Vec<Warning>>,
    pub ext: Option<Extensions>,
}

/// The vector of one input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Embedding {
    /// Position of the input in `inputs`.
    pub index: u32,
    /// float32, as providers produce them.
    pub vector: Vec<f32>,
}
