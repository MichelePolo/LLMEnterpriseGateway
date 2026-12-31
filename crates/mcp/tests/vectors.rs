//! Replays the vectors of `spec/fixtures/mcp/0.1`, which the reference implementation
//! `spec/tools/mcp.py` answers too.

use std::collections::{BTreeMap, HashMap};

use lgw_mcp::{
    Answer, Call, Element, Kind, Server, Stop, admits, answer, decode, deliver, encode, keep,
    legacy_request, outbound, problem,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The version of the gateway in the vectors.
const VERSION: &str = "0.0.0";

#[derive(Deserialize)]
struct Vectors {
    servers: HashMap<String, Server>,
    definitions: Vec<Definition>,
    addresses: Vec<Addresses>,
    header_values: Vec<HeaderValue>,
    exchanges: Vec<Exchange>,
    outbound: Vec<Sent>,
    replies: Vec<Reply>,
    stops: Vec<Stopped>,
}

#[derive(Deserialize)]
struct Definition {
    name: String,
    kind: Kind,
    definition: Map<String, Value>,
    kept: Option<Map<String, Value>>,
    problem: Value,
}

#[derive(Deserialize)]
struct Addresses {
    template: String,
    admitted: Vec<String>,
    refused: Vec<String>,
}

#[derive(Deserialize)]
struct HeaderValue {
    value: String,
    header: String,
}

#[derive(Deserialize)]
struct Exchange {
    name: String,
    server: String,
    #[serde(default)]
    forbidden: Vec<String>,
    request: Request,
    response: Response,
}

#[derive(Deserialize)]
struct Request {
    method: String,
    headers: HashMap<String, String>,
    body: Option<Value>,
}

#[derive(Deserialize)]
struct Response {
    status: Value,
    body: Option<Value>,
}

#[derive(Deserialize)]
struct Sent {
    name: String,
    server: String,
    body: Value,
    sent: Wanted,
}

#[derive(Deserialize)]
struct Wanted {
    headers: BTreeMap<String, String>,
    body: Value,
}

#[derive(Deserialize)]
struct Reply {
    name: String,
    server: String,
    request: Value,
    reply: Value,
    delivered: Value,
}

#[derive(Deserialize)]
struct Stopped {
    name: String,
    request: Value,
    code: Stop,
    text: String,
    delivered: Value,
}

fn vectors() -> Vectors {
    let text = include_str!("../../../spec/fixtures/mcp/0.1/vectors.json");
    serde_json::from_str(text).expect("valid vectors")
}

fn ask(
    server: &Server,
    forbidden: &[String],
    headers: &HashMap<String, String>,
    body: &[u8],
) -> Answer {
    let headers: HashMap<_, _> = headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    let mut allow = |_: Element<'_>, name: &str| !forbidden.iter().any(|f| f == name);
    answer(
        server,
        &mut allow,
        &|name| headers.get(name).cloned(),
        VERSION,
        body,
    )
}

#[test]
fn the_servers_survive_a_round_trip() {
    let text = include_str!("../../../spec/fixtures/mcp/0.1/vectors.json");
    let raw: Value = serde_json::from_str(text).unwrap();
    for (name, server) in &vectors().servers {
        let mut written = serde_json::to_value(server).unwrap();
        let mut original = raw["servers"][name].clone();
        // A member with its default value may be written or not.
        for value in [&mut written, &mut original] {
            value
                .as_object_mut()
                .unwrap()
                .retain(|_, v| *v != Value::Bool(false) && *v != json!([]));
        }
        assert_eq!(written, original, "{name}");
    }
}

fn through_its_type(kind: Kind, definition: &Value) -> Value {
    fn both<T: DeserializeOwned + Serialize>(v: &Value) -> Value {
        serde_json::to_value(T::deserialize(v).unwrap()).unwrap()
    }
    match kind {
        Kind::Tool => both::<lgw_mcp::Tool>(definition),
        Kind::Resource => both::<lgw_mcp::Resource>(definition),
        Kind::ResourceTemplate => both::<lgw_mcp::ResourceTemplate>(definition),
        Kind::Prompt => both::<lgw_mcp::Prompt>(definition),
    }
}

#[test]
fn definitions() {
    for v in vectors().definitions {
        let kept = keep(v.kind, &v.definition);
        assert_eq!(kept, v.kept.unwrap_or(v.definition), "{}", v.name);
        let kept = Value::Object(kept);
        let got = serde_json::to_value(problem(v.kind, &kept)).unwrap();
        assert_eq!(got, v.problem, "{}", v.name);
        // What can be approved reaches the nodes: it has the types of the snapshot, and
        // nothing is lost on the way.
        if v.problem.is_null() {
            assert_eq!(through_its_type(v.kind, &kept), kept, "{}", v.name);
        }
    }
}

#[test]
fn addresses() {
    for v in vectors().addresses {
        for uri in v.admitted {
            assert!(admits(&v.template, &uri), "{} admits {uri}", v.template);
        }
        for uri in v.refused {
            assert!(!admits(&v.template, &uri), "{} refuses {uri}", v.template);
        }
    }
}

#[test]
fn header_values() {
    for v in vectors().header_values {
        assert_eq!(encode(&v.value), v.header);
        assert_eq!(decode(&v.header), Some(v.value));
    }
}

#[test]
fn exchanges() {
    let vectors = vectors();
    let mut checked = 0;
    for v in &vectors.exchanges {
        let origin = v
            .request
            .headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("origin"));
        // Method and origin belong to the HTTP layer of the node.
        if v.request.method != "POST" || origin {
            continue;
        }
        let body = match &v.request.body {
            Some(Value::String(raw)) => raw.clone().into_bytes(),
            Some(body) => body.to_string().into_bytes(),
            None => Vec::new(),
        };
        let server = &vectors.servers[&v.server];
        let (status, body) = match ask(server, &v.forbidden, &v.request.headers, &body) {
            Answer::Empty(status) => (json!(status), None),
            Answer::Json { status, body } => (json!(status), Some(body)),
            Answer::Unknown { body, .. } => (json!(200), Some(body)),
            Answer::Call(_) => (json!("forward"), None),
        };
        assert_eq!(
            (status, body),
            (v.response.status.clone(), v.response.body.clone()),
            "{}",
            v.name
        );
        checked += 1;
    }
    assert!(checked > 50, "only {checked} exchanges");
}

/// The call of a body, with the headers its client would send.
fn call(server: &Server, body: &Value) -> Box<Call> {
    let params = &body["params"];
    let mut headers = HashMap::new();
    if let Some(version) = params["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str() {
        let name = params["name"].as_str().or(params["uri"].as_str()).unwrap();
        headers.insert("MCP-Protocol-Version".into(), version.into());
        headers.insert("Mcp-Method".into(), body["method"].as_str().unwrap().into());
        headers.insert("Mcp-Name".into(), encode(name));
    }
    match ask(server, &[], &headers, body.to_string().as_bytes()) {
        Answer::Call(call) => call,
        other => panic!("not a call: {other:?}"),
    }
}

#[test]
fn what_the_server_receives() {
    let vectors = vectors();
    for v in &vectors.outbound {
        let server = &vectors.servers[&v.server];
        let sent = outbound(server, &call(server, &v.body), VERSION);
        assert_eq!(sent.body, v.sent.body, "{}", v.name);
        let headers: BTreeMap<_, _> = sent.headers.into_iter().collect();
        assert_eq!(headers, v.sent.headers, "{}", v.name);
    }
}

#[test]
fn a_refusal_says_which_element_was_hidden() {
    let vectors = vectors();
    let server = &vectors.servers["github"];
    let hidden = |forbidden: &str, uri: &str| {
        let body =
            json!({"jsonrpc": "2.0", "id": 1, "method": "resources/read", "params": {"uri": uri}});
        match ask(
            server,
            &[forbidden.into()],
            &HashMap::new(),
            body.to_string().as_bytes(),
        ) {
            Answer::Unknown { hidden, .. } => hidden,
            other => panic!("answered: {other:?}"),
        }
    };
    let fixed = "file:///docs/README.md";
    assert_eq!(hidden(fixed, fixed).as_deref(), Some(fixed));
    let template = Some("file:///docs/{page}");
    assert_eq!(
        hidden("file:///docs/a b", "file:///docs/a%20b").as_deref(),
        template
    );
    assert_eq!(hidden(fixed, "file:///etc/passwd"), None);
}

#[test]
fn what_the_client_receives() {
    let vectors = vectors();
    for v in &vectors.replies {
        let server = &vectors.servers[&v.server];
        let call = call(server, &v.request);
        let reply = match v.reply["result"].as_object() {
            Some(result) => Ok(result.clone()),
            None => {
                let error = &v.reply["error"];
                let message = error["message"].as_str().unwrap().to_string();
                Err((error["code"].as_i64().unwrap(), message))
            }
        };
        let got = match deliver(server, server.protocol.unwrap(), &call, reply) {
            Ok(delivery) => call.delivered(delivery),
            Err(stop) => json!(stop),
        };
        assert_eq!(got, v.delivered, "{}", v.name);
    }
    for v in &vectors.stops {
        let call = call(&vectors.servers["github"], &v.request);
        assert_eq!(call.stopped(v.code, &v.text), v.delivered, "{}", v.name);
    }
}

#[test]
fn an_older_server_gets_the_token_of_the_node() {
    let vectors = vectors();
    let body = |meta: Value| {
        json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": {
            "name": "search_issues", "arguments": {"query": "x"}, "other": 1, "_meta": meta}})
    };
    let server = &vectors.servers["wiki"];
    let sent = |meta| legacy_request(&call(server, &body(meta)), 5);
    let mut params = json!({"name": "search_issues", "arguments": {"query": "x"}});
    let wanted = |params: &Value| json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": params});
    assert_eq!(sent(json!({"traceparent": "x"})), wanted(&params));
    params["_meta"] = json!({"progressToken": 5});
    assert_eq!(sent(json!({"progressToken": "mine"})), wanted(&params));
}

#[test]
fn progress_comes_back_with_the_token_of_the_client() {
    let vectors = vectors();
    let server = &vectors.servers["wiki"];
    let body = |meta: Value| {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "search_issues", "_meta": meta}})
    };
    let progress = |meta: Value, params: Value| {
        call(server, &body(meta)).progress(params.as_object().unwrap())
    };
    let sent = json!({"progressToken": 1, "progress": 0.5, "total": 2, "message": "m", "_meta": {}, "x": 1});
    let mine = json!({"progressToken": "mine"});
    let kept = json!({"progressToken": "mine", "progress": 0.5, "total": 2, "message": "m"});
    let wanted = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": kept});
    assert_eq!(progress(mine.clone(), sent.clone()), Some(wanted));
    assert_eq!(progress(json!({}), sent), None);
    assert_eq!(progress(mine, json!({"progress": "half"})), None);
}
