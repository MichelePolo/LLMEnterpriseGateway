//! The gateway as a client of an MCP server (ADR-0064, docs/spec/mcp.md): the messages over
//! Streamable HTTP ([`transport`]), the calls of a node ([`call`]) and the reading of a
//! catalog ([`read`]), which a node runs for the control plane or the control plane runs
//! itself ([`request`]). What the messages say is in `lgw-mcp`.

pub mod call;
mod handshake;
pub mod read;
pub mod request;
pub mod transport;

pub use call::{Called, Caller};
pub use read::Outcome;
pub use request::ReadRequest;

/// Version of the gateway, as an MCP client says it.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
