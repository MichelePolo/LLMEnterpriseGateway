//! Rules of the MCP gateway (ADR-0064, docs/spec/mcp.md), without any I/O.
//!
//! A registered server is a [`Server`] of the snapshot, with the definitions an
//! administrator approved. The node answers handshakes and lists from it, and [`answer`]
//! says which calls go to the server; [`outbound`] builds what the server receives and
//! [`deliver`] what the client gets of its answer. The control plane uses [`problem`] to say what can be approved. The reference is
//! `spec/tools/mcp.py`: both give the same answer for every vector in
//! `spec/fixtures/mcp/0.1/vectors.json`.

mod address;
mod answer;
mod catalog;
mod header;
mod outbound;
mod reply;

pub use address::{Template, admits};
pub use answer::{Answer, Call, Era, Operation, answer};
pub use catalog::{
    Element, Kind, MAX_APPROVED, MAX_APPROVED_BYTES, MAX_DEFINITION, Problem, Prompt,
    PromptArgument, Protocol, Resource, ResourceTemplate, Server, Tool, keep, problem,
    valid_server_name,
};
pub use header::{decode, encode, may_carry_credential, parameter_headers};
pub use outbound::{Outbound, call_params, initialize, legacy_request, outbound, own_request};
pub use reply::{Delivery, Stop, deliver};

/// Prefix of the `_meta` members reserved by the protocol.
pub const META: &str = "io.modelcontextprotocol/";

/// The name the gateway gives as an MCP client.
pub const CLIENT_NAME: &str = "llm-enterprise-gateway";
