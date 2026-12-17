//! What Bifrost lists for a provider family, for the control plane to prefill deployments
//! (docs/spec/bifrost.md, rule 10). The HTTP call is the control plane's provider test;
//! the knowledge of Bifrost's API stays here (invariant 2).
//!
//! Only names and token limits are read. Bifrost also lists prices: they stay out, because
//! costs come from our metering and price lists, never from the proxy.

use serde_json::Value;

/// One model Bifrost can reach for a family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedModel {
    /// The name to use as `upstream_model`, without Bifrost's `provider/` prefix.
    pub id: String,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub deprecated: bool,
}

/// Bifrost's name of a provider family. Google is `gemini` (AI Studio, the native API);
/// both names verified on Bifrost v2.9.1 (phase 6.5d).
pub fn bifrost_provider(family: &str) -> Option<&'static str> {
    match family {
        "anthropic" => Some("anthropic"),
        "openai" => Some("openai"),
        "xai" => Some("xai"),
        "google" => Some("gemini"),
        _ => None,
    }
}

/// Path and query of the listing, relative to Bifrost's address.
pub fn list_path(family: &str) -> Option<String> {
    bifrost_provider(family).map(|p| format!("/v1/models?provider={p}"))
}

fn tokens(v: &Value) -> Option<u32> {
    v.as_u64()
        .filter(|n| *n > 0)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// The models of `family` in a listing, sorted by name; `None` if the body is not one.
pub fn parse(family: &str, body: &Value) -> Option<Vec<ListedModel>> {
    let prefix = format!("{}/", bifrost_provider(family)?);
    let mut out: Vec<ListedModel> = body["data"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?.strip_prefix(&prefix)?;
            Some(ListedModel {
                id: id.to_string(),
                context_window: tokens(&m["context_length"]),
                max_output_tokens: tokens(&m["max_output_tokens"]),
                deprecated: m["is_deprecated"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Some(out)
}

/// The headers that carry `key` to Bifrost as a direct key for a provider of `family`
/// (Admin API name), as the adapter sends them (rule 13); `None` for a family that does not
/// go through Bifrost. The model listing gets no `x-bifrost-routing-info-key` back, so
/// nothing tells whether Bifrost used the key: without stored keys it cannot use another.
pub fn direct_key_headers(family: &str, key: &str) -> Option<[(&'static str, String); 2]> {
    use lgw_canonical::ProviderFamily as F;
    let family = match family {
        "anthropic" => F::Anthropic,
        "openai" => F::Openai,
        "xai" => F::Xai,
        "google" => F::Google,
        _ => return None,
    };
    Some(crate::direct_key_headers(family, key))
}

/// The reason of a refusal by Bifrost itself, before any provider (for example
/// `virtual_key_required` when its governance asks for its virtual keys). Bifrost's own
/// errors carry its `extra_fields` and a top-level `type`; errors of a provider passed
/// through keep the provider's shape (`"type": "error"` or none). A family without a
/// key in Bifrost has no `type`, only the text, and a request without a direct key to a
/// Bifrost without stored keys gets `no_key_supports_model`: both are
/// `provider_not_configured`.
pub fn refusal_reason(body: &Value) -> Option<String> {
    body.get("extra_fields").filter(|f| f.is_object())?;
    if let Some(t) = body
        .get("type")
        .and_then(Value::as_str)
        .filter(|t| *t != "error")
    {
        // No key for the family and model: the provider has no credential (rule 13).
        let t = if t == "no_key_supports_model" {
            "provider_not_configured"
        } else {
            t
        };
        return Some(t.to_string());
    }
    let unconfigured = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .is_some_and(|m| m.starts_with("failed to get config for provider"));
    unconfigured.then(|| "provider_not_configured".to_string())
}

/// The provider's own error that Bifrost's unified route wraps as text (`provider API
/// error: {...}`, seen with xAI): its message and code, if the text is JSON.
pub fn wrapped_provider_error(body: &Value) -> Option<(String, Option<String>)> {
    let text = body
        .pointer("/error/message")?
        .as_str()?
        .strip_prefix("provider API error: ")?;
    let inner: Value = serde_json::from_str(text).ok()?;
    let message = inner
        .pointer("/error/message")
        .or_else(|| inner.get("error"))
        .or_else(|| inner.get("message"))
        .and_then(Value::as_str)?
        .to_string();
    let code = inner
        .pointer("/error/type")
        .or_else(|| inner.pointer("/error/code"))
        .or_else(|| inner.get("code"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Some((message, code))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_listing_gives_names_and_token_limits_only() {
        // Shapes seen on Bifrost v2.9.1.
        let body = json!({"data": [
            {"id": "openai/gpt-5.4-nano", "created": 1773450870, "context_length": 272000,
             "max_input_tokens": 272000, "max_output_tokens": 128000,
             "pricing": {"prompt": "0.0000002000", "completion": "0.0000012500"}},
            {"id": "openai/text-embedding-3-small", "context_length": 8191},
            {"id": "openai/gpt-4-0613", "is_deprecated": true},
            {"id": "anthropic/claude-haiku-5-5", "context_length": 1000000}
        ], "extra_fields": {"request_type": "list_models"}});
        let models = parse("openai", &body).unwrap();
        assert_eq!(
            models,
            vec![
                ListedModel {
                    id: "gpt-4-0613".into(),
                    context_window: None,
                    max_output_tokens: None,
                    deprecated: true
                },
                ListedModel {
                    id: "gpt-5.4-nano".into(),
                    context_window: Some(272_000),
                    max_output_tokens: Some(128_000),
                    deprecated: false
                },
                ListedModel {
                    id: "text-embedding-3-small".into(),
                    context_window: Some(8191),
                    max_output_tokens: None,
                    deprecated: false
                },
            ]
        );
        assert_eq!(
            list_path("google").as_deref(),
            Some("/v1/models?provider=gemini")
        );
        assert_eq!(list_path("ollama"), None);
        assert_eq!(parse("openai", &json!({"error": "x"})), None);
    }

    #[test]
    fn bifrost_refusals_are_told_apart_from_provider_errors() {
        let own = json!({"type": "virtual_key_required", "is_bifrost_error": true,
            "extra_fields": {"error_type": "policy_access_denied"}});
        assert_eq!(
            refusal_reason(&own).as_deref(),
            Some("virtual_key_required")
        );
        let passed_through = json!({"type": "error", "error": {"type": "authentication_error"},
            "extra_fields": {}});
        assert_eq!(refusal_reason(&passed_through), None);
        assert_eq!(refusal_reason(&json!({"type": "invalid_request"})), None);
        // Bifrost v2.9.1 without a key for the family (HTTP 400, no `type`).
        let unconfigured = json!({"is_bifrost_error": false, "error": {
            "error": "failed to get config for provider gemini: not found",
            "message": "failed to get config for provider gemini: not found"},
            "extra_fields": {"routing_info": {}, "provider": "gemini"}});
        assert_eq!(
            refusal_reason(&unconfigured).as_deref(),
            Some("provider_not_configured")
        );
        // v2.9.1 without stored keys and without a direct key (HTTP 400).
        let no_key = json!({"type": "no_key_supports_model", "is_bifrost_error": false,
            "status_code": 400, "error": {"type": "no_key_supports_model",
            "message": "no keys found for provider: anthropic and model: claude-x"},
            "extra_fields": {"routing_info": {}, "provider": "anthropic"}});
        assert_eq!(
            refusal_reason(&no_key).as_deref(),
            Some("provider_not_configured")
        );
    }

    #[test]
    fn wrapped_provider_errors_are_unwrapped() {
        // Seen on Bifrost v2.9.1's unified route towards xAI (status kept, 400 here).
        let body = json!({"is_bifrost_error": false, "status_code": 400, "error": {
            "message": "provider API error: {\"error\": {\"message\": \"bad stop\", \"type\": \"invalid_request_error\"}}"},
            "extra_fields": {"provider": "xai"}});
        assert_eq!(
            wrapped_provider_error(&body),
            Some(("bad stop".into(), Some("invalid_request_error".into())))
        );
        // xAI's other shape: the message in `error`, the code beside it.
        let body = json!({"error": {"message": "provider API error: {\"code\": \"Client specified an invalid argument\", \"error\": \"no stop on reasoning models\"}"}});
        assert_eq!(
            wrapped_provider_error(&body),
            Some((
                "no stop on reasoning models".into(),
                Some("Client specified an invalid argument".into())
            ))
        );
        // Gemini's errors come as an object: nothing to unwrap.
        let gemini =
            json!({"error": {"type": "INVALID_ARGUMENT", "code": "400", "message": "bad"}});
        assert_eq!(wrapped_provider_error(&gemini), None);
    }
}
