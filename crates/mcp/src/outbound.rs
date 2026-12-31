//! What the server receives of a call.

use serde_json::{Map, Value, json};

use crate::address::readable;
use crate::answer::{Call, Operation};
use crate::catalog::{Protocol, Server};
use crate::header::{encode, parameter_headers};
use crate::{CLIENT_NAME, META};

/// Headers of the protocol and body of a call. The credential, `User-Agent` and the
/// headers of the content are up to who sends it.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

/// The `params` of a call without `_meta`: only the members the operation knows, so nothing
/// else the client wrote reaches the server.
pub fn call_params(call: &Call) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert(call.operation.key().into(), call.target.clone().into());
    if let Some(arguments) = &call.arguments
        && call.operation != Operation::ReadResource
    {
        params.insert("arguments".into(), arguments.clone().into());
    }
    params
}

/// Every member of `params` that may reach the server: with the answers of the person, when
/// questions to the person are possible.
fn all_params(server: &Server, call: &Call) -> Map<String, Value> {
    let mut params = call_params(call);
    if elicitation(server, call).is_some() {
        for (name, value) in [
            ("inputResponses", &call.input_responses),
            ("requestState", &call.request_state),
        ] {
            if let Some(value) = value {
                params.insert(name.into(), value.clone());
            }
        }
    }
    params
}

/// What the content rules read of a call before it leaves: the address of a resource is
/// decoded, as for the policies.
pub fn params_to_check(server: &Server, call: &Call) -> Map<String, Value> {
    let mut params = all_params(server, call);
    if call.operation == Operation::ReadResource
        && let Some(address) = readable(&call.target)
    {
        params.insert(call.operation.key().into(), address.into());
    }
    params
}

/// The capability declared to the server, when questions to the person are possible.
pub(crate) fn elicitation<'a>(server: &Server, call: &'a Call) -> Option<&'a Value> {
    call.elicitation.as_ref().filter(|_| server.elicitation)
}

fn client_info(version: &str) -> Value {
    json!({"name": CLIENT_NAME, "version": version})
}

/// What every request of the new protocol carries.
fn own_meta(capabilities: Map<String, Value>, version: &str) -> Map<String, Value> {
    let protocol = Protocol::V2026_07_28.as_str();
    let mut meta = Map::new();
    meta.insert(format!("{META}protocolVersion"), protocol.into());
    meta.insert(format!("{META}clientInfo"), client_info(version));
    meta.insert(format!("{META}clientCapabilities"), capabilities.into());
    meta
}

/// A request the gateway makes for itself, such as reading a list, to a server of the new
/// protocol.
pub fn own_request(method: &str, mut params: Map<String, Value>, version: &str) -> Outbound {
    params.insert("_meta".into(), own_meta(Map::new(), version).into());
    let protocol = Protocol::V2026_07_28.as_str();
    Outbound {
        headers: vec![
            ("MCP-Protocol-Version".into(), protocol.into()),
            ("Mcp-Method".into(), method.into()),
        ],
        body: json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
    }
}

/// The first request to a server of the older protocol, which has no header of its own.
pub fn initialize(version: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": Protocol::V2025_11_25.as_str(),
        "capabilities": {},
        "clientInfo": client_info(version),
    }})
}

/// The request for a server of the new protocol. `version` is the version of the gateway.
pub fn outbound(server: &Server, call: &Call, version: &str) -> Outbound {
    let protocol = Protocol::V2026_07_28.as_str();
    let mut params = all_params(server, call);
    let mut capabilities = Map::new();
    if let Some(declared) = elicitation(server, call) {
        capabilities.insert("elicitation".into(), declared.clone());
    }
    let mut meta = own_meta(capabilities, version);
    if call.progress_token.is_some() {
        // The token of the client stays here: the notifications come back with it.
        meta.insert("progressToken".into(), 1.into());
    }
    params.insert("_meta".into(), meta.into());

    let mut headers = vec![
        ("MCP-Protocol-Version".to_string(), protocol.to_string()),
        ("Mcp-Method".into(), call.operation.method().into()),
        ("Mcp-Name".into(), encode(&call.target)),
    ];
    if call.operation == Operation::CallTool
        && let Some(tool) = server.tools.iter().find(|t| t.name == call.item)
    {
        let none = Map::new();
        let arguments = call.arguments.as_ref().unwrap_or(&none);
        // `answer` already refused the arguments that do not fit.
        headers.extend(parameter_headers(&tool.input_schema, arguments).unwrap_or_default());
    }
    Outbound {
        headers,
        body: json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": call.operation.method(),
            "params": params,
        }),
    }
}

/// The request for a server of the older protocol, with an id no other request of the
/// session has. The version and the session go in the headers.
pub fn legacy_request(call: &Call, id: u64) -> Value {
    let mut params = call_params(call);
    if call.progress_token.is_some() {
        params.insert("_meta".into(), json!({"progressToken": id}));
    }
    json!({"jsonrpc": "2.0", "id": id, "method": call.operation.method(), "params": params})
}
