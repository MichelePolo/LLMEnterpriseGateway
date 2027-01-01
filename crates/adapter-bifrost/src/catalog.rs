//! What a provider family lists through Bifrost, for the control plane to prefill
//! deployments (docs/spec/bifrost.md, rule 10): Bifrost's own listing, or the provider's
//! native one through its passthrough when the provider's key goes as a direct key. The
//! HTTP call is the control plane's provider test; the knowledge of Bifrost's API stays
//! here (invariant 2).
//!
//! Only names and token limits are read. Bifrost also lists prices: they stay out, because
//! costs come from our metering and price lists, never from the proxy.

use serde_json::Value;

/// One model Bifrost can reach for a family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedModel {
    /// The name to use as `upstream_model`, without Bifrost's `provider/` prefix or
    /// Google's `models/`.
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

fn tokens(v: &Value) -> Option<u32> {
    v.as_u64()
        .filter(|n| *n > 0)
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// Where and how the control plane lists the models of a family through Bifrost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    path: &'static str,
    headers: &'static [(&'static str, &'static str)],
    shape: Shape,
}

/// The shape of a listing: Bifrost's own (`provider/` prefix and limits from its catalog)
/// or a provider's native one, through its passthrough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Bifrost(&'static str),
    Anthropic,
    OpenAi,
    Gemini,
}

/// The listing of `family`. With the provider's key as a direct key Bifrost v2.9.1 answers
/// an empty listing of its own, so the listing goes through the provider's passthrough;
/// xAI has none and keeps Bifrost's, empty (rule 10). `None` for a family Bifrost does not
/// serve.
pub fn listing(family: &str, direct_key: bool) -> Option<Listing> {
    let own = |provider: &'static str, path| Listing {
        path,
        headers: &[],
        shape: Shape::Bifrost(provider),
    };
    Some(match (family, direct_key) {
        ("anthropic", true) => Listing {
            path: "/anthropic_passthrough/v1/models?limit=1000",
            headers: &[("anthropic-version", "2023-06-01")],
            shape: Shape::Anthropic,
        },
        ("openai", true) => Listing {
            path: "/openai_passthrough/v1/models",
            headers: &[],
            shape: Shape::OpenAi,
        },
        ("google", true) => Listing {
            path: "/genai_passthrough/v1beta/models?pageSize=1000",
            headers: &[],
            shape: Shape::Gemini,
        },
        ("anthropic", _) => own("anthropic", "/v1/models?provider=anthropic"),
        ("openai", _) => own("openai", "/v1/models?provider=openai"),
        ("xai", _) => own("xai", "/v1/models?provider=xai"),
        ("google", _) => own("gemini", "/v1/models?provider=gemini"),
        _ => return None,
    })
}

impl Listing {
    /// Path and query, relative to Bifrost's address.
    pub fn path(&self) -> &'static str {
        self.path
    }

    /// Headers the provider wants on the listing, besides the credential.
    pub fn headers(&self) -> &'static [(&'static str, &'static str)] {
        self.headers
    }

    /// The response header, and its value, by which Bifrost says it used the direct key, as
    /// the adapter requires on inference (rule 13): the passthroughs send it, Bifrost's own
    /// listing does not (`None`).
    pub fn direct_key_check(&self) -> Option<(&'static str, &'static str)> {
        (!matches!(self.shape, Shape::Bifrost(_)))
            .then_some((crate::ROUTING_KEY_HEADER, crate::DIRECT_KEY_USED))
    }

    /// The models in the answer, sorted by name; `None` if the body is not a listing.
    pub fn parse(&self, body: &Value) -> Option<Vec<ListedModel>> {
        let model = |id: &str, context: &Value, output: &Value, deprecated: bool| ListedModel {
            id: id.to_string(),
            context_window: tokens(context),
            max_output_tokens: tokens(output),
            deprecated,
        };
        let items = match self.shape {
            Shape::Gemini => body["models"].as_array()?,
            _ => body["data"].as_array()?,
        };
        let mut out: Vec<ListedModel> = items
            .iter()
            .filter_map(|m| match self.shape {
                Shape::Bifrost(provider) => {
                    let id = m["id"]
                        .as_str()?
                        .strip_prefix(provider)?
                        .strip_prefix('/')?;
                    let deprecated = m["is_deprecated"].as_bool().unwrap_or(false);
                    Some(model(
                        id,
                        &m["context_length"],
                        &m["max_output_tokens"],
                        deprecated,
                    ))
                }
                Shape::Anthropic => {
                    let id = m["id"].as_str()?;
                    Some(model(id, &m["max_input_tokens"], &m["max_tokens"], false))
                }
                Shape::OpenAi => Some(model(m["id"].as_str()?, &Value::Null, &Value::Null, false)),
                Shape::Gemini => {
                    let name = m["name"].as_str()?;
                    let id = name.strip_prefix("models/").unwrap_or(name);
                    Some(model(
                        id,
                        &m["inputTokenLimit"],
                        &m["outputTokenLimit"],
                        false,
                    ))
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Some(out)
    }
}

/// The headers that carry `key` to Bifrost as a direct key for a provider of `family`
/// (Admin API name), as the adapter sends them (rule 13); `None` for a family that does not
/// go through Bifrost. Whether Bifrost used the key shows on the passthrough listings
/// ([`Listing::direct_key_check`]).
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

/// The code of a failure at the outbound proxy, which Bifrost tells only in its words
/// (v2.9.1, seen with a proxy that refuses and with one that is off). `is_bifrost_error` is
/// false as for a provider's answer, so the type is checked first.
pub fn proxy_failure(body: &Value) -> Option<&'static str> {
    let error = body.get("error")?;
    if error.get("type")?.as_str()? != "provider_connection_failed" {
        return None;
    }
    let reason = error.get("error")?.as_str()?;
    if reason.starts_with("proxy refused CONNECT") {
        Some(lgw_adapter_common::PROXY_REFUSED)
    } else if reason.starts_with("dial proxy") {
        Some(lgw_adapter_common::PROXY_UNREACHABLE)
    } else {
        None
    }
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
    fn bifrost_lists_names_and_token_limits_without_a_direct_key() {
        // Shapes seen on Bifrost v2.9.1.
        let body = json!({"data": [
            {"id": "openai/gpt-5.4-nano", "created": 1773450870, "context_length": 272000,
             "max_input_tokens": 272000, "max_output_tokens": 128000,
             "pricing": {"prompt": "0.0000002000", "completion": "0.0000012500"}},
            {"id": "openai/text-embedding-3-small", "context_length": 8191},
            {"id": "openai/gpt-4-0613", "is_deprecated": true},
            {"id": "openaix/other", "context_length": 1},
            {"id": "anthropic/claude-haiku-5-5", "context_length": 1000000}
        ], "extra_fields": {"request_type": "list_models"}});
        let openai = listing("openai", false).unwrap();
        assert_eq!(openai.path(), "/v1/models?provider=openai");
        assert_eq!(openai.direct_key_check(), None);
        assert_eq!(
            openai.parse(&body).unwrap(),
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
            listing("google", false).unwrap().path(),
            "/v1/models?provider=gemini"
        );
        assert_eq!(listing("ollama", false), None);
        assert_eq!(listing("ollama", true), None);
        assert_eq!(openai.parse(&json!({"error": "x"})), None);
    }

    #[test]
    fn a_direct_key_lists_through_the_passthrough_in_the_native_shape() {
        let model = |id: &str, context, output| ListedModel {
            id: id.into(),
            context_window: context,
            max_output_tokens: output,
            deprecated: false,
        };
        // Anthropic's Models API: limits in max_input_tokens and max_tokens.
        let anthropic = listing("anthropic", true).unwrap();
        assert_eq!(
            anthropic.path(),
            "/anthropic_passthrough/v1/models?limit=1000"
        );
        assert_eq!(anthropic.headers(), &[("anthropic-version", "2023-06-01")]);
        assert_eq!(
            anthropic.direct_key_check(),
            Some(("x-bifrost-routing-info-key", "header-provided"))
        );
        let body = json!({"data": [
            {"id": "claude-sonnet-5-5", "type": "model", "display_name": "Claude Sonnet 5.5",
             "max_input_tokens": 1000000, "max_tokens": 128000, "capabilities": {}},
            {"id": "claude-haiku-5-5", "type": "model"}
        ], "has_more": false});
        assert_eq!(
            anthropic.parse(&body).unwrap(),
            vec![
                model("claude-haiku-5-5", None, None),
                model("claude-sonnet-5-5", Some(1_000_000), Some(128_000)),
            ]
        );
        // OpenAI's listing has names only.
        let openai = listing("openai", true).unwrap();
        assert_eq!(openai.path(), "/openai_passthrough/v1/models");
        let body = json!({"object": "list", "data": [
            {"id": "gpt-5.4-nano", "object": "model", "created": 1, "owned_by": "system"}
        ]});
        assert_eq!(
            openai.parse(&body).unwrap(),
            vec![model("gpt-5.4-nano", None, None)]
        );
        // Google's listing: `models/` prefix, limits in camelCase.
        let google = listing("google", true).unwrap();
        assert_eq!(
            google.path(),
            "/genai_passthrough/v1beta/models?pageSize=1000"
        );
        let body = json!({"models": [
            {"name": "models/gemini-3.5-flash-lite", "inputTokenLimit": 1048576,
             "outputTokenLimit": 65536, "supportedGenerationMethods": ["generateContent"]}
        ], "nextPageToken": ""});
        assert_eq!(
            google.parse(&body).unwrap(),
            vec![model(
                "gemini-3.5-flash-lite",
                Some(1_048_576),
                Some(65_536)
            )]
        );
        // xAI has no passthrough: Bifrost's own listing, which says nothing about the key.
        let xai = listing("xai", true).unwrap();
        assert_eq!(xai.path(), "/v1/models?provider=xai");
        assert_eq!(xai.direct_key_check(), None);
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
