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
pub use outbound::{
    Outbound, call_params, initialize, legacy_request, outbound, own_request, params_to_check,
};
pub use reply::{Delivery, Stop, deliver};

/// Prefix of the `_meta` members reserved by the protocol.
pub const META: &str = "io.modelcontextprotocol/";

/// The bytes of a value written as JSON.
pub fn json_size(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Counting does not fail.
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

/// The name the gateway gives as an MCP client.
pub const CLIENT_NAME: &str = "llm-enterprise-gateway";
