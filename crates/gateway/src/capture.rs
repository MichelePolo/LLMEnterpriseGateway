//! Payload capture (ADR-0005, ADR-0025): what a key's logging policy records of a request.
//!
//! The decision is taken once the request is admitted: `full` records it, `sampled`
//! records the policy's share, `metadata_only` (or no policy) records nothing. The node
//! keeps the client's body and what it sends back, in the client's dialect, up to
//! [`MAX_BODY`] bytes per side. When the usage record is written, the capture becomes a
//! [`Job`]; a background task redacts it, if the policy says so, and only then writes it
//! to the payload buffer on disk.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use lgw_canonical::Dialect;
use lgw_config::{LoggingMode, LoggingPolicy};
use lgw_spi::{CloudEvent, EventSink};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::metering::{Queued, Status, UsageRecord, flushed, now_rfc3339, split};
use crate::reassemble::reassemble;
use crate::redact::{self, Counts};

pub const EVENT_TYPE: &str = "lgw.payload.captured";
pub const DATA_SCHEMA: &str = "https://github.com/MichelePolo/LLMEnterpriseGateway/spec/schemas/events/0.1/payload.schema.json";
/// Bytes kept per side (request, response).
pub const MAX_BODY: usize = 1024 * 1024;
/// Payloads per segment of the buffer, and so per delivery at most.
pub const BATCH: usize = 20;

/// What is being recorded of one request.
#[derive(Debug, Clone)]
pub struct Capture {
    request: Bytes,
    response: Option<Vec<u8>>,
    response_size: usize,
    /// Set when the response was kept without its vectors (embeddings): the size of the
    /// body the client received.
    vectors_omitted_from: Option<usize>,
    /// Set when the client received response fields of forwarded fields (`logprobs`,
    /// ADR-0058): they never reach the saved body, and the payload declares
    /// `omitted: ["logprobs"]`.
    logprobs_omitted: bool,
    retention_days: u32,
    redaction: bool,
}

/// True for the given share of calls (0 to 100).
fn sampled(percent: f64) -> bool {
    let roll = (uuid::Uuid::new_v4().as_u128() % 10_000) as f64 / 100.0;
    roll < percent
}

impl Capture {
    /// The capture the policy asks for, if any.
    pub fn decide(policy: Option<&LoggingPolicy>, request: &Bytes) -> Option<Box<Self>> {
        let p = policy?;
        let take = match p.mode {
            LoggingMode::Full => true,
            LoggingMode::Sampled => sampled(p.sample_percent),
            LoggingMode::MetadataOnly => false,
        };
        (take && p.retention_days > 0).then(|| {
            Box::new(Self {
                request: request.clone(),
                response: None,
                response_size: 0,
                vectors_omitted_from: None,
                logprobs_omitted: false,
                retention_days: p.retention_days,
                redaction: p.redaction,
            })
        })
    }

    /// Appends bytes sent to the client, keeping at most [`MAX_BODY`].
    pub fn push_response(&mut self, chunk: &[u8]) {
        let buf = self.response.get_or_insert_with(Vec::new);
        let room = MAX_BODY.saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
        self.response_size += chunk.len();
    }

    /// Keeps an embedding response without its vectors (rule 7 of
    /// `docs/spec/canonical-model.md#embedding`): `summary` replaces the `size` bytes the
    /// client received, and the payload declares `omitted: ["vectors"]`.
    pub fn push_response_without_vectors(&mut self, summary: &[u8], size: usize) {
        self.response = None;
        self.response_size = 0;
        self.push_response(summary);
        self.vectors_omitted_from = Some(size);
    }

    /// Keeps a Chat Completions response without the `logprobs` of its choices
    /// (docs/spec/inference-api.md#campi-inoltrati): `body` is what the client received.
    pub fn push_response_without_logprobs(&mut self, body: &Value) {
        let has = body["choices"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c.get("logprobs").is_some()));
        if !has {
            self.push_response(&serde_json::to_vec(body).unwrap_or_default());
            return;
        }
        let mut kept = body.clone();
        strip_logprobs(&mut kept);
        self.logprobs_omitted = true;
        self.push_response(&serde_json::to_vec(&kept).unwrap_or_default());
    }

    /// The client received `logprobs` in a stream: the saved body is the reassembled one,
    /// without them, or nothing.
    pub fn omit_logprobs(&mut self) {
        self.logprobs_omitted = true;
    }
}

/// Removes `choices[].logprobs` from a Chat Completions body; true if there were any.
fn strip_logprobs(body: &mut Value) -> bool {
    let mut found = false;
    for c in body
        .get_mut("choices")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(o) = c.as_object_mut() {
            found |= o.remove("logprobs").is_some();
        }
    }
    found
}

/// A `Body` of the payload schema. `stream` is the dialect of a stream response, saved
/// reassembled as the body the dialect would give without streaming (schema 0.1.2).
/// `logprobs` says the client received `choices[].logprobs`, which the saved body never
/// keeps. `None` when the body must not be saved: the stream could not be reassembled and
/// redaction is on, because raw SSE text is not reliably redacted, or its raw text carries
/// `logprobs`.
fn body(
    bytes: &[u8],
    size: usize,
    stream: Option<Dialect>,
    redaction: bool,
    logprobs: bool,
    counts: &mut Counts,
) -> Option<Value> {
    let truncated = size > bytes.len();
    let mut redacted = |mut v: Value| {
        if logprobs {
            strip_logprobs(&mut v);
        }
        if redaction {
            redact::redact_value(&mut v, counts);
        }
        v
    };
    if !truncated && let Ok(v) = serde_json::from_slice::<Value>(bytes) {
        let v = redacted(v);
        return Some(
            json!({"encoding": "json", "content": v, "size_bytes": size, "truncated": false}),
        );
    }
    if let Some(dialect) = stream {
        match reassemble(dialect, bytes) {
            Some(v) => {
                let v = redacted(v);
                return Some(
                    json!({"encoding": "json", "reassembled": true, "content": v,
                    "size_bytes": size, "truncated": truncated}),
                );
            }
            None if redaction || logprobs => return None,
            None => {}
        }
    }
    let text = String::from_utf8_lossy(bytes);
    let text = if redaction {
        redact::redact_str(&text, counts).unwrap_or_else(|| text.into_owned())
    } else {
        text.into_owned()
    };
    Some(json!({"encoding": "text", "content": text, "size_bytes": size, "truncated": truncated}))
}

/// A capture with the facts of its request, waiting to be redacted and buffered.
pub struct Job {
    meta: Value,
    /// The dialect of a stream response.
    stream: Option<Dialect>,
    capture: Box<Capture>,
}

impl Job {
    pub fn new(record: &UsageRecord, capture: Box<Capture>) -> Self {
        let mut meta = json!({
            "request_id": record.request_id,
            "tenant": {
                "organization_id": record.organization_id,
                "project_id": record.project_id,
                "api_key_id": record.api_key_id,
            },
            "model": record.model,
            "dialect": serde_json::to_value(record.dialect).unwrap_or(Value::Null),
            "stream": record.stream,
            "status": match record.status {
                Status::Success => "success",
                Status::Error => "error",
                Status::ClientAborted => "client_aborted",
            },
            "retention_days": capture.retention_days,
            "redacted": capture.redaction,
        });
        if let Some(h) = record.http_status {
            meta["http_status"] = json!(h);
        }
        Self {
            meta,
            stream: record.stream.then_some(record.dialect),
            capture,
        }
    }

    /// The CloudEvent, redacted if the policy says so. CPU work: run it off the request.
    pub fn into_event(self, source: &str) -> CloudEvent {
        let c = self.capture;
        let mut counts = Counts::new();
        let mut data = self.meta;
        let req = &c.request[..c.request.len().min(MAX_BODY)];
        data["request"] =
            body(req, c.request.len(), None, c.redaction, false, &mut counts).unwrap_or_default();
        if let Some(resp) = &c.response {
            match body(
                resp,
                c.response_size,
                self.stream,
                c.redaction,
                c.logprobs_omitted,
                &mut counts,
            ) {
                Some(mut b) => {
                    if let Some(size) = c.vectors_omitted_from {
                        b["size_bytes"] = json!(size);
                        b["omitted"] = json!(["vectors"]);
                    }
                    if c.logprobs_omitted {
                        b["omitted"] = json!(["logprobs"]);
                    }
                    data["response"] = b;
                }
                None => tracing::warn!(
                    request_id = data["request_id"].as_str().unwrap_or_default(),
                    "stream response not reassembled: not saved, its raw text is not redacted \
                     or carries logprobs"
                ),
            }
        }
        if !counts.is_empty() {
            data["redactions"] = json!(counts);
        }
        let request_id = data["request_id"].as_str().map(str::to_string);
        CloudEvent {
            specversion: "1.0".into(),
            id: format!("evt_{}", uuid::Uuid::now_v7().simple()),
            source: source.to_string(),
            kind: EVENT_TYPE.into(),
            subject: request_id,
            time: Some(now_rfc3339()),
            datacontenttype: Some("application/json".into()),
            dataschema: Some(DATA_SCHEMA.into()),
            data,
        }
    }
}

/// Front of the payload pipeline, cheap to clone.
#[derive(Clone)]
pub struct Payloads {
    tx: mpsc::Sender<Queued<Job>>,
}

impl Payloads {
    /// Starts the task that redacts captures and hands them to the sink in batches.
    pub fn start(source: String, sink: Arc<dyn EventSink>) -> Self {
        let (tx, mut rx) = mpsc::channel::<Queued<Job>>(1000);
        let source: Arc<str> = source.into();
        tokio::spawn(async move {
            let mut queued = Vec::with_capacity(BATCH);
            while rx.recv_many(&mut queued, BATCH).await > 0 {
                let src = source.clone();
                let (batch, flushes) = split(&mut queued);
                deliver(&sink, src, batch).await;
                for done in flushes {
                    let _ = done.send(());
                }
            }
        });
        Self { tx }
    }

    /// Waits until the payloads queued so far have reached the sink.
    pub async fn flush(&self) {
        flushed(&self.tx).await;
    }

    /// Queues a capture; never waits. A full queue drops it.
    pub fn record(&self, job: Job) {
        if self.tx.try_send(Queued::Item(job)).is_err() {
            tracing::warn!("payload queue full: payload dropped");
        }
    }
}

/// Redacts a batch of captures and hands it to the sink.
async fn deliver(sink: &Arc<dyn EventSink>, src: Arc<str>, batch: Vec<Job>) {
    if batch.is_empty() {
        return;
    }
    let events = match tokio::task::spawn_blocking(move || {
        batch
            .into_iter()
            .map(|j| j.into_event(&src))
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(e) => e,
        Err(_) => return,
    };
    for attempt in 0..3u32 {
        match sink.deliver(&events).await {
            Ok(()) => break,
            Err(e) if e.retryable && attempt < 2 => {
                tokio::time::sleep(Duration::from_millis(200 << attempt)).await
            }
            Err(e) => {
                tracing::error!(payloads = events.len(), error = %e.message, "payloads lost");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metering::tests::record;

    fn policy(mode: LoggingMode, redaction: bool) -> LoggingPolicy {
        LoggingPolicy {
            mode,
            sample_percent: 0.0,
            retention_days: 7,
            redaction,
        }
    }

    #[test]
    fn the_policy_decides() {
        let body = Bytes::from_static(b"{}");
        assert!(Capture::decide(None, &body).is_none());
        assert!(Capture::decide(Some(&policy(LoggingMode::MetadataOnly, true)), &body).is_none());
        assert!(Capture::decide(Some(&policy(LoggingMode::Sampled, true)), &body).is_none());
        assert!(Capture::decide(Some(&policy(LoggingMode::Full, true)), &body).is_some());
        let all = LoggingPolicy {
            sample_percent: 100.0,
            ..policy(LoggingMode::Sampled, true)
        };
        assert!(Capture::decide(Some(&all), &body).is_some());
    }

    fn validate(e: &Value) {
        let schema: Value = serde_json::from_str(include_str!(
            "../../../spec/schemas/events/0.1/payload.schema.json"
        ))
        .unwrap();
        let v = jsonschema::validator_for(&schema).unwrap();
        let errors: Vec<String> = v.iter_errors(e).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// A sink that takes its time, as a disk under load would.
    #[derive(Default)]
    struct SlowSink(std::sync::Mutex<usize>);

    #[async_trait::async_trait]
    impl EventSink for SlowSink {
        fn name(&self) -> &str {
            "slow"
        }
        async fn deliver(&self, batch: &[CloudEvent]) -> Result<(), lgw_spi::SinkError> {
            tokio::time::sleep(Duration::from_millis(50)).await;
            *self.0.lock().unwrap() += batch.len();
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_retiring_node_waits_for_the_events_and_payloads_in_memory() {
        let events = Arc::new(SlowSink::default());
        let payloads = Arc::new(SlowSink::default());
        let metering =
            crate::metering::Metering::start("/gateway/test".into(), vec![events.clone()])
                .with_payloads(Payloads::start("/gateway/test".into(), payloads.clone()));
        let body = Bytes::from_static(br#"{"model":"local-chat","messages":[]}"#);
        for _ in 0..3 {
            let mut rec = record();
            rec.capture = Capture::decide(Some(&policy(LoggingMode::Full, false)), &body);
            metering.record(&mut rec);
        }
        metering.flush(Duration::from_secs(5)).await;
        assert_eq!(*events.0.lock().unwrap(), 3);
        assert_eq!(*payloads.0.lock().unwrap(), 3);
    }

    #[test]
    fn events_follow_the_schema_and_are_redacted() {
        let body = Bytes::from(
            r#"{"model":"local-chat","messages":[{"role":"user","content":"mail a mario@example.it"}]}"#,
        );
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, true)), &body).unwrap();
        // The address arrives split between two deltas.
        c.push_response(b"data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"scrivi a luigi.ve\"}}]}\n\n");
        c.push_response(b"data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"rdi@example.it\"},\"finish_reason\":\"stop\"}]}\n\n");
        c.push_response(b"data: [DONE]\n\n");
        let size = c.response_size;
        let mut rec = record();
        rec.status = Status::Success;
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        assert_eq!(
            e["data"]["request"]["content"]["messages"][0]["content"],
            "mail a [REDACTED:email]"
        );
        let resp = &e["data"]["response"];
        assert_eq!(resp["encoding"], "json");
        assert_eq!(resp["reassembled"], true);
        assert_eq!(resp["size_bytes"], size);
        assert_eq!(
            resp["content"]["choices"][0]["message"]["content"],
            "scrivi a [REDACTED:email]"
        );
        assert_eq!(e["data"]["redactions"], json!({"email": 2}));
        assert!(!e.to_string().contains("example.it"));
        validate(&e);
    }

    #[test]
    fn a_stream_that_does_not_reassemble_is_saved_only_without_redaction() {
        let body = Bytes::from_static(b"{}");
        let broken = b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a@b.it\"}}]}\n\ndata: oops\n\n";
        let mut rec = record();
        rec.status = Status::Success;
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, true)), &body).unwrap();
        c.push_response(broken);
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        assert!(e["data"].get("response").is_none(), "{e}");
        validate(&e);

        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, false)), &body).unwrap();
        c.push_response(broken);
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        assert_eq!(e["data"]["response"]["encoding"], "text");
        assert!(e["data"]["response"].get("reassembled").is_none());
        validate(&e);
    }

    #[test]
    fn logprobs_never_reach_the_saved_body() {
        // docs/spec/inference-api.md#campi-inoltrati: the reassembled stream drops them and
        // says so; a stream that does not reassemble is not saved as raw text.
        let body = Bytes::from_static(b"{}");
        let lp = r#""logprobs":{"content":[{"token":"a","logprob":-0.1,"bytes":[97]}]}"#;
        let whole = format!(
            "data: {{\"id\":\"r\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"m\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"a\"}},{lp},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
        );
        let mut rec = record();
        rec.status = Status::Success;
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, false)), &body).unwrap();
        c.omit_logprobs();
        c.push_response(whole.as_bytes());
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        let r = &e["data"]["response"];
        assert_eq!(r["reassembled"], true, "{e}");
        assert_eq!(r["omitted"], json!(["logprobs"]));
        assert_eq!(r["content"]["choices"][0]["message"]["content"], "a");
        assert!(!r["content"].to_string().contains("logprob"), "{r}");
        validate(&e);

        let broken = format!(
            "{}data: oops\n\n",
            whole.trim_end_matches("data: [DONE]\n\n")
        );
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, false)), &body).unwrap();
        c.omit_logprobs();
        c.push_response(broken.as_bytes());
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        assert!(e["data"].get("response").is_none(), "{e}");
        validate(&e);
    }

    #[test]
    fn a_cut_stream_is_reassembled_from_the_events_kept() {
        let body = Bytes::from_static(b"{}");
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, true)), &body).unwrap();
        let event =
            b"data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ab\"}}]}\n\n";
        while c.response_size <= MAX_BODY {
            c.push_response(event);
        }
        let size = c.response_size;
        let rec = record();
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        let resp = &e["data"]["response"];
        assert_eq!(resp["reassembled"], true);
        assert_eq!(resp["truncated"], true);
        assert_eq!(resp["size_bytes"], size);
        let whole = MAX_BODY / event.len();
        assert_eq!(
            resp["content"]["choices"][0]["message"]["content"]
                .as_str()
                .unwrap()
                .len(),
            whole * 2
        );
        validate(&e);
    }

    #[test]
    fn big_bodies_are_cut() {
        let big = Bytes::from(vec![b'a'; MAX_BODY + 10]);
        let mut c = Capture::decide(Some(&policy(LoggingMode::Full, false)), &big).unwrap();
        c.push_response(&vec![b'b'; MAX_BODY]);
        c.push_response(b"more");
        let mut rec = record();
        rec.stream = false;
        let e = serde_json::to_value(Job::new(&rec, c).into_event("/gateway/test")).unwrap();
        let req = &e["data"]["request"];
        assert_eq!(req["encoding"], "text");
        assert_eq!(req["truncated"], true);
        assert_eq!(req["size_bytes"], MAX_BODY + 10);
        assert_eq!(req["content"].as_str().unwrap().len(), MAX_BODY);
        assert_eq!(e["data"]["response"]["size_bytes"], MAX_BODY + 4);
        assert!(e["data"].get("redactions").is_none());
    }
}
