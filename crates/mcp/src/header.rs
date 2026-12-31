//! Values of `Mcp-Name` and `Mcp-Param-*`, and the arguments mirrored into headers.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};

const OPEN: &str = "=?base64?";
const CLOSE: &str = "?=";
/// Largest integer every peer reads exactly (2^53 - 1).
const SAFE_INTEGER: i64 = (1 << 53) - 1;

fn plain(value: &str) -> bool {
    value.bytes().all(|b| matches!(b, 0x20..=0x7e | b'\t'))
}

fn wrapped(value: &str) -> Option<&str> {
    value.strip_prefix(OPEN)?.strip_suffix(CLOSE)
}

/// Headers of the transport, of the connection and of the protocol, besides those that start
/// with one of [`RESERVED_PREFIXES`]: a credential in one of them would break the call.
const RESERVED: [&str; 12] = [
    "connection",
    "cookie",
    "expect",
    "forwarded",
    "host",
    "keep-alive",
    "last-event-id",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
];
const RESERVED_PREFIXES: [&str; 4] = ["accept", "content-", "mcp-", "proxy-"];

/// Whether the credential of a server may travel in a header of this name.
pub fn may_carry_credential(header: &str) -> bool {
    let name = header.to_ascii_lowercase();
    !RESERVED.contains(&name.as_str()) && !RESERVED_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// The value as a header carries it: as it is, or in Base64 between `=?base64?` and `?=`.
pub fn encode(value: &str) -> String {
    let edges = value.starts_with([' ', '\t']) || value.ends_with([' ', '\t']);
    if plain(value) && !edges && wrapped(value).is_none() {
        value.to_string()
    } else {
        format!("{OPEN}{}{CLOSE}", STANDARD.encode(value))
    }
}

/// The value a header carries, `None` when it is not valid.
pub fn decode(value: &str) -> Option<String> {
    match wrapped(value) {
        Some(inner) => String::from_utf8(STANDARD.decode(inner).ok()?).ok(),
        None => plain(value).then(|| value.to_string()),
    }
}

/// An `x-mcp-header` annotation: where the argument is, the header and the declared type.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Annotation<'a> {
    path: Vec<&'a str>,
    pub header: &'a str,
    kind: &'a str,
}

/// The annotations of a schema, `None` when one breaks the rules of the specification.
pub(crate) fn annotations(schema: &Value) -> Option<Vec<Annotation<'_>>> {
    let mut found = Vec::new();
    walk(schema, &mut Vec::new(), &mut found)?;
    // An annotation anywhere else than along `properties` makes the definition invalid.
    (count(schema) == found.len()).then_some(found)
}

fn count(node: &Value) -> usize {
    match node {
        Value::Object(map) => {
            usize::from(map.contains_key("x-mcp-header")) + map.values().map(count).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(count).sum(),
        _ => 0,
    }
}

fn walk<'a>(
    node: &'a Value,
    path: &mut Vec<&'a str>,
    found: &mut Vec<Annotation<'a>>,
) -> Option<()> {
    let Some(properties) = node.get("properties").and_then(Value::as_object) else {
        return Some(());
    };
    for (name, property) in properties {
        path.push(name);
        if let Some(header) = property.get("x-mcp-header") {
            let header = header.as_str().filter(|h| token(h))?;
            let kind = property.get("type")?.as_str()?;
            if !matches!(kind, "string" | "integer" | "boolean")
                || found.iter().any(|a| a.header.eq_ignore_ascii_case(header))
            {
                return None;
            }
            found.push(Annotation {
                path: path.clone(),
                header,
                kind,
            });
        }
        walk(property, path, found)?;
        path.pop();
    }
    Some(())
}

/// A field name of RFC 9110.
fn token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// The `Mcp-Param-*` headers of a call, encoded. `None` when an argument does not have the
/// type its header declares.
pub fn parameter_headers(
    schema: &Value,
    arguments: &Map<String, Value>,
) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for annotation in annotations(schema).unwrap_or_default() {
        let mut steps = annotation.path.iter();
        let mut value = steps.next().and_then(|name| arguments.get(*name));
        for name in steps {
            value = value.and_then(|v| v.get(name));
        }
        let text = match (value, annotation.kind) {
            (None | Some(Value::Null), _) => continue,
            (Some(Value::String(s)), "string") => s.clone(),
            (Some(Value::Bool(b)), "boolean") => b.to_string(),
            (Some(Value::Number(n)), "integer") => n
                .as_i64()
                .filter(|n| (-SAFE_INTEGER..=SAFE_INTEGER).contains(n))?
                .to_string(),
            _ => return None,
        };
        out.push((format!("Mcp-Param-{}", annotation.header), encode(&text)));
    }
    Some(out)
}
