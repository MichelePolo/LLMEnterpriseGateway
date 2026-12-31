//! A registered server and the definitions approved for it, as the snapshot carries them.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::LazyLock;

use crate::address::{Template, has_scheme, readable, well_formed};
use crate::header::annotations;

/// Largest definition that can be approved, as compact JSON.
pub const MAX_DEFINITION: usize = 64 * 1024;
/// Deepest one, itself included. JSON parsers stop at 128 levels: a definition that parses
/// alone could otherwise make the whole snapshot, a few levels deeper, unreadable.
pub const MAX_DEPTH: usize = 64;
/// Most approved elements of a server, and their total size.
pub const MAX_APPROVED: usize = 200;
pub const MAX_APPROVED_BYTES: usize = 512 * 1024;

static ELEMENT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[A-Za-z0-9_.-]{1,128}\z").expect("valid pattern"));
static SERVER_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[a-z0-9](?:[a-z0-9_-]{0,61}[a-z0-9])?\z").expect("valid pattern")
});

/// Whether a name can be the address of a server, `/mcp/{name}`.
pub fn valid_server_name(name: &str) -> bool {
    SERVER_NAME.is_match(name) && !name.contains("__")
}

/// The protocol versions the gateway speaks, newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Protocol {
    #[serde(rename = "2026-07-28")]
    V2026_07_28,
    #[serde(rename = "2025-11-25")]
    V2025_11_25,
    #[serde(rename = "2025-06-18")]
    V2025_06_18,
    #[serde(rename = "2025-03-26")]
    V2025_03_26,
}

impl Protocol {
    pub const ALL: [Self; 4] = [
        Self::V2026_07_28,
        Self::V2025_11_25,
        Self::V2025_06_18,
        Self::V2025_03_26,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::V2026_07_28 => "2026-07-28",
            Self::V2025_11_25 => "2025-11-25",
            Self::V2025_06_18 => "2025-06-18",
            Self::V2025_03_26 => "2025-03-26",
        }
    }

    pub fn parse(version: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == version)
    }

    /// Starts with `initialize` instead of carrying version and capabilities in each request.
    pub fn is_legacy(self) -> bool {
        self != Self::V2026_07_28
    }
}

/// `mcp_servers[]` of the snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub id: String,
    pub organization_id: String,
    pub name: String,
    pub url: String,
    pub on_premises: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_header: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_credential: bool,
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_projects: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub elicitation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Resource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_templates: Vec<ResourceTemplate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<Prompt>,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl Server {
    /// Whether the keys of a project use the server.
    pub fn serves(&self, project_id: &str) -> bool {
        self.all_projects || self.project_ids.iter().any(|p| p == project_id)
    }

    pub fn elements(&self) -> impl Iterator<Item = Element<'_>> {
        let tools = self.tools.iter().map(Element::Tool);
        let resources = self.resources.iter().map(Element::Resource);
        let templates = self.resource_templates.iter().map(Element::Template);
        let prompts = self.prompts.iter().map(Element::Prompt);
        tools.chain(resources).chain(templates).chain(prompts)
    }
}

/// The definitions keep only the members an administrator sees before approving: anything
/// else the server declares, icons and `_meta` included, is dropped when reading them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// What the server says of itself: shown and passed on, never used to decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub uri: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceTemplate {
    pub uri_template: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prompt {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<PromptArgument>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptArgument {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Tool,
    Resource,
    ResourceTemplate,
    Prompt,
}

/// One approved element.
#[derive(Debug, Clone, Copy)]
pub enum Element<'a> {
    Tool(&'a Tool),
    Resource(&'a Resource),
    Template(&'a ResourceTemplate),
    Prompt(&'a Prompt),
}

impl<'a> Element<'a> {
    pub fn kind(self) -> Kind {
        match self {
            Self::Tool(_) => Kind::Tool,
            Self::Resource(_) => Kind::Resource,
            Self::Template(_) => Kind::ResourceTemplate,
            Self::Prompt(_) => Kind::Prompt,
        }
    }

    /// The name of a tool or prompt, the address of a resource, the template of a template.
    pub fn key(self) -> &'a str {
        match self {
            Self::Tool(t) => &t.name,
            Self::Resource(r) => &r.uri,
            Self::Template(t) => &t.uri_template,
            Self::Prompt(p) => &p.name,
        }
    }
}

/// What is kept of a definition a server declares: the members an administrator sees, in
/// their order. An optional one of the wrong type is dropped, like an argument without a
/// name; [`problem`] judges the others. A definition kept without a problem always parses as
/// the type of its kind.
pub fn keep(kind: Kind, declared: &Map<String, Value>) -> Map<String, Value> {
    let members = declared.iter().filter_map(|(name, value)| {
        let kept = match (kind, name.as_str()) {
            (_, "name")
            | (Kind::Tool, "inputSchema")
            | (Kind::Resource, "uri")
            | (Kind::ResourceTemplate, "uriTemplate") => true,
            (_, "title" | "description")
            | (Kind::Resource | Kind::ResourceTemplate, "mimeType") => value.is_string(),
            (Kind::Tool, "outputSchema")
            | (Kind::Tool | Kind::Resource | Kind::ResourceTemplate, "annotations") => {
                value.is_object()
            }
            (Kind::Resource, "size") => value.is_u64(),
            (Kind::Prompt, "arguments") => {
                let arguments = value.as_array()?.iter().filter_map(argument);
                return Some((name.clone(), arguments.collect()));
            }
            _ => false,
        };
        kept.then(|| (name.clone(), value.clone()))
    });
    members.collect()
}

fn argument(declared: &Value) -> Option<Value> {
    let mut kept = declared.as_object()?.clone();
    kept.retain(|name, value| match name.as_str() {
        "name" | "title" | "description" => value.is_string(),
        "required" => value.is_boolean(),
        _ => false,
    });
    kept.contains_key("name").then_some(Value::Object(kept))
}

/// Why a definition cannot be approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    InvalidName,
    InvalidSchema,
    InvalidParameterHeader,
    InvalidUri,
    UnsupportedTemplate,
    TooLarge,
    /// The same key twice in a list: only who reads the whole list can say it.
    Duplicate,
}

/// Whether objects and lists nest more than `levels` deep.
fn deeper_than(levels: usize, value: &Value) -> bool {
    let inside = |v: &Value| deeper_than(levels - 1, v);
    match value {
        Value::Object(members) => levels == 0 || members.values().any(inside),
        Value::Array(items) => levels == 0 || items.iter().any(inside),
        _ => false,
    }
}

/// Why a definition read from a server cannot be approved, `None` when it can.
pub fn problem(kind: Kind, definition: &Value) -> Option<Problem> {
    let text = |name: &str| definition.get(name).and_then(Value::as_str).unwrap_or("");
    if deeper_than(MAX_DEPTH, definition) || definition.to_string().len() > MAX_DEFINITION {
        return Some(Problem::TooLarge);
    }
    match kind {
        Kind::Tool | Kind::Prompt if !ELEMENT_NAME.is_match(text("name")) => {
            Some(Problem::InvalidName)
        }
        Kind::Resource | Kind::ResourceTemplate if !definition["name"].is_string() => {
            Some(Problem::InvalidName)
        }
        Kind::Tool => {
            let schema = definition
                .get("inputSchema")
                .filter(|s| s["type"] == "object");
            match schema.map(annotations) {
                None => Some(Problem::InvalidSchema),
                Some(None) => Some(Problem::InvalidParameterHeader),
                Some(Some(_)) => None,
            }
        }
        Kind::Prompt => None,
        Kind::Resource => {
            let uri = text("uri");
            let valid = well_formed(uri) && readable(uri).is_some() && has_scheme(uri);
            (!valid).then_some(Problem::InvalidUri)
        }
        Kind::ResourceTemplate => {
            let template = text("uriTemplate");
            if !well_formed(template) || readable(template).is_none() {
                Some(Problem::InvalidUri)
            } else if Template::parse(template).is_none() {
                Some(Problem::UnsupportedTemplate)
            } else {
                None
            }
        }
    }
}
