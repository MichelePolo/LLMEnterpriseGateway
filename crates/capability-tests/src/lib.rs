//! Capability tests (ADR-0056, docs/spec/capability-tests.md), shared by the nodes, which
//! run them, and the control plane, which estimates their cost: the suite compiled in, the
//! canonical request of each probe, the evaluation of what came back, the cost ceiling and
//! the cap. The reference is `spec/tools/capability_tests.py`; the tests of this crate
//! replay its cases (`spec/fixtures/capability-tests/0.1/cases.json`).

mod cost;
mod evaluate;

pub use cost::{Confirmation, UnitPrice, allowed, ceiling, confirmation, estimate};
pub use evaluate::{Observation, Seen, category, evaluate_one, is_feature, worst};

use std::collections::BTreeMap;
use std::sync::OnceLock;

use lgw_canonical::{CanonicalRequest, ClientContext};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The suite compiled into this release. Prompts, schemas and images live here and nowhere
/// else: a test names its probes and colors, never a text (docs/security.md).
const SUITE_JSON: &str = include_str!("../../../spec/fixtures/capability-tests/0.1/suite.json");

/// The schema of the outcome of one probe (`ProbeResult`), which the control plane checks
/// every result against.
pub const RESULT_SCHEMA_JSON: &str =
    include_str!("../../../spec/schemas/capability-tests/0.1/result.schema.json");

/// A probe of the suite, named after the capability it checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeName {
    Tools,
    StreamingTools,
    StructuredOutput,
    Vision,
    Reasoning,
}

impl ProbeName {
    pub const ALL: [ProbeName; 5] = [
        ProbeName::Tools,
        ProbeName::StreamingTools,
        ProbeName::StructuredOutput,
        ProbeName::Vision,
        ProbeName::Reasoning,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ProbeName::Tools => "tools",
            ProbeName::StreamingTools => "streaming_tools",
            ProbeName::StructuredOutput => "structured_output",
            ProbeName::Vision => "vision",
            ProbeName::Reasoning => "reasoning",
        }
    }
}

/// The color of the image of a `vision` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    Red,
    Green,
    Blue,
    Yellow,
}

impl Color {
    pub const ALL: [Color; 4] = [Color::Red, Color::Green, Color::Blue, Color::Yellow];

    pub fn as_str(self) -> &'static str {
        match self {
            Color::Red => "red",
            Color::Green => "green",
            Color::Blue => "blue",
            Color::Yellow => "yellow",
        }
    }
}

/// The outcome of a probe, worst first: the order in which a probe with several requests
/// takes the worst of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The capability is missing, or the gateway drops it.
    Failed,
    /// The outcome says nothing about the capability.
    Inconclusive,
    /// The capability is there.
    Passed,
}

/// Why a probe ended as it did (docs/spec/capability-tests.md#esiti).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Ok,
    DroppedByAdapter,
    RejectedByProvider,
    NoToolCall,
    ExtraToolCalls,
    WrongTool,
    InvalidArguments,
    WrongValue,
    StreamMismatch,
    InvalidJson,
    SchemaMismatch,
    WrongColor,
    NoReasoning,
    Truncated,
    Refused,
    Credentials,
    ModelNotFound,
    RateLimited,
    Timeout,
    ProviderError,
    ContextExceeded,
    StreamInterrupted,
    BudgetExceeded,
    CostCap,
    SnapshotBehind,
    DeploymentMissing,
    Expired,
    NodeUnavailable,
}

impl Code {
    /// The outcome this code always goes with (`result.schema.json` binds them).
    pub fn outcome(self) -> Outcome {
        use Code::*;
        match self {
            Ok => Outcome::Passed,
            DroppedByAdapter | RejectedByProvider | NoToolCall | ExtraToolCalls | WrongTool
            | InvalidArguments | WrongValue | StreamMismatch | InvalidJson | SchemaMismatch
            | WrongColor | NoReasoning => Outcome::Failed,
            _ => Outcome::Inconclusive,
        }
    }

    /// The verdict of this code.
    pub fn verdict(self) -> Verdict {
        (self.outcome(), self)
    }

    /// A condition of the node (point 1 of the evaluation, and the probes a node never
    /// took): the probe did not reach the provider, so it says nothing of the deployment
    /// and does not replace its observed capability.
    pub fn node_condition(self) -> bool {
        use Code::*;
        matches!(
            self,
            BudgetExceeded
                | CostCap
                | SnapshotBehind
                | DeploymentMissing
                | Expired
                | NodeUnavailable
        )
    }
}

/// Outcome and code of a request or of a probe.
pub type Verdict = (Outcome, Code);

/// The suite of capability tests (`spec/schemas/capability-tests/0.1/suite.schema.json`).
#[derive(Debug, Deserialize)]
pub struct Suite {
    pub suite_version: String,
    pub colors: BTreeMap<Color, ColorImage>,
    pub probes: Vec<Probe>,
}

#[derive(Debug, Deserialize)]
pub struct ColorImage {
    pub rgb: [u8; 3],
    pub png_base64: String,
}

#[derive(Debug, Deserialize)]
pub struct Probe {
    pub name: ProbeName,
    pub capability: String,
    /// The canonical fields of the feature: a `parameter_dropped` warning on one of them
    /// means the gateway drops the capability ([`is_feature`]).
    pub feature_fields: Vec<String>,
    pub requests: Vec<ProbeRequest>,
}

#[derive(Debug, Deserialize)]
pub struct ProbeRequest {
    /// Input tokens the estimate counts for this request.
    pub input_tokens_estimate: u64,
    /// For `vision`: which of the test's colors the image of this request has.
    #[serde(default)]
    pub color_slot: Option<usize>,
    /// Canonical request without `id`, `model` and `client`, and with `"<color>"` where
    /// the image goes.
    pub request: Value,
}

impl Suite {
    /// The suite compiled in.
    pub fn get() -> &'static Suite {
        static SUITE: OnceLock<Suite> = OnceLock::new();
        SUITE.get_or_init(|| {
            serde_json::from_str(SUITE_JSON).expect("the suite compiled in is valid")
        })
    }

    /// `major.minor`: what a node declares with `capability_suite` and a test carries in
    /// `suite_version`.
    pub fn version(&self) -> &str {
        let v = self.suite_version.as_str();
        v.match_indices('.')
            .nth(1)
            .map_or(v, |(second_dot, _)| &v[..second_dot])
    }

    pub fn probe(&self, name: ProbeName) -> &Probe {
        self.probes
            .iter()
            .find(|p| p.name == name)
            .expect("the suite has every probe")
    }
}

impl ProbeRequest {
    /// The output limit of the request, which the estimate counts in full.
    pub fn max_output_tokens(&self) -> u64 {
        self.request["generation"]["max_output_tokens"]
            .as_u64()
            .unwrap_or(0)
    }
}

impl Probe {
    /// The color of the image of request `index`, from the colors of the test.
    pub fn color(&self, index: usize, colors: &[Color]) -> Option<Color> {
        let slot = self.requests.get(index)?.color_slot?;
        colors.get(slot).copied()
    }

    /// The canonical request a node sends for request `index`: the template of the suite
    /// with the image of its color, `model` set to the deployment's `upstream_model` and
    /// the client of the test. `Err` only for a suite that does not follow the canonical
    /// model, which `spec/tools/capability_tests.py` rules out.
    pub fn request(
        &self,
        index: usize,
        colors: &[Color],
        id: String,
        model: String,
        client: ClientContext,
    ) -> Result<CanonicalRequest, serde_json::Error> {
        let mut req = self.requests[index].request.clone();
        if let Some(color) = self.color(index, colors) {
            let png = &Suite::get().colors[&color].png_base64;
            for message in req["messages"].as_array_mut().into_iter().flatten() {
                for block in message["content"].as_array_mut().into_iter().flatten() {
                    if block["type"] == "image" && block["source"]["data"] == "<color>" {
                        block["source"]["data"] = Value::String(png.clone());
                    }
                }
            }
        }
        req["id"] = Value::String(id);
        req["model"] = Value::String(model);
        req["client"] = serde_json::to_value(client)?;
        serde_json::from_value(req)
    }
}

/// The key id of the usage events of a test: `cpt_` and the part of its id after `ctest_`.
/// It matches no key (docs/spec/capability-tests.md#eventi-di-consumo).
pub fn api_key_id(test_id: &str) -> String {
    format!("cpt_{}", test_id.strip_prefix("ctest_").unwrap_or(test_id))
}

/// Whether `id` has the shape of a test id: it goes into a URL path.
pub fn valid_test_id(id: &str) -> bool {
    id.strip_prefix("ctest_").is_some_and(|rest| {
        (8..=40).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}
