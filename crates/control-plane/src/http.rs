//! HTTP conventions of the Admin API: ETag and If-Match, pagination, response shapes.

use axum::Json;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::error::{ApiError, ApiResult};

pub const CONFIG_VERSION_HEADER: &str = "x-gateway-config-version";

pub fn etag(revision: i64) -> String {
    format!("\"{revision}\"")
}

/// Writes need `If-Match` with the current ETag: missing gives 428, stale gives 412.
pub fn check_if_match(headers: &HeaderMap, revision: i64) -> ApiResult<()> {
    let Some(value) = headers.get(header::IF_MATCH) else {
        return Err(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "if_match_required",
            "Send If-Match with the ETag of the resource as last read.",
        ));
    };
    let current = etag(revision);
    let matches = value
        .to_str()
        .ok()
        .is_some_and(|v| v.split(',').any(|t| t.trim() == current || t.trim() == "*"));
    if matches {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "stale_etag",
            "The resource changed since you read it; read it again.",
        ))
    }
}

/// A resource response with its ETag and, after a write, the configuration version.
pub fn resource(
    status: StatusCode,
    revision: i64,
    config_version: Option<i64>,
    location: Option<String>,
    body: Value,
) -> Response {
    let mut res = (status, Json(body)).into_response();
    let h = res.headers_mut();
    h.insert(
        header::ETAG,
        HeaderValue::from_str(&etag(revision)).expect("digits and quotes"),
    );
    if let Some(v) = config_version {
        h.insert(CONFIG_VERSION_HEADER, HeaderValue::from(v));
    }
    if let Some(l) = location.and_then(|l| HeaderValue::from_str(&l).ok()) {
        h.insert(header::LOCATION, l);
    }
    res
}

pub fn no_content(config_version: Option<i64>) -> Response {
    let mut res = StatusCode::NO_CONTENT.into_response();
    if let Some(v) = config_version {
        res.headers_mut()
            .insert(CONFIG_VERSION_HEADER, HeaderValue::from(v));
    }
    res
}

/// Optional `x-gateway-change-reason`, UTF-8 text: characters that would show something
/// other than what is written are left out.
pub fn change_reason(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("x-gateway-change-reason")?;
    let text = String::from_utf8_lossy(value.as_bytes());
    let reason: String = text
        .chars()
        .filter(|c| !hidden_char(*c))
        .take(500)
        .collect();
    (!reason.is_empty()).then_some(reason)
}

/// A character a name cannot hold: a control character (Unicode category Cc), or a
/// bidirectional control that reorders what follows. Both can make a terminal or a page
/// show something other than what is written (docs/spec/admin-api.md, "Regole di
/// validazione importanti"; the same set as the `pattern` of the names in admin.yaml).
pub fn hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A name, or a display name, shown in the console and printed by `lgw`: without
/// [`hidden_char`]s. The length stays with each resource, as before.
pub fn plain_name(pointer: &str, name: &str) -> ApiResult<()> {
    if name.chars().any(hidden_char) {
        return Err(ApiError::validation(
            pointer,
            "no control characters or bidirectional controls",
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub struct PageParams {
    #[serde(default, deserialize_with = "lenient_i64")]
    pub limit: Option<i64>,
    pub cursor: Option<String>,
}

/// Accepts a number or its decimal string. With `#[serde(flatten)]` (filters that embed
/// `PageParams`) every query value reaches serde as a string, so a plain `i64` field
/// would refuse `?limit=50`.
fn lenient_i64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Int(i64),
        Text(String),
    }
    match Option::<Raw>::deserialize(d)? {
        None => Ok(None),
        Some(Raw::Int(i)) => Ok(Some(i)),
        Some(Raw::Text(t)) => t.parse().map(Some).map_err(serde::de::Error::custom),
    }
}

impl PageParams {
    pub fn limit(&self) -> ApiResult<i64> {
        match self.limit {
            None => Ok(50),
            Some(l @ 1..=200) => Ok(l),
            Some(_) => Err(ApiError::validation(
                "/limit",
                "limit must be between 1 and 200",
            )),
        }
    }

    /// The id after which the page starts.
    pub fn after(&self) -> ApiResult<Option<String>> {
        self.cursor
            .as_deref()
            .map(|c| {
                URL_SAFE_NO_PAD
                    .decode(c)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                    .ok_or_else(|| ApiError::validation("/cursor", "invalid cursor"))
            })
            .transpose()
    }
}

/// `items` were fetched with `LIMIT limit + 1` ordered by id; `ids` are their ids.
pub fn page(mut items: Vec<Value>, ids: Vec<String>, limit: i64) -> Value {
    let limit = usize::try_from(limit).unwrap_or(50);
    let next = if items.len() > limit {
        items.truncate(limit);
        ids.get(limit - 1).map(|id| URL_SAFE_NO_PAD.encode(id))
    } else {
        None
    };
    json!({"data": items, "next_cursor": next})
}

pub fn ts(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).expect("valid timestamp")
}

pub fn ts_opt(t: Option<OffsetDateTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(ts(t)))
}

pub fn parse_ts(pointer: &str, raw: &str) -> ApiResult<OffsetDateTime> {
    OffsetDateTime::parse(raw, &Rfc3339)
        .map_err(|_| ApiError::validation(pointer, "expected an RFC 3339 timestamp"))
}

/// JSON Merge Patch (RFC 7396).
pub fn merge_patch(target: &mut Value, patch: &Value) {
    if let Value::Object(p) = patch {
        if !target.is_object() {
            *target = Value::Object(Default::default());
        }
        let t = target.as_object_mut().expect("just made an object");
        for (k, v) in p {
            if v.is_null() {
                t.remove(k);
            } else {
                merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    } else {
        *target = patch.clone();
    }
}

/// Deserializes a request body into an input type, mapping serde errors to 400.
pub fn parse_body<T: serde::de::DeserializeOwned>(body: Value) -> ApiResult<T> {
    serde_json::from_value(body).map_err(|e| ApiError::validation("", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_refuse_control_characters_and_bidirectional_controls() {
        for name in ["Produzione", "Café — ufficio", "日本", "a b"] {
            assert!(plain_name("/name", name).is_ok(), "{name}");
        }
        for name in [
            "a\nb",
            "tab\t",
            "x\u{1b}[2J",
            "\u{85}",
            "\u{202E}evil",
            "a\u{2066}b",
            "\u{200F}",
        ] {
            let e = plain_name("/name", name).unwrap_err();
            assert_eq!(e.status, 400, "{name:?}");
            assert_eq!(e.code, "validation_failed", "{name:?}");
        }
    }

    #[test]
    fn merge_patch_follows_rfc_7396() {
        let mut t = json!({"a": "b", "c": {"d": "e", "f": "g"}});
        merge_patch(&mut t, &json!({"a": "z", "c": {"f": null}}));
        assert_eq!(t, json!({"a": "z", "c": {"d": "e"}}));
    }

    #[test]
    fn if_match_is_mandatory_and_exact() {
        let mut h = HeaderMap::new();
        assert_eq!(check_if_match(&h, 3).unwrap_err().status, 428);
        h.insert(header::IF_MATCH, HeaderValue::from_static("\"2\""));
        assert_eq!(check_if_match(&h, 3).unwrap_err().status, 412);
        h.insert(header::IF_MATCH, HeaderValue::from_static("\"3\""));
        assert!(check_if_match(&h, 3).is_ok());
    }

    #[test]
    fn a_reason_is_utf8_text() {
        let reason = |v: &[u8]| {
            let mut h = HeaderMap::new();
            h.insert(
                "x-gateway-change-reason",
                HeaderValue::from_bytes(v).unwrap(),
            );
            change_reason(&h)
        };
        assert_eq!(
            reason("la rotta era già rotta".as_bytes()).as_deref(),
            Some("la rotta era già rotta")
        );
        assert_eq!(reason("a\u{202E}b".as_bytes()).as_deref(), Some("ab"));
        assert_eq!(reason(b"\xe8 latin1").as_deref(), Some("\u{FFFD} latin1"));
        assert_eq!(
            reason("è".repeat(600).as_bytes()).unwrap().chars().count(),
            500
        );
        assert_eq!(reason(b""), None);
        assert_eq!(change_reason(&HeaderMap::new()), None);
    }

    #[test]
    fn pages_carry_a_cursor_only_when_more_items_exist() {
        let items = vec![json!(1), json!(2), json!(3)];
        let ids = vec!["a".into(), "b".into(), "c".into()];
        let p = page(items.clone(), ids.clone(), 2);
        let cursor = p["next_cursor"].as_str().unwrap().to_string();
        let params = PageParams {
            limit: None,
            cursor: Some(cursor),
        };
        assert_eq!(params.after().unwrap().as_deref(), Some("b"));
        assert!(page(items, ids, 3)["next_cursor"].is_null());
    }

    #[test]
    fn limit_survives_flattened_filters() {
        #[derive(Deserialize)]
        struct Filter {
            #[serde(flatten)]
            page: PageParams,
            status: Option<String>,
        }
        let uri: axum::http::Uri = "/keys?limit=50&status=active".parse().unwrap();
        let q = axum::extract::Query::<Filter>::try_from_uri(&uri).unwrap();
        assert_eq!(q.page.limit().unwrap(), 50);
        assert_eq!(q.status.as_deref(), Some("active"));
        let bad: axum::http::Uri = "/keys?limit=many".parse().unwrap();
        assert!(axum::extract::Query::<Filter>::try_from_uri(&bad).is_err());
    }
}
