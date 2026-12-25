//! The forwarded fields of Chat Completions (ADR-0058,
//! `docs/spec/inference-api.md#campi-inoltrati`): a fixed list of request fields the
//! canonical model does not represent. Their checked values travel in
//! `CanonicalRequest.ext` under [`EXT_KEY`]; an adapter writes them only toward the
//! destinations that take them, and copies back in `Choice.ext`, under the same key, only
//! the response fields the list declares.
//!
//! A field joins the list only with a release, after a review of cost, data kept by the
//! provider and outbound calls. No setting widens it.

use lgw_canonical::{CanonicalError, CanonicalRequest, Extensions};
use serde_json::{Map, Value};

use crate::invalid;

/// Key of the forwarded fields in `ext`: on the request, on the choices of the response
/// and in the `extension` stream events.
pub const EXT_KEY: &str = "chat_completions";

/// What a destination must have to receive a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The deployment capability `logprobs` (snapshot 0.11).
    Logprobs,
}

/// One row of the list.
#[derive(Debug)]
pub struct Field {
    pub name: &'static str,
    pub capability: Capability,
    /// The field of each response choice that carries what the provider returns for it.
    pub returns: &'static str,
    /// The values accepted, for the error message.
    expected: &'static str,
    valid: fn(&Value) -> bool,
}

fn boolean(v: &Value) -> bool {
    v.is_boolean()
}

fn top_logprobs(v: &Value) -> bool {
    v.as_u64().is_some_and(|n| n <= 20)
}

/// The list.
pub const FIELDS: &[Field] = &[
    Field {
        name: "logprobs",
        capability: Capability::Logprobs,
        returns: "logprobs",
        expected: "a boolean",
        valid: boolean,
    },
    Field {
        name: "top_logprobs",
        capability: Capability::Logprobs,
        returns: "logprobs",
        expected: "an integer from 0 to 20",
        valid: top_logprobs,
    },
];

/// True if `name` is a field of the list.
pub fn is_listed(name: &str) -> bool {
    FIELDS.iter().any(|f| f.name == name)
}

/// True if `name` is a response field the list declares.
pub fn is_returned(name: &str) -> bool {
    FIELDS.iter().any(|f| f.returns == name)
}

/// The fields of the list in a client body, checked as the known fields are, in the shape
/// of `CanonicalRequest.ext`; `None` when there are none. A `null` counts as absent.
pub fn parse(body: &Map<String, Value>) -> Result<Option<Extensions>, CanonicalError> {
    let mut values = Map::new();
    for f in FIELDS {
        match body.get(f.name) {
            None | Some(Value::Null) => {}
            Some(v) if (f.valid)(v) => {
                values.insert(f.name.into(), v.clone());
            }
            Some(_) => {
                return Err(invalid(
                    format!("{} must be {}", f.name, f.expected),
                    f.name,
                ));
            }
        }
    }
    if values.is_empty() {
        return Ok(None);
    }
    let mut ext = Map::new();
    ext.insert(EXT_KEY.into(), Value::Object(values));
    Ok(Some(ext))
}

fn values(request: &CanonicalRequest) -> Option<&Map<String, Value>> {
    request.ext.as_ref()?.get(EXT_KEY)?.as_object()
}

/// The fields of the list `request` carries, in the order of the list.
pub fn requested(request: &CanonicalRequest) -> Vec<&'static str> {
    let Some(values) = values(request) else {
        return Vec::new();
    };
    FIELDS
        .iter()
        .filter(|f| values.contains_key(f.name))
        .map(|f| f.name)
        .collect()
}

/// The fields of `request` a destination receives, with their values: those whose
/// capability `has` grants. A value the list refuses is never written, wherever the
/// request was built.
pub fn forwarded(
    request: &CanonicalRequest,
    has: impl Fn(Capability) -> bool,
) -> Vec<(&'static str, &Value)> {
    let Some(values) = values(request) else {
        return Vec::new();
    };
    FIELDS
        .iter()
        .filter(|f| has(f.capability))
        .filter_map(|f| {
            values
                .get(f.name)
                .filter(|v| (f.valid)(v))
                .map(|v| (f.name, v))
        })
        .collect()
}

/// The response fields to copy back when `names` were forwarded, without repeats.
pub fn returned(names: &[&str]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for f in FIELDS.iter().filter(|f| names.contains(&f.name)) {
        if !out.contains(&f.returns) {
            out.push(f.returns);
        }
    }
    out
}

/// What one choice of a provider response or chunk carries for the fields `returned`, in
/// the shape of `Choice.ext`; `None` when it carries nothing. A `null` is nothing.
pub fn choice_ext(choice: &Value, returned: &[&str]) -> Option<Extensions> {
    let values: Map<String, Value> = returned
        .iter()
        .filter_map(|k| {
            choice
                .get(*k)
                .filter(|v| !v.is_null())
                .map(|v| (k.to_string(), v.clone()))
        })
        .collect();
    if values.is_empty() {
        return None;
    }
    let mut ext = Map::new();
    ext.insert(EXT_KEY.into(), Value::Object(values));
    Some(ext)
}

/// The response fields the list declares in an `ext` of a choice or a stream event, to put
/// back in the client's choice.
pub fn response_fields(ext: &Extensions) -> impl Iterator<Item = (&String, &Value)> {
    ext.get(EXT_KEY)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(k, _)| is_returned(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn values_are_checked_as_for_the_known_fields() {
        let ext = parse(&body(json!({"logprobs": true, "top_logprobs": 20}))).unwrap();
        assert_eq!(
            ext.unwrap()[EXT_KEY],
            json!({"logprobs": true, "top_logprobs": 20})
        );
        assert_eq!(parse(&body(json!({"logprobs": null}))).unwrap(), None);
        for (bad, field) in [
            (json!({"logprobs": "yes"}), "logprobs"),
            (json!({"top_logprobs": 21}), "top_logprobs"),
            (json!({"top_logprobs": -1}), "top_logprobs"),
            (json!({"top_logprobs": 2.5}), "top_logprobs"),
        ] {
            let e = parse(&body(bad)).unwrap_err();
            assert_eq!(e.field.as_deref(), Some(field));
        }
    }

    #[test]
    fn only_the_capability_lets_a_field_through() {
        let mut req: CanonicalRequest = serde_json::from_value(json!({
            "id": "r", "model": "m", "messages": [], "stream": false,
            "client": {"dialect": "chat_completions", "api_key_id": "k"},
        }))
        .unwrap();
        req.ext = parse(&body(json!({"logprobs": true, "top_logprobs": 2}))).unwrap();
        assert_eq!(requested(&req), vec!["logprobs", "top_logprobs"]);
        assert!(forwarded(&req, |_| false).is_empty());
        let names: Vec<&str> = forwarded(&req, |_| true).iter().map(|f| f.0).collect();
        assert_eq!(names, vec!["logprobs", "top_logprobs"]);
        assert_eq!(returned(&names), vec!["logprobs"]);
        // A key outside the list never goes out, whoever built the request.
        req.ext.as_mut().unwrap()[EXT_KEY]["logit_bias"] = json!({});
        assert_eq!(forwarded(&req, |_| true).len(), 2);
    }
}
