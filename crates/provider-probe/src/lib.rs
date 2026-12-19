//! `lgw-provider-probe`: the connection test of a provider, shared by the control plane and
//! the nodes (ADR-0035). A node runs a test with its own network, DNS and Bifrost; the
//! control plane runs it when no node can. The egress rules it obeys live in `lgw-egress`,
//! re-exported as [`egress`].

pub use lgw_egress as egress;
pub mod probe;
pub mod request;

pub use probe::Runner;
pub use request::ProviderTestRequest;
