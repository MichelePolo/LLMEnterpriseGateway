//! Usage events (schema `spec/schemas/events/0.1/usage.schema.json`).
//!
//! Recording never blocks a request: events go into a bounded channel and a background
//! task hands them to the sinks in batches. If the channel is full the event is dropped
//! and logged. Behind the channel, the spool sink (`spool.rs`, ADR-0013) keeps the events
//! on disk until the control plane confirms them. When the node retires,
//! [`Metering::flush`] waits for the events still in the channel to reach the sinks.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use lgw_canonical::{Dialect, RequestConstraints, StopReason, Usage, UsageSource};
use lgw_spi::{CloudEvent, EventSink, SinkError};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

pub const EVENT_TYPE: &str = "lgw.usage.recorded";
pub const DATA_SCHEMA: &str =
    "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/usage.schema.json";

/// How a request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Success,
    Error,
    ClientAborted,
}

/// One deployment tried for a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    /// Sampled trace of this attempt only, never taken from the client.
    pub trace_id: Option<String>,
    pub deployment_id: String,
    pub error_category: Option<String>,
    /// `gen_ai.provider.name` and the provider's model, for the metrics.
    pub provider: &'static str,
    pub upstream_model: String,
    /// How long a failed attempt took. The attempt that answered ends with the request.
    pub duration: Option<Duration>,
    /// The deployment is hosted in house (ADR-0039).
    pub local: bool,
}

/// Everything known about a finished request.
#[derive(Debug, Clone)]
pub struct UsageRecord {
    pub request_id: String,
    pub config_version: u64,
    pub organization_id: String,
    pub project_id: String,
    pub api_key_id: String,
    /// The console user, for the requests of the console chat (ADR-0036).
    pub user_id: Option<String>,
    pub model: String,
    /// (deployment id, provider family, upstream model) of the deployment that answered.
    pub deployment: Option<(String, String, String)>,
    pub dialect: Dialect,
    pub stream: bool,
    /// Answered in translated mode (x-gateway-translated).
    pub translated: bool,
    pub usage: Option<Usage>,
    pub status: Status,
    pub stop_reason: Option<StopReason>,
    pub error_category: Option<String>,
    pub http_status: Option<u16>,
    pub attempts: Vec<Attempt>,
    pub time_to_first_token_ms: Option<u64>,
    pub duration_ms: u64,
    /// Price of the deployment that answered, in force at admission.
    pub price: Option<lgw_config::Price>,
    /// Limits the request was admitted with; it gets the tokens and the cost once the
    /// record is written, and frees its concurrency slots when the record is dropped.
    pub admission: Option<Arc<crate::limits::Admission>>,
    /// Request and response kept for the payload store, when the key's logging policy
    /// records this request.
    pub capture: Option<Box<crate::capture::Capture>>,
    /// Access policies that refused the request (ADR-0026).
    pub denied_by: Vec<String>,
    /// Logical model the request resolved to; `None` until admission finds it.
    pub logical_model: Option<String>,
    /// Start of the current provider attempt, and the first chunk with content of its
    /// stream, for the metrics.
    pub attempt_started: Option<Instant>,
    pub first_chunk: Option<Instant>,
    /// The constraints the request declared (ADR-0054).
    pub constraints: Option<RequestConstraints>,
    /// The warnings of the response that answered, born on the request or on the response.
    pub warnings: crate::receipt::Warnings,
    /// What the receipt needs, from the plan on (`x-gateway-receipt`), and the signed one.
    pub receipt: Option<crate::receipt::Receipt>,
    /// What the content rules found, without the text (ADR-0063).
    pub guardrails: lgw_spi::Findings,
    /// The content rules to run on the response, when some look at it.
    pub response_rules: Option<crate::guardrails::ResponseRules>,
    /// (test id, probe) for the requests of a capability test (ADR-0056).
    pub capability_test: Option<(String, &'static str)>,
}

fn snake<T: serde::Serialize>(v: T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

impl UsageRecord {
    /// Every warning of the request for the event, as code and field without the message:
    /// those of the response that answered and those born on the request in the last
    /// attempt, each pair once (`receipt::Warnings`).
    fn all_warnings(&self) -> crate::receipt::Warnings {
        let mut all = self.warnings.clone();
        if let Some(r) = &self.receipt {
            all.merge(&r.warnings);
        }
        all
    }

    /// Cost and currency from the price and the usage; none without either.
    pub fn cost_amount(&self) -> Option<(lgw_config::money::Amount, &str)> {
        let (price, u) = (self.price.as_ref()?, self.usage.as_ref()?);
        let amount = price.cost(lgw_config::Billable {
            input_tokens: u.input_tokens,
            cache_read_tokens: u.cache_read_tokens.unwrap_or(0),
            cache_write_tokens: u.cache_write_tokens.unwrap_or(0),
            output_tokens: u.output_tokens,
        });
        Some((amount.max(0), price.currency.as_str()))
    }

    fn cost(&self) -> Option<Value> {
        let (amount, currency) = self.cost_amount()?;
        Some(json!({
            "amount": lgw_config::money::format(amount),
            "currency": currency,
            "price_list_id": self.price.as_ref()?.price_list_id,
        }))
    }

    /// The CloudEvent for this record.
    pub fn to_event(&self, source: &str) -> CloudEvent {
        let mut data = json!({
            "request_id": self.request_id,
            "config_version": self.config_version,
            "tenant": {"organization_id": self.organization_id, "project_id": self.project_id, "api_key_id": self.api_key_id},
            "model": self.model,
            "dialect": snake(self.dialect),
            "stream": self.stream,
            "outcome": {"status": match self.status { Status::Success => "success", Status::Error => "error", Status::ClientAborted => "client_aborted" }},
            "attempts": self.attempts.iter().map(|a| {
                let mut v = json!({"deployment_id": a.deployment_id, "status": if a.error_category.is_some() { "error" } else { "success" }, "local": a.local});
                if let Some(id) = &a.trace_id { v["trace_id"] = json!(id); }
                if let Some(c) = &a.error_category { v["error_category"] = json!(c); }
                v
            }).collect::<Vec<_>>(),
            "timing": {"duration_ms": self.duration_ms},
        });
        if let Some(u) = &self.user_id {
            data["tenant"]["user_id"] = json!(u);
        }
        if self.translated {
            data["translated"] = json!(true);
        }
        if let Some(c) = &self.constraints {
            data["constraints"] = snake(c);
        }
        let warnings = self.all_warnings();
        if !warnings.is_empty() {
            data["warnings"] = warnings.to_json();
        }
        if !self.guardrails.is_empty() {
            data["guardrails"] = snake(&self.guardrails);
        }
        if let Some((id, family, model)) = &self.deployment {
            data["deployment"] =
                json!({"id": id, "provider_family": family, "upstream_model": model});
        }
        if let Some(u) = &self.usage {
            let mut usage = json!({"input_tokens": u.input_tokens, "output_tokens": u.output_tokens, "source": snake(u.source)});
            for (k, v) in [
                ("cache_read_tokens", u.cache_read_tokens),
                ("cache_write_tokens", u.cache_write_tokens),
                ("reasoning_tokens", u.reasoning_tokens),
            ] {
                if let Some(v) = v {
                    usage[k] = json!(v);
                }
            }
            data["usage"] = usage;
        }
        if let Some(cost) = self.cost() {
            data["cost"] = cost;
        }
        if let Some(s) = self.stop_reason {
            data["outcome"]["stop_reason"] = snake(s);
        }
        if let Some(c) = &self.error_category {
            data["outcome"]["error_category"] = json!(c);
        }
        if let Some(h) = self.http_status {
            data["outcome"]["http_status"] = json!(h);
        }
        if !self.denied_by.is_empty() {
            data["outcome"]["policy_ids"] = json!(self.denied_by);
        }
        if let Some(t) = self.time_to_first_token_ms {
            data["timing"]["time_to_first_token_ms"] = json!(t);
        }
        if let Some(jws) = self.receipt.as_ref().and_then(|r| r.signed.as_ref()) {
            data["signed_receipt"] = json!(jws);
        }
        if let Some((test_id, probe)) = &self.capability_test {
            data["capability_test"] = json!({"test_id": test_id, "probe": probe});
        }
        envelope(source, EVENT_TYPE, DATA_SCHEMA, &self.request_id, data)
    }
}

/// The CloudEvent of one request.
pub(crate) fn envelope(
    source: &str,
    kind: &str,
    schema: &str,
    request_id: &str,
    data: Value,
) -> CloudEvent {
    CloudEvent {
        specversion: "1.0".into(),
        id: format!("evt_{}", uuid::Uuid::now_v7().simple()),
        source: source.to_string(),
        kind: kind.into(),
        subject: Some(request_id.to_string()),
        time: Some(now_rfc3339()),
        datacontenttype: Some("application/json".into()),
        dataschema: Some(schema.into()),
        data,
    }
}

/// Current time in RFC 3339.
pub fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Rough token estimate (about four characters per token) for usage the provider never
/// reported, such as a stream the client abandoned.
pub fn estimate_tokens(chars: usize) -> u64 {
    chars.div_ceil(4) as u64
}

/// Usage made of estimates.
pub fn estimated_usage(input_chars: usize, output_chars: usize) -> Usage {
    Usage {
        input_tokens: estimate_tokens(input_chars),
        cache_read_tokens: None,
        cache_write_tokens: None,
        cache_write_ttl_seconds: None,
        output_tokens: estimate_tokens(output_chars),
        reasoning_tokens: None,
        units: None,
        source: UsageSource::Estimated,
    }
}

/// Writes each event as one JSON line on stdout: any log collector can pick them up.
pub struct StdoutSink;

#[async_trait]
impl EventSink for StdoutSink {
    fn name(&self) -> &str {
        "stdout"
    }

    async fn deliver(&self, batch: &[CloudEvent]) -> Result<(), SinkError> {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        for e in batch {
            let line = serde_json::to_string(e).map_err(|err| SinkError {
                retryable: false,
                message: err.to_string(),
            })?;
            writeln!(out, "{line}").map_err(|err| SinkError {
                retryable: true,
                message: err.to_string(),
            })?;
        }
        Ok(())
    }
}

/// What the channel to the delivery task carries.
pub(crate) enum Queued<T> {
    Item(T),
    /// Answered once everything queued before it has reached the sinks.
    Flush(oneshot::Sender<()>),
}

/// Splits what the channel delivered into the items and the flushes to answer after them.
pub(crate) fn split<T>(queued: &mut Vec<Queued<T>>) -> (Vec<T>, Vec<oneshot::Sender<()>>) {
    let (mut items, mut flushes) = (Vec::new(), Vec::new());
    for q in queued.drain(..) {
        match q {
            Queued::Item(i) => items.push(i),
            Queued::Flush(done) => flushes.push(done),
        }
    }
    (items, flushes)
}

/// Waits until everything queued in `tx` before now has been handled.
pub(crate) async fn flushed<T>(tx: &mpsc::Sender<Queued<T>>) {
    let (done, wait) = oneshot::channel();
    if tx.send(Queued::Flush(done)).await.is_ok() {
        let _ = wait.await;
    }
}

/// Front of the metering pipeline, cheap to clone.
#[derive(Clone)]
pub struct Metering {
    tx: mpsc::Sender<Queued<CloudEvent>>,
    source: Arc<str>,
    payloads: Option<crate::capture::Payloads>,
}

impl Metering {
    /// Starts the delivery task.
    pub fn start(source: String, sinks: Vec<Arc<dyn EventSink>>) -> Self {
        let (tx, mut rx) = mpsc::channel::<Queued<CloudEvent>>(10_000);
        tokio::spawn(async move {
            let mut queued = Vec::with_capacity(100);
            while rx.recv_many(&mut queued, 100).await > 0 {
                let (batch, flushes) = split(&mut queued);
                for sink in sinks.iter().filter(|_| !batch.is_empty()) {
                    for attempt in 0..3u32 {
                        match sink.deliver(&batch).await {
                            Ok(()) => break,
                            Err(e) if e.retryable && attempt < 2 => {
                                tokio::time::sleep(Duration::from_millis(200 << attempt)).await
                            }
                            Err(e) => {
                                tracing::error!(sink = sink.name(), error = %e.message, events = batch.len(), "usage events lost");
                                break;
                            }
                        }
                    }
                }
                for done in flushes {
                    let _ = done.send(());
                }
            }
        });
        Self {
            tx,
            source: source.into(),
            payloads: None,
        }
    }

    /// Sends captured payloads there; without it captures are discarded.
    pub fn with_payloads(mut self, payloads: crate::capture::Payloads) -> Self {
        self.payloads = Some(payloads);
        self
    }

    /// Waits, at most `max`, for the events and payloads recorded so far to reach the sinks:
    /// on disk, for a node with a control plane. Called when the node retires.
    pub async fn flush(&self, max: Duration) {
        let all = async {
            if let Some(p) = &self.payloads {
                p.flush().await;
            }
            flushed(&self.tx).await;
        };
        if tokio::time::timeout(max, all).await.is_err() {
            tracing::warn!(
                waited_s = max.as_secs(),
                "usage events still in memory when the node stopped: lost"
            );
        }
    }

    /// Queues a record, and its payload if one was captured; never waits.
    pub fn record(&self, record: &mut UsageRecord) {
        crate::metrics::get().record(record);
        if let Some(c) = record.capture.take()
            && let Some(p) = &self.payloads
        {
            p.record(crate::capture::Job::new(record, c));
        }
        if let Some(a) = &record.admission {
            a.observe(
                record.usage.as_ref(),
                record.cost_amount(),
                crate::unix_now_i64(),
            );
        }
        self.queue(&record.request_id, record.to_event(&self.source));
    }

    /// Queues the event of a call to an MCP server; never waits.
    pub fn record_mcp(&self, record: &crate::mcp_record::McpRecord) {
        self.queue(&record.request_id, record.to_event(&self.source));
    }

    fn queue(&self, request_id: &str, event: CloudEvent) {
        if self.tx.try_send(Queued::Item(event)).is_err() {
            tracing::warn!(%request_id, "usage event queue full: event dropped");
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn record() -> UsageRecord {
        UsageRecord {
            request_id: "req_1".into(),
            config_version: 1,
            organization_id: "org_default01".into(),
            project_id: "prj_default01".into(),
            api_key_id: "key_example0001".into(),
            user_id: None,
            model: "local-chat".into(),
            deployment: Some((
                "dep_ollamanimble".into(),
                "ollama".into(),
                "nimble:latest".into(),
            )),
            dialect: Dialect::ChatCompletions,
            stream: true,
            translated: false,
            usage: Some(estimated_usage(40, 9)),
            status: Status::ClientAborted,
            stop_reason: None,
            error_category: None,
            http_status: Some(200),
            attempts: vec![Attempt {
                trace_id: None,
                deployment_id: "dep_ollamanimble".into(),
                error_category: None,
                provider: "ollama",
                upstream_model: "nimble:latest".into(),
                duration: None,
                local: true,
            }],
            time_to_first_token_ms: Some(10),
            duration_ms: 20,
            price: None,
            admission: None,
            capture: None,
            denied_by: vec![],
            logical_model: None,
            attempt_started: None,
            first_chunk: None,
            constraints: None,
            warnings: Default::default(),
            receipt: None,
            guardrails: Default::default(),
            response_rules: None,
            capability_test: None,
        }
    }

    #[test]
    fn event_shape() {
        let e = serde_json::to_value(record().to_event("/gateway/test")).unwrap();
        assert_eq!(e["type"], EVENT_TYPE);
        assert_eq!(e["data"]["outcome"]["status"], "client_aborted");
        assert_eq!(
            e["data"]["usage"],
            json!({"input_tokens": 10, "output_tokens": 3, "source": "estimated"})
        );
        assert!(e["data"].get("cost").is_none());
        assert!(e["data"]["attempts"][0].get("trace_id").is_none());
        let mut priced = record();
        let id = "1234567890abcdef1234567890abcdef";
        priced.attempts[0].trace_id = Some(id.into());
        priced.price = Some(lgw_config::Price {
            deployment_id: "dep_ollamanimble".into(),
            organization_id: "org_default01".into(),
            price_list_id: "prl_test".into(),
            currency: "EUR".into(),
            effective_from: "2026-01-01T00:00:00Z".into(),
            input_per_mtok: Some("2".into()),
            cached_input_per_mtok: None,
            cache_write_per_mtok: None,
            output_per_mtok: Some("10".into()),
            per_request: None,
        });
        let p = serde_json::to_value(priced.to_event("/gateway/test")).unwrap();
        assert_eq!(p["data"]["attempts"][0]["trace_id"], id);
        let mut test = record();
        test.api_key_id = lgw_capability_tests::api_key_id("ctest_0123456789abcdef");
        test.capability_test = Some(("ctest_0123456789abcdef".into(), "vision"));
        let t = serde_json::to_value(test.to_event("/gateway/test")).unwrap();
        assert_eq!(
            t["data"]["capability_test"],
            json!({"test_id": "ctest_0123456789abcdef", "probe": "vision"})
        );
        assert!(e["data"].get("capability_test").is_none());
        // 10 input at 2 and 3 output at 10 per million
        assert_eq!(
            p["data"]["cost"],
            json!({"amount": "0.00005", "currency": "EUR", "price_list_id": "prl_test"})
        );
        let schema: Value = serde_json::from_str(include_str!(
            "../../../spec/schemas/events/0.1/usage.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        for doc in [&e, &p, &t] {
            let errors: Vec<String> = validator.iter_errors(doc).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}
