//! OpenAI Responses dialect.
//!
//! - Client side ([`ingress`]): requests from Codex CLI and the OpenAI SDKs become
//!   canonical, so that keys, routing, policy and metering work on one model. In faithful
//!   mode (ADR-0008) the original body still goes to OpenAI, through Bifrost's passthrough
//!   route (ADR-0018).
//! - Provider side ([`egress`]): a canonical request out to OpenAI's Responses, when a
//!   translated request needs it (reasoning with function tools), and its response and
//!   stream back to canonical.
//! - Provider side, read-only ([`observe`]): usage and outcome of a Responses stream or
//!   body, for metering a faithful response; [`watch`]: all its content too, for the content
//!   rules on it.
//! - Client side, on the way back ([`render`]): a canonical response or stream shown to a
//!   Responses client when the deployment does not speak Responses (translated mode).
//!
//! Mappings: `docs/spec/canonical-mappings.md`.

pub mod egress;
pub mod ingress;
pub mod observe;
pub mod render;
pub mod watch;
