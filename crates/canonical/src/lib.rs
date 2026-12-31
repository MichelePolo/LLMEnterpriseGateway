//! Canonical model v0.2 of the LLM Enterprise Gateway.
//!
//! These types mirror `spec/schemas/canonical/0.2` (the contract) and
//! `docs/spec/canonical-model.md` (the prose). The JSON Schema stays the source of
//! truth: the tests in `tests/fixtures.rs` validate every fixture against it and check
//! that these types round-trip each fixture without losing or adding a field.
//!
//! Open parts of the model (`ext`, hosted tool payloads, JSON Schemas supplied by
//! clients) are kept as [`serde_json::Value`].

mod constraints;
mod embedding;
mod error;
mod request;
mod response;
mod stream;
mod tool_names;

pub use constraints::*;
pub use embedding::*;
pub use error::*;
pub use request::*;
pub use response::*;
pub use stream::*;
pub use tool_names::*;

/// Version of the canonical model implemented by this crate.
pub const SCHEMA_VERSION: &str = "0.2.3";

/// Free-form extension object (`ext`): vendor fields the canonical model does not name.
pub type Extensions = serde_json::Map<String, serde_json::Value>;
