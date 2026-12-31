//! What the server receives of a call.

use serde_json::{Map, Value, json};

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

/// The capability declared to the server, when questions to the person are possible.
fn elicitation<'a>(server: &Server, call: &'a Call) -> Option<&'a Value> {
    call.elicitation.as_ref().filter(|_| server.elicitation)
}

/// The request for a server of the new protocol. `version` is the version of the gateway.
pub fn outbound(server: &Server, call: &Call, version: &str) -> Outbound {
    let protocol = Protocol::V2026_07_28.as_str();
    let mut params = call_params(call);
    let mut capabilities = Map::new();
    if let Some(declared) = elicitation(server, call) {
        capabilities.insert("elicitation".into(), declared.clone());
        for (name, value) in [
            ("inputResponses", &call.input_responses),
            ("requestState", &call.request_state),
        ] {
            if let Some(value) = value {
                params.insert(name.into(), value.clone());
            }
        }
    }
    let mut meta = Map::new();
    meta.insert(format!("{META}protocolVersion"), protocol.into());
    meta.insert(
        format!("{META}clientInfo"),
        json!({"name": CLIENT_NAME, "version": version}),
    );
    meta.insert(format!("{META}clientCapabilities"), capabilities.into());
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
