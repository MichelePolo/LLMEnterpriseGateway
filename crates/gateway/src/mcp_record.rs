//! Events of the calls to MCP servers (schema `spec/schemas/events/0.1/mcp-call.schema.json`,
//! docs/spec/mcp.md, «Che cosa resta scritto»): never arguments, results or addresses read.

use std::time::Instant;

use lgw_config::ApiKey;
use lgw_mcp::{Delivery, Era, Operation, Protocol, Server, Stop};
use lgw_spi::{CloudEvent, Findings};
use serde_json::{Value, json};

use crate::metering::{Metering, envelope};
use crate::pipeline::wire_name;
use crate::runtime::Runtime;

pub const EVENT_TYPE: &str = "lgw.mcp.called";
pub const DATA_SCHEMA: &str = "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/mcp-call.schema.json";

/// How a call ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Success,
    /// The tool says it failed.
    ToolError,
    InputRequired,
    /// The element is not in the approved catalog.
    UnknownItem,
    /// The access policies that forbid the element.
    Policy(Vec<String>),
    Stopped(Stop),
    /// The server answered with an error.
    ServerError,
    ClientAborted,
}

impl Outcome {
    pub fn of(result: Result<&Delivery, Stop>) -> Self {
        match result {
            Ok(Delivery::Complete { tool_error, .. }) => match tool_error {
                true => Self::ToolError,
                false => Self::Success,
            },
            Ok(Delivery::InputRequired(_)) => Self::InputRequired,
            Ok(Delivery::Error { .. }) => Self::ServerError,
            Err(stop) => Self::Stopped(stop),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Success => json!({"status": "success"}),
            Self::ToolError => json!({"status": "tool_error"}),
            Self::InputRequired => json!({"status": "input_required"}),
            Self::ClientAborted => json!({"status": "client_aborted"}),
            Self::UnknownItem => json!({"status": "denied", "code": "unknown_item"}),
            Self::Policy(ids) => json!({"status": "denied", "code": "policy", "policy_ids": ids}),
            Self::Stopped(stop @ (Stop::GuardrailBlocked | Stop::RateLimited)) => {
                json!({"status": "denied", "code": stop})
            }
            Self::Stopped(stop) => json!({"status": "error", "code": stop}),
            Self::ServerError => json!({"status": "error", "code": "server_error"}),
        }
    }
}

/// Everything known about a call to a server the project may use.
#[derive(Debug, Clone)]
pub struct McpRecord {
    pub request_id: String,
    pub config_version: u64,
    pub organization_id: String,
    pub project_id: String,
    pub api_key_id: String,
    /// Id, name, and whether it is on premises.
    pub server: (String, String, bool),
    pub operation: Operation,
    /// Key of the approved element: a name that is not in the catalog can be any text.
    pub item: Option<String>,
    pub client_protocol: Protocol,
    pub server_protocol: Option<Protocol>,
    pub outcome: Outcome,
    pub request_bytes: Option<usize>,
    pub response_bytes: Option<usize>,
    pub guardrails: Findings,
    pub started: Instant,
}

impl McpRecord {
    pub fn to_event(&self, source: &str) -> CloudEvent {
        let (id, name, local) = &self.server;
        let mut data = json!({
            "request_id": self.request_id,
            "config_version": self.config_version,
            "tenant": {
                "organization_id": self.organization_id,
                "project_id": self.project_id,
                "api_key_id": self.api_key_id,
            },
            "server": {"id": id, "name": name, "local": local},
            "operation": self.operation,
            "client_protocol": self.client_protocol,
            "outcome": self.outcome.to_json(),
            "timing": {"duration_ms": self.duration_ms()},
        });
        if let Some(item) = &self.item {
            data["item"] = json!(item);
        }
        if let Some(protocol) = self.server_protocol {
            data["server_protocol"] = json!(protocol);
        }
        if let Some(bytes) = self.request_bytes {
            data["request_bytes"] = json!(bytes);
        }
        if let Some(bytes) = self.response_bytes {
            data["response_bytes"] = json!(bytes);
        }
        if !self.guardrails.is_empty() {
            data["guardrails"] = json!(self.guardrails);
        }
        envelope(source, EVENT_TYPE, DATA_SCHEMA, &self.request_id, data)
    }

    /// Adds what a check found: a rule that matches again, for example in two notifications
    /// of progress, stays one entry.
    pub fn found(&mut self, findings: Findings) {
        let all = &mut self.guardrails;
        for more in findings.matches {
            let same = all
                .matches
                .iter_mut()
                .find(|f| (f.level, &f.rule, f.on) == (more.level, &more.rule, more.on));
            match same {
                Some(finding) => finding.matches += more.matches,
                None => all.matches.push(more),
            }
        }
        all.unread.extend(findings.unread);
        all.unread.sort();
        all.unread.dedup();
    }

    fn duration_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

/// The record of a call in progress, written when it is dropped. Until the call has an
/// outcome that is because the client left.
pub struct Recorder {
    pub record: McpRecord,
    metering: Metering,
}

impl Recorder {
    pub fn new(
        metering: Metering,
        request_id: String,
        runtime: &Runtime,
        key: &ApiKey,
        server: &Server,
        (era, operation): (Era, Operation),
    ) -> Self {
        let record = McpRecord {
            request_id,
            config_version: runtime.snapshot.version(),
            organization_id: key.organization_id.clone(),
            project_id: key.project_id.clone(),
            api_key_id: key.id.clone(),
            server: (server.id.clone(), server.name.clone(), server.on_premises),
            operation,
            item: None,
            client_protocol: era.protocol(),
            server_protocol: None,
            outcome: Outcome::ClientAborted,
            request_bytes: None,
            response_bytes: None,
            guardrails: Findings::default(),
            started: Instant::now(),
        };
        Self { record, metering }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let r = &self.record;
        let outcome = r.outcome.to_json();
        tracing::info!(
            request_id = %r.request_id,
            server = %r.server.1,
            operation = %wire_name(r.operation),
            item = r.item,
            outcome = outcome["status"].as_str(),
            code = outcome["code"].as_str(),
            duration_ms = r.duration_ms(),
            "MCP call"
        );
        self.metering.record_mcp(r);
    }
}

#[cfg(test)]
mod tests {
    use lgw_spi::{Finding, FindingAction, FindingLevel, FindingSide, Unread};

    use super::*;

    #[test]
    fn a_rule_that_matches_again_stays_one_entry() {
        let finding = |rule: &str, on, matches| Finding {
            level: FindingLevel::Key,
            rule: rule.into(),
            action: FindingAction::Flag,
            on,
            matches,
        };
        let mut record = McpRecord {
            request_id: "req_1".into(),
            config_version: 1,
            organization_id: "org_default01".into(),
            project_id: "prj_default01".into(),
            api_key_id: "key_example0001".into(),
            server: ("mcp_github00001".into(), "github".into(), false),
            operation: Operation::CallTool,
            item: None,
            client_protocol: Protocol::V2026_07_28,
            server_protocol: None,
            outcome: Outcome::Success,
            request_bytes: None,
            response_bytes: None,
            guardrails: Findings::default(),
            started: Instant::now(),
        };
        let (request, response) = (FindingSide::Request, FindingSide::Response);
        for (matches, unread) in [
            (vec![finding("iban", request, 1)], vec![]),
            (vec![finding("iban", response, 1)], vec![Unread::Image]),
            (
                vec![finding("iban", response, 2), finding("mail", response, 1)],
                vec![Unread::Document, Unread::Image],
            ),
        ] {
            record.found(Findings { matches, unread });
        }
        assert_eq!(
            record.guardrails.matches,
            [
                finding("iban", request, 1),
                finding("iban", response, 3),
                finding("mail", response, 1)
            ]
        );
        assert_eq!(record.guardrails.unread, [Unread::Document, Unread::Image]);
    }
}
