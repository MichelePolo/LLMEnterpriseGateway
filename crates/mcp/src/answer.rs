//! What the node answers to a client without calling the server.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::address::{admits, readable};
use crate::catalog::{Element, Kind, Protocol, Server};
use crate::header::{annotations, decode, parameter_headers};
use crate::{META, json_size};

/// How long a client may keep a list, in milliseconds.
const LIST_TTL_MS: u64 = 60_000;

/// The two families of the protocol, with the version the client speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Era {
    Modern,
    Legacy(Protocol),
}

impl Era {
    pub fn protocol(self) -> Protocol {
        match self {
            Self::Modern => Protocol::V2026_07_28,
            Self::Legacy(version) => version,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    CallTool,
    ReadResource,
    GetPrompt,
}

impl Operation {
    /// The member of `params` with what the client gives.
    fn measured(self) -> &'static str {
        match self {
            Self::ReadResource => "uri",
            _ => "arguments",
        }
    }

    fn of(method: &str) -> Option<Self> {
        match method {
            "tools/call" => Some(Self::CallTool),
            "resources/read" => Some(Self::ReadResource),
            "prompts/get" => Some(Self::GetPrompt),
            _ => None,
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            Self::CallTool => "tools/call",
            Self::ReadResource => "resources/read",
            Self::GetPrompt => "prompts/get",
        }
    }

    /// The member of `params` that names the element.
    pub fn key(self) -> &'static str {
        match self {
            Self::ReadResource => "uri",
            Self::CallTool | Self::GetPrompt => "name",
        }
    }
}

/// A call to an approved element the key may use, ready for guardrails, limits and server.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: Value,
    pub era: Era,
    pub operation: Operation,
    /// Key of the approved element: for a resource read through a template, the template.
    pub item: String,
    /// The name or the address the client wrote.
    pub target: String,
    pub arguments: Option<Map<String, Value>>,
    /// Answers of the person and state of the server, when the call follows a question.
    pub input_responses: Option<Value>,
    pub request_state: Option<Value>,
    /// The `elicitation` capability of the client: only the ways it knows to ask, each empty.
    pub elicitation: Option<Value>,
    pub progress_token: Option<Value>,
}

impl Call {
    /// Bytes of the arguments, or of the address, in JSON.
    pub fn request_bytes(&self) -> Option<usize> {
        match self.operation {
            Operation::ReadResource => Some(json_size(&self.target)),
            _ => self.arguments.as_ref().map(json_size),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// A status without a body.
    Empty(u16),
    Json {
        status: u16,
        body: Value,
    },
    /// The request names an element that does not exist for this key.
    Unknown {
        body: Value,
        era: Era,
        operation: Operation,
        /// Key of the approved element, when there is one and `allow` refused it.
        hidden: Option<String>,
        /// See [`Call::request_bytes`].
        request_bytes: Option<usize>,
    },
    Call(Box<Call>),
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn refuse(status: u16, id: &Value, code: i32, message: &str) -> Answer {
    Answer::Json {
        status,
        body: error(id, code, message),
    }
}

fn mismatch(id: &Value, name: &str) -> Answer {
    let message = format!("Header mismatch: {name} is missing or differs from the body");
    refuse(400, id, -32020, &message)
}

fn success(id: &Value, result: Map<String, Value>) -> Answer {
    Answer::Json {
        status: 200,
        body: json!({"jsonrpc": "2.0", "id": id, "result": result}),
    }
}

/// The answer to the body of a `POST`, or the call to make.
///
/// - `allow` says whether the key may use an element under a name: the one of the element, or
///   the address when a resource is read. Addresses are decoded, so every writing of one gets
///   the same answer. What is refused is neither listed nor callable.
/// - `header` reads a request header by its lowercase name.
/// - `version` is the version of the gateway.
pub fn answer(
    server: &Server,
    allow: &mut dyn FnMut(Element<'_>, &str) -> bool,
    header: &dyn Fn(&str) -> Option<String>,
    version: &str,
    body: &[u8],
) -> Answer {
    let null = Value::Null;
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return refuse(400, &null, -32700, "Parse error");
    };
    let method = message["method"].as_str();
    let (Some(method), true) = (method, message["jsonrpc"] == "2.0") else {
        let text = "Invalid request: one JSON-RPC request or notification per call";
        return refuse(400, &null, -32600, text);
    };
    let Some(id) = message.get("id") else {
        return Answer::Empty(202);
    };
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        let text = "Invalid request: id must be a string or an integer";
        return refuse(400, &null, -32600, text);
    }
    let empty = Map::new();
    let params = match message.get("params") {
        None => &empty,
        Some(Value::Object(params)) => params,
        Some(_) => return refuse(400, id, -32602, "Invalid params"),
    };
    let mut request = Request {
        server,
        allow,
        header,
        version,
        id,
        method,
        params,
        meta: params
            .get("_meta")
            .and_then(Value::as_object)
            .unwrap_or(&empty),
    };
    let declared = header("mcp-protocol-version");
    let modern = declared.as_deref() == Some(Protocol::V2026_07_28.as_str())
        || request.meta(META_VERSION).is_some();
    if modern {
        request.modern(declared.as_deref())
    } else {
        request.legacy(declared.as_deref())
    }
}

/// Longest `progressToken`, in bytes.
const MAX_TOKEN: usize = 256;

const META_VERSION: &str = "protocolVersion";
const META_CAPABILITIES: &str = "clientCapabilities";

struct Request<'a> {
    server: &'a Server,
    allow: &'a mut dyn FnMut(Element<'_>, &str) -> bool,
    header: &'a dyn Fn(&str) -> Option<String>,
    version: &'a str,
    id: &'a Value,
    method: &'a str,
    params: &'a Map<String, Value>,
    meta: &'a Map<String, Value>,
}

impl<'a> Request<'a> {
    fn meta(&self, name: &str) -> Option<&Value> {
        self.meta.get(&format!("{META}{name}"))
    }

    fn modern(&mut self, declared: Option<&str>) -> Answer {
        let id = self.id;
        let version = self.meta(META_VERSION);
        if version.is_none() || version.and_then(Value::as_str) != declared {
            return mismatch(id, "MCP-Protocol-Version");
        }
        if (self.header)("mcp-method").as_deref() != Some(self.method) {
            return mismatch(id, "Mcp-Method");
        }
        let operation = Operation::of(self.method);
        if let Some(operation) = operation {
            let sent = (self.header)("mcp-name").and_then(|v| decode(&v));
            let wanted = self.params.get(operation.key()).and_then(Value::as_str);
            if sent.is_none() || sent.as_deref() != wanted {
                return mismatch(id, "Mcp-Name");
            }
        }
        let newest = Protocol::V2026_07_28.as_str();
        if declared != Some(newest) {
            let mut body = error(id, -32022, "Unsupported protocol version");
            body["error"]["data"] = json!({"supported": [newest], "requested": declared});
            return Answer::Json { status: 400, body };
        }
        if !self.meta(META_CAPABILITIES).is_some_and(Value::is_object) {
            let text = "Invalid params: _meta must declare clientCapabilities";
            return refuse(400, id, -32602, text);
        }
        if let Some(operation) = operation {
            return self.call(Era::Modern, operation);
        }
        let mut result = Map::new();
        result.insert("resultType".into(), "complete".into());
        result.insert("ttlMs".into(), LIST_TTL_MS.into());
        result.insert("cacheScope".into(), "private".into());
        let info = format!("{META}serverInfo");
        result.insert("_meta".into(), json!({info: self.server_info()}));
        if self.method == "server/discover" {
            result.insert("supportedVersions".into(), json!([newest]));
            self.describe(&mut result);
            return success(id, result);
        }
        match self.list(result) {
            Some(answer) => answer,
            None => refuse(404, id, -32601, "Method not found"),
        }
    }

    fn legacy(&mut self, declared: Option<&str>) -> Answer {
        let id = self.id;
        let legacy = |v: &str| Protocol::parse(v).filter(|p| p.is_legacy());
        if self.method == "initialize" {
            let asked = self.params.get("protocolVersion").and_then(Value::as_str);
            let version = asked.and_then(legacy).unwrap_or(Protocol::V2025_11_25);
            let mut result = Map::new();
            result.insert("protocolVersion".into(), version.as_str().into());
            result.insert("serverInfo".into(), self.server_info());
            self.describe(&mut result);
            return success(id, result);
        }
        let version = match declared.map(legacy) {
            None => Protocol::V2025_03_26,
            Some(Some(version)) => version,
            Some(None) => return refuse(400, id, -32600, "Unsupported protocol version"),
        };
        if self.method == "ping" {
            return success(id, Map::new());
        }
        if let Some(operation) = Operation::of(self.method) {
            return self.call(Era::Legacy(version), operation);
        }
        // For these clients a 404 means that the session has expired: the status stays 200.
        match self.list(Map::new()) {
            Some(answer) => answer,
            None => refuse(200, id, -32601, "Method not found"),
        }
    }

    fn server_info(&self) -> Value {
        json!({"name": self.server.name, "version": self.version})
    }

    fn allowed(&mut self, element: Element<'_>, name: &str) -> bool {
        match element.kind() {
            Kind::Tool | Kind::Prompt => (self.allow)(element, name),
            // An address without a single reading is not approved, nor admitted by a template.
            Kind::Resource | Kind::ResourceTemplate => {
                readable(name).is_some_and(|name| (self.allow)(element, &name))
            }
        }
    }

    /// The approved element a call names, when the key may use it. `hidden` receives the key
    /// of the one it may not.
    fn find(
        &mut self,
        operation: Operation,
        target: &str,
        hidden: &mut Option<&'a str>,
    ) -> Option<Element<'a>> {
        let server = self.server;
        // The resources come before the templates: a refused one is not looked for further.
        for element in server.elements() {
            if !answers(element, operation, target) {
                continue;
            }
            let listed = self.allowed(element, element.key());
            if listed && self.allowed(element, target) {
                return Some(element);
            }
            hidden.get_or_insert(element.key());
            // A template the key may not use admits nothing; another one may.
            if listed || element.kind() != Kind::ResourceTemplate {
                return None;
            }
        }
        None
    }

    /// Capabilities and instructions: only what this key can see.
    fn describe(&mut self, result: &mut Map<String, Value>) {
        let mut capabilities = Map::new();
        for element in self.server.elements() {
            let name = match element {
                Element::Tool(_) => "tools",
                Element::Resource(_) | Element::Template(_) => "resources",
                Element::Prompt(_) => "prompts",
            };
            if !capabilities.contains_key(name) && self.allowed(element, element.key()) {
                capabilities.insert(name.into(), json!({}));
            }
        }
        result.insert("capabilities".into(), capabilities.into());
        if let Some(instructions) = &self.server.instructions {
            result.insert("instructions".into(), instructions.clone().into());
        }
    }

    fn visible<'s, T: Serialize>(
        &mut self,
        items: &'s [T],
        element: fn(&'s T) -> Element<'s>,
    ) -> Value {
        let mut out: Vec<&T> = items
            .iter()
            .filter(|i| self.allowed(element(i), element(i).key()))
            .collect();
        out.sort_by_key(|i| element(i).key());
        json!(out)
    }

    /// The answer to a list method, `None` when it is not one.
    fn list(&mut self, mut result: Map<String, Value>) -> Option<Answer> {
        let server = self.server;
        let (name, items) = match self.method {
            "tools/list" => ("tools", self.visible(&server.tools, Element::Tool)),
            "resources/list" => (
                "resources",
                self.visible(&server.resources, Element::Resource),
            ),
            "resources/templates/list" => (
                "resourceTemplates",
                self.visible(&server.resource_templates, Element::Template),
            ),
            "prompts/list" => ("prompts", self.visible(&server.prompts, Element::Prompt)),
            _ => return None,
        };
        if self.params.contains_key("cursor") {
            return Some(refuse(200, self.id, -32602, "Invalid cursor"));
        }
        result.insert(name.into(), items);
        Some(success(self.id, result))
    }

    fn call(&mut self, era: Era, operation: Operation) -> Answer {
        let id = self.id;
        let modern = era == Era::Modern;
        let target = self
            .params
            .get(operation.key())
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mut hidden = None;
        let element = self.find(operation, target, &mut hidden);
        let Some(element) = element else {
            let (kind, code) = match operation {
                Operation::CallTool => ("tool", -32602),
                Operation::ReadResource if !modern => ("resource", -32002),
                Operation::ReadResource => ("resource", -32602),
                Operation::GetPrompt => ("prompt", -32602),
            };
            return Answer::Unknown {
                body: error(id, code, &format!("Unknown {kind}")),
                era,
                operation,
                hidden: hidden.map(str::to_string),
                request_bytes: self.params.get(operation.measured()).map(json_size),
            };
        };
        let bad = if modern { 400 } else { 200 };
        let arguments = match self.params.get("arguments") {
            None | Some(Value::Null) => None,
            Some(Value::Object(arguments)) => Some(arguments.clone()),
            Some(_) => {
                return refuse(
                    bad,
                    id,
                    -32602,
                    "Invalid params: arguments must be an object",
                );
            }
        };
        let progress_token = self.meta.get("progressToken").cloned();
        if !progress_token.as_ref().is_none_or(is_token) {
            let text =
                "Invalid params: progressToken must be an integer or a string of at most 256 bytes";
            return refuse(bad, id, -32602, text);
        }
        if let Element::Tool(tool) = element {
            let none = Map::new();
            let arguments = arguments.as_ref().unwrap_or(&none);
            // Older clients do not send the headers: the node computes them for a server that
            // wants them, so the arguments must fit all the same.
            let Some(wanted) = parameter_headers(&tool.input_schema, arguments) else {
                let text = "Invalid params: an argument does not fit its header";
                return refuse(bad, id, -32602, text);
            };
            if modern {
                for annotation in annotations(&tool.input_schema).unwrap_or_default() {
                    let name = format!("Mcp-Param-{}", annotation.header);
                    let sent = (self.header)(&name.to_ascii_lowercase());
                    let expected = wanted.iter().find(|(n, _)| *n == name);
                    let same = match (&sent, expected) {
                        (None, None) => true,
                        (Some(sent), Some((_, value))) => {
                            decode(sent).is_some_and(|s| Some(s) == decode(value))
                        }
                        _ => false,
                    };
                    if !same {
                        return mismatch(id, &name);
                    }
                }
            }
        }
        let item = element.key().to_string();
        let member = |name: &str| self.params.get(name).filter(|_| modern).cloned();
        Answer::Call(Box::new(Call {
            id: id.clone(),
            era,
            operation,
            item,
            target: target.to_string(),
            arguments,
            input_responses: member("inputResponses"),
            request_state: member("requestState"),
            elicitation: self
                .meta(META_CAPABILITIES)
                .and_then(|c| c.get("elicitation"))
                .and_then(ways_to_ask),
            progress_token,
        }))
    }
}

/// The capability goes to the server, and no content rule reads it: of what the client wrote
/// only the names of the protocol stay.
fn ways_to_ask(declared: &Value) -> Option<Value> {
    let declared = declared.as_object()?;
    let known = ["form", "url"].into_iter();
    let known = known.filter(|way| declared.contains_key(*way));
    Some(Value::Object(
        known.map(|way| (way.into(), json!({}))).collect(),
    ))
}

/// The token comes back in every notification: a long one would cost as many copies as the
/// server likes.
fn is_token(token: &Value) -> bool {
    match token {
        Value::String(token) => token.len() <= MAX_TOKEN,
        token => token.is_i64() || token.is_u64(),
    }
}

/// Whether an element answers a call that names `target`.
fn answers(element: Element<'_>, operation: Operation, target: &str) -> bool {
    match (operation, element) {
        (Operation::CallTool, Element::Tool(t)) => t.name == target,
        (Operation::GetPrompt, Element::Prompt(p)) => p.name == target,
        (Operation::ReadResource, Element::Resource(r)) => r.uri == target,
        (Operation::ReadResource, Element::Template(t)) => admits(&t.uri_template, target),
        _ => false,
    }
}
