//! Provider side, read-only: usage and outcome of a Responses response, for metering a
//! faithful stream or body without translating it.

use lgw_canonical::{CanonicalError, ErrorCategory, StopReason, StreamEvent, Usage, UsageSource};
use serde_json::Value;

/// Canonical usage from a Responses `usage` object. Input read from or written to the
/// cache is reported apart: `input_tokens` is the rest.
pub fn usage(u: Option<&Value>) -> Usage {
    let n = |p: &str| u.and_then(|u| u.pointer(p)).and_then(Value::as_u64);
    let cached = n("/input_tokens_details/cached_tokens");
    let written = n("/input_tokens_details/cache_write_tokens");
    Usage {
        input_tokens: n("/input_tokens")
            .unwrap_or(0)
            .saturating_sub(cached.unwrap_or(0) + written.unwrap_or(0)),
        cache_read_tokens: cached.filter(|c| *c > 0),
        cache_write_tokens: written.filter(|c| *c > 0),
        cache_write_ttl_seconds: None,
        output_tokens: n("/output_tokens").unwrap_or(0),
        reasoning_tokens: n("/output_tokens_details/reasoning_tokens").filter(|r| *r > 0),
        units: None,
        source: UsageSource::Provider,
    }
}

/// Why a response stopped, from its `status`, `incomplete_details` and output items.
pub fn stop_reason(response: &Value) -> StopReason {
    match response.get("status").and_then(Value::as_str) {
        Some("incomplete") => match response
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str)
        {
            Some("content_filter") => StopReason::ContentFilter,
            _ => StopReason::MaxTokens,
        },
        _ => {
            let calls = response
                .get("output")
                .and_then(Value::as_array)
                .is_some_and(|o| {
                    o.iter().any(|i| {
                        matches!(
                            i.get("type").and_then(Value::as_str),
                            Some("function_call" | "custom_tool_call")
                        )
                    })
                });
            if calls {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            }
        }
    }
}

fn provider_error(message: String) -> CanonicalError {
    CanonicalError {
        category: ErrorCategory::ProviderError,
        retryable: false,
        retry_after: None,
        message,
        field: None,
        provider: None,
        code: None,
    }
}

/// Reads a Responses SSE stream on the side: text and tool-input deltas (for the time to
/// first token), then outcome and usage from the final event.
#[derive(Debug, Default)]
pub struct StreamObserver {
    done: bool,
}

impl StreamObserver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// One SSE event's JSON data.
    pub fn on_event(&mut self, ev: &Value) -> Vec<StreamEvent> {
        let delta = || {
            ev.get("delta")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let index = ev.get("output_index").and_then(Value::as_u64).unwrap_or(0) as u32;
        match ev.get("type").and_then(Value::as_str).unwrap_or_default() {
            "response.output_text.delta" => vec![StreamEvent::TextDelta {
                choice: None,
                index,
                text: delta(),
            }],
            "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
                vec![StreamEvent::ToolInputDelta {
                    choice: None,
                    index,
                    raw: delta(),
                }]
            }
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                vec![StreamEvent::ReasoningDelta {
                    choice: None,
                    index,
                    text: delta(),
                }]
            }
            "response.completed" | "response.incomplete" => {
                self.done = true;
                let r = ev.get("response").unwrap_or(&Value::Null);
                vec![
                    StreamEvent::ChoiceEnd {
                        choice: None,
                        stop_reason: stop_reason(r),
                    },
                    StreamEvent::ResponseEnd {
                        usage: usage(r.get("usage")),
                        warnings: None,
                    },
                ]
            }
            "response.failed" => {
                self.done = true;
                let msg = ev
                    .pointer("/response/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("the response failed");
                vec![StreamEvent::Error {
                    error: provider_error(msg.to_string()),
                }]
            }
            "error" => {
                self.done = true;
                let msg = ev
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("provider error");
                vec![StreamEvent::Error {
                    error: provider_error(msg.to_string()),
                }]
            }
            _ => vec![],
        }
    }

    /// The stream ended: an error if no final event came.
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        if self.done {
            return vec![];
        }
        self.done = true;
        vec![StreamEvent::Error {
            error: provider_error("the provider stream ended before response.completed".into()),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_and_stop_from_the_final_event() {
        let mut o = StreamObserver::new();
        assert!(matches!(
            o.on_event(&json!({"type": "response.output_text.delta", "delta": "Ci"}))[0],
            StreamEvent::TextDelta { .. }
        ));
        let end = o.on_event(&json!({"type": "response.completed", "response": {
            "status": "completed",
            "output": [{"type": "function_call", "call_id": "c", "name": "f", "arguments": "{}"}],
            "usage": {"input_tokens": 100, "input_tokens_details": {"cached_tokens": 70, "cache_write_tokens": 10}, "output_tokens": 7, "output_tokens_details": {"reasoning_tokens": 3}}
        }}));
        assert_eq!(
            end[0],
            StreamEvent::ChoiceEnd {
                choice: None,
                stop_reason: StopReason::ToolUse
            }
        );
        let StreamEvent::ResponseEnd { usage, .. } = &end[1] else {
            panic!()
        };
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_tokens,
                usage.cache_write_tokens,
                usage.output_tokens,
                usage.reasoning_tokens
            ),
            (20, Some(70), Some(10), 7, Some(3))
        );
        assert!(o.finish().is_empty());
    }

    #[test]
    fn a_stream_without_its_final_event_is_an_error() {
        let mut o = StreamObserver::new();
        o.on_event(&json!({"type": "response.created"}));
        assert!(matches!(o.finish()[0], StreamEvent::Error { .. }));
    }
}
