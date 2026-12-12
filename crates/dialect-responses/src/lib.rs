//! OpenAI Responses dialect.
//!
//! - Client side ([`ingress`]): requests from Codex CLI and the OpenAI SDKs become
//!   canonical, so that keys, routing, policy and metering work on one model. In faithful
//!   mode (ADR-0008) the original body still goes to OpenAI, through Bifrost's passthrough
//!   route (ADR-0018).
//! - Provider side, read-only ([`observe`]): usage and outcome of a Responses stream or
//!   body, for metering a faithful response.
//!
//! Mappings: `docs/spec/canonical-mappings.md`.

pub mod ingress;
pub mod observe;
