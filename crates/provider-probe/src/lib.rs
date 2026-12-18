//! `lgw-provider-probe`: the connection test of a provider and the egress rules it obeys,
//! shared by the control plane and the nodes (ADR-0035). A node runs a test with its own
//! network, DNS and Bifrost; the control plane runs it when no node can. The egress rules
//! will also serve the DNS check at every connection of the nodes (roadmap 7.3).

pub mod egress;
pub mod probe;
pub mod request;

pub use probe::Runner;
pub use request::ProviderTestRequest;
