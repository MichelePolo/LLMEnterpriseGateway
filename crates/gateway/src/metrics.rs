//! Node metrics (ADR-0029, docs/observability.md): the OpenTelemetry GenAI client metrics,
//! one observation per provider attempt, plus `lgw.requests` and `lgw.config.sync.age`.
//! Without an OTLP endpoint the global meter provider is the no-op one and recording costs
//! next to nothing.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use lgw_canonical::{CanonicalError, Dialect};
use lgw_config::ProviderFamily;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, Meter, ObservableGauge};

use crate::metering::{Status, UsageRecord};
use crate::pipeline::{category_name, wire_name};

/// Bucket boundaries of the GenAI duration histograms, in seconds.
const DURATION_BOUNDS: [f64; 12] = [
    0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
];

/// Bucket boundaries of the GenAI token histograms: powers of 4 from 1 to 4^13.
const TOKEN_BOUNDS: [f64; 14] = [
    1.0, 4.0, 16.0, 64.0, 256.0, 1024.0, 4096.0, 16384.0, 65536.0, 262144.0, 1048576.0, 4194304.0,
    16777216.0, 67108864.0,
];

/// `lgw.model` of a request that resolved no logical model: that name comes from the
/// client and must not add series.
pub const OTHER_MODEL: &str = "_OTHER";

/// `gen_ai.provider.name` of a provider family, for spans and metrics: the well-known
/// value of the conventions when there is one, the family's own name otherwise.
pub fn provider_name(family: ProviderFamily) -> &'static str {
    match family {
        ProviderFamily::Xai => "x_ai",
        ProviderFamily::Google => "gcp.gemini",
        f => f.as_str(),
    }
}

/// One provider attempt as the GenAI metrics see it.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptPoint {
    pub embeddings: bool,
    pub provider: &'static str,
    pub model: String,
    pub error_type: Option<String>,
    pub duration: Duration,
    /// Input tokens (cache read and written included) and output tokens. `None` when the
    /// answer carried no usage: a made-up zero would drag the distribution down.
    pub tokens: Option<(u64, u64)>,
    /// From the start of the attempt to the first chunk with content (streams only).
    pub first_chunk: Option<Duration>,
}

/// The attempts of a finished request. A failed attempt keeps the duration it had when it
/// failed and counts zero tokens; the attempt that answered lasts until `now` (the end of
/// the response, or of the stream) and takes the request's usage and outcome.
pub fn attempt_points(record: &UsageRecord, now: Instant) -> Vec<AttemptPoint> {
    let embeddings = record.dialect == Dialect::Embeddings;
    record
        .attempts
        .iter()
        .map(|a| {
            let failed = a.error_category.is_some();
            let mut p = AttemptPoint {
                embeddings,
                provider: a.provider,
                model: a.upstream_model.clone(),
                error_type: a.error_category.clone(),
                duration: a.duration.unwrap_or_default(),
                tokens: Some((0, 0)),
                first_chunk: None,
            };
            if !failed {
                let started = record.attempt_started;
                if record.status == Status::Error {
                    p.error_type = record.error_category.clone();
                }
                p.duration = started.map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
                p.tokens = record.usage.as_ref().map(|u| {
                    let input = u.input_tokens
                        + u.cache_read_tokens.unwrap_or(0)
                        + u.cache_write_tokens.unwrap_or(0);
                    (input, u.output_tokens)
                });
                p.first_chunk = record
                    .first_chunk
                    .zip(started)
                    .filter(|_| record.stream)
                    .map(|(f, s)| f.saturating_duration_since(s));
            }
            p
        })
        .collect()
}

/// The instruments, built once from the global meter provider.
pub struct Metrics {
    inference_duration: Histogram<f64>,
    inference_input: Histogram<u64>,
    inference_output: Histogram<u64>,
    first_chunk: Histogram<f64>,
    embeddings_duration: Histogram<f64>,
    embeddings_input: Histogram<u64>,
    requests: Counter<u64>,
    _sync_age: ObservableGauge<f64>,
}

fn seconds(meter: &Meter, name: &'static str, description: &'static str) -> Histogram<f64> {
    meter
        .f64_histogram(name)
        .with_unit("s")
        .with_description(description)
        .with_boundaries(DURATION_BOUNDS.to_vec())
        .build()
}

fn tokens(meter: &Meter, name: &'static str, description: &'static str) -> Histogram<u64> {
    meter
        .u64_histogram(name)
        .with_unit("{token}")
        .with_description(description)
        .with_boundaries(TOKEN_BOUNDS.to_vec())
        .build()
}

impl Metrics {
    pub fn new(meter: &Meter) -> Self {
        Self {
            inference_duration: seconds(
                meter,
                "gen_ai.client.inference.duration",
                "Duration of an inference call to a provider",
            ),
            inference_input: tokens(
                meter,
                "gen_ai.client.inference.operation.input_tokens",
                "Input tokens of an inference call",
            ),
            inference_output: tokens(
                meter,
                "gen_ai.client.inference.operation.output_tokens",
                "Output tokens of an inference call",
            ),
            first_chunk: seconds(
                meter,
                "gen_ai.client.inference.time_to_first_chunk",
                "Time to the first chunk with content of a streamed inference call",
            ),
            embeddings_duration: seconds(
                meter,
                "gen_ai.client.embeddings.duration",
                "Duration of an embeddings call to a provider",
            ),
            embeddings_input: tokens(
                meter,
                "gen_ai.client.embeddings.operation.input_tokens",
                "Input tokens of an embeddings call",
            ),
            requests: meter
                .u64_counter("lgw.requests")
                .with_unit("{request}")
                .with_description("Inference requests received by the node")
                .build(),
            _sync_age: meter
                .f64_observable_gauge("lgw.config.sync.age")
                .with_unit("s")
                .with_description(
                    "Seconds since the last successful contact with the control plane",
                )
                .with_callback(|o| {
                    if let Some(age) = sync_age() {
                        o.observe(age.as_secs_f64(), &[]);
                    }
                })
                .build(),
        }
    }

    /// A finished request: its attempts and the request itself.
    pub fn record(&self, record: &UsageRecord) {
        for p in attempt_points(record, Instant::now()) {
            let mut attrs = vec![
                KeyValue::new(
                    "gen_ai.operation.name",
                    if p.embeddings { "embeddings" } else { "chat" },
                ),
                KeyValue::new("gen_ai.provider.name", p.provider),
                KeyValue::new("gen_ai.request.model", p.model),
            ];
            if let Some(t) = p.first_chunk {
                self.first_chunk.record(t.as_secs_f64(), &attrs);
            }
            if let Some(e) = p.error_type {
                attrs.push(KeyValue::new("error.type", e));
            }
            let secs = p.duration.as_secs_f64();
            if p.embeddings {
                self.embeddings_duration.record(secs, &attrs);
                if let Some((input, _)) = p.tokens {
                    self.embeddings_input.record(input, &attrs);
                }
            } else {
                self.inference_duration.record(secs, &attrs);
                if let Some((input, output)) = p.tokens {
                    self.inference_input.record(input, &attrs);
                    self.inference_output.record(output, &attrs);
                }
            }
        }
        let outcome = match record.status {
            Status::Success => "success",
            Status::Error => "error",
            Status::ClientAborted => "client_aborted",
        };
        self.count(
            record.dialect,
            outcome,
            record.error_category.as_deref(),
            record.logical_model.as_deref(),
        );
    }

    /// A request refused before it had a usage record (no snapshot, key, body).
    pub fn rejected(&self, dialect: Dialect, err: &CanonicalError) {
        self.count(dialect, "error", Some(&category_name(err.category)), None);
    }

    fn count(
        &self,
        dialect: Dialect,
        outcome: &'static str,
        error: Option<&str>,
        model: Option<&str>,
    ) {
        let mut attrs = vec![
            KeyValue::new("lgw.dialect", wire_name(dialect)),
            KeyValue::new("lgw.outcome", outcome),
            KeyValue::new("lgw.model", model.unwrap_or(OTHER_MODEL).to_string()),
        ];
        if let Some(e) = error {
            attrs.push(KeyValue::new("error.type", e.to_string()));
        }
        self.requests.add(1, &attrs);
    }
}

static METRICS: OnceLock<Metrics> = OnceLock::new();

/// The node's instruments. Call [`init`] after the meter provider is installed: instruments
/// built before stay bound to the no-op provider.
pub fn get() -> &'static Metrics {
    METRICS.get_or_init(|| Metrics::new(&opentelemetry::global::meter("lgw-gateway")))
}

/// Builds the instruments, so that the gauge reports from the start and not from the
/// first request.
pub fn init() {
    epoch();
    get();
}

static EPOCH: OnceLock<Instant> = OnceLock::new();
static LAST_SYNC_MS: AtomicU64 = AtomicU64::new(0);
static SYNCING: AtomicBool = AtomicBool::new(false);

fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

fn since_epoch_ms() -> u64 {
    u64::try_from(epoch().elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The node pulls its snapshots from a control plane: from now on the gauge reports, and
/// counts from here until the first contact.
pub fn sync_started() {
    LAST_SYNC_MS.store(since_epoch_ms(), Ordering::Relaxed);
    SYNCING.store(true, Ordering::Relaxed);
}

/// A successful contact with the control plane (snapshot applied or unchanged).
pub fn config_synced() {
    LAST_SYNC_MS.store(since_epoch_ms(), Ordering::Relaxed);
}

/// Time since the last contact; `None` for a node without a control plane, which reads its
/// snapshot from disk only.
fn sync_age() -> Option<Duration> {
    SYNCING.load(Ordering::Relaxed).then(|| {
        Duration::from_millis(since_epoch_ms().saturating_sub(LAST_SYNC_MS.load(Ordering::Relaxed)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metering::Attempt;
    use crate::metering::tests::record;
    use lgw_canonical::{Usage, UsageSource};
    use opentelemetry::metrics::MeterProvider as _;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

    fn usage(input: u64, cache_read: u64, output: u64) -> Usage {
        Usage {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: Some(cache_read),
            cache_write_tokens: None,
            cache_write_ttl_seconds: None,
            reasoning_tokens: None,
            units: None,
            source: UsageSource::Provider,
        }
    }

    fn failed(provider: &'static str, model: &str, category: &str, ms: u64) -> Attempt {
        Attempt {
            deployment_id: "dep_failed".into(),
            error_category: Some(category.into()),
            provider,
            upstream_model: model.into(),
            duration: Some(Duration::from_millis(ms)),
        }
    }

    #[test]
    fn provider_names_follow_the_conventions() {
        assert_eq!(provider_name(ProviderFamily::Anthropic), "anthropic");
        assert_eq!(provider_name(ProviderFamily::Openai), "openai");
        assert_eq!(provider_name(ProviderFamily::Xai), "x_ai");
        assert_eq!(provider_name(ProviderFamily::Google), "gcp.gemini");
        assert_eq!(provider_name(ProviderFamily::Ollama), "ollama");
        assert_eq!(provider_name(ProviderFamily::Vllm), "vllm");
        assert_eq!(
            provider_name(ProviderFamily::OpenaiCompatible),
            "openai_compatible"
        );
    }

    #[test]
    fn a_fallback_gives_one_point_per_attempt() {
        let start = Instant::now();
        let mut r = record();
        r.status = Status::Success;
        r.usage = Some(usage(100, 20, 7));
        r.attempt_started = Some(start);
        r.first_chunk = Some(start + Duration::from_millis(300));
        r.attempts
            .insert(0, failed("anthropic", "claude-x", "timeout", 1500));
        let points = attempt_points(&r, start + Duration::from_secs(2));
        assert_eq!(points.len(), 2);

        let first = &points[0];
        assert_eq!(first.provider, "anthropic");
        assert_eq!(first.error_type.as_deref(), Some("timeout"));
        assert_eq!(first.duration, Duration::from_millis(1500));
        assert_eq!(first.tokens, Some((0, 0)));
        assert_eq!(first.first_chunk, None);

        let answer = &points[1];
        assert_eq!(answer.provider, "ollama");
        assert_eq!(answer.model, "nimble:latest");
        assert_eq!(answer.error_type, None);
        assert_eq!(answer.duration, Duration::from_secs(2));
        assert_eq!(answer.tokens, Some((120, 7)), "cache read counts as input");
        assert_eq!(answer.first_chunk, Some(Duration::from_millis(300)));
    }

    #[test]
    fn a_stream_broken_by_an_error_carries_it() {
        let start = Instant::now();
        let mut r = record();
        r.status = Status::Error;
        r.error_category = Some("provider_error".into());
        r.attempt_started = Some(start);
        let points = attempt_points(&r, start);
        assert_eq!(points[0].error_type.as_deref(), Some("provider_error"));
        assert_eq!(points[0].first_chunk, None, "no chunk arrived");

        r.status = Status::ClientAborted;
        r.error_category = None;
        let points = attempt_points(&r, start);
        assert_eq!(
            points[0].error_type, None,
            "a client that leaves is not an error"
        );
    }

    #[test]
    fn no_usage_no_token_point_and_no_first_chunk_without_stream() {
        let start = Instant::now();
        let mut r = record();
        r.status = Status::Success;
        r.stream = false;
        r.usage = None;
        r.attempt_started = Some(start);
        r.first_chunk = Some(start);
        let points = attempt_points(&r, start);
        assert_eq!(points[0].tokens, None);
        assert_eq!(points[0].first_chunk, None);
    }

    /// Names, units, bucket boundaries and attributes as exported.
    #[test]
    fn the_export_follows_the_conventions() {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter.clone()).build())
            .build();
        let metrics = Metrics::new(&provider.meter("test"));

        let start = Instant::now();
        let mut r = record();
        r.status = Status::Success;
        r.usage = Some(usage(10, 0, 5));
        r.attempt_started = Some(start);
        r.first_chunk = Some(start);
        r.logical_model = Some("local-chat".into());
        r.attempts
            .insert(0, failed("x_ai", "grok-x", "rate_limited", 40));
        metrics.record(&r);
        metrics.rejected(Dialect::Messages, &crate::pipeline::invalid("bad"));
        provider.force_flush().unwrap();

        let exported = exporter.get_finished_metrics().unwrap();
        let metrics: Vec<_> = exported
            .iter()
            .flat_map(|rm| rm.scope_metrics())
            .flat_map(|sm| sm.metrics())
            .collect();
        let find = |name: &str| {
            *metrics
                .iter()
                .find(|m| m.name() == name)
                .unwrap_or_else(|| panic!("{name} not exported"))
        };

        let duration = find("gen_ai.client.inference.duration");
        assert_eq!(duration.unit(), "s");
        let AggregatedMetrics::F64(MetricData::Histogram(h)) = duration.data() else {
            panic!("duration is not an f64 histogram");
        };
        let points: Vec<_> = h.data_points().collect();
        assert_eq!(points.len(), 2, "one series per outcome");
        assert_eq!(points[0].bounds().collect::<Vec<_>>(), DURATION_BOUNDS);
        let failed = points
            .iter()
            .find(|p| p.attributes().any(|kv| kv.key.as_str() == "error.type"))
            .expect("the failed attempt has error.type");
        let attr = |k: &str| {
            failed
                .attributes()
                .find(|kv| kv.key.as_str() == k)
                .map(|kv| kv.value.to_string())
        };
        assert_eq!(attr("gen_ai.operation.name").as_deref(), Some("chat"));
        assert_eq!(attr("gen_ai.provider.name").as_deref(), Some("x_ai"));
        assert_eq!(attr("gen_ai.request.model").as_deref(), Some("grok-x"));
        assert_eq!(attr("error.type").as_deref(), Some("rate_limited"));

        let input = find("gen_ai.client.inference.operation.input_tokens");
        assert_eq!(input.unit(), "{token}");
        let AggregatedMetrics::U64(MetricData::Histogram(h)) = input.data() else {
            panic!("input tokens are not a u64 histogram");
        };
        let bounds: Vec<_> = h.data_points().next().unwrap().bounds().collect();
        assert_eq!(bounds, TOKEN_BOUNDS);
        find("gen_ai.client.inference.operation.output_tokens");

        let ttfc = find("gen_ai.client.inference.time_to_first_chunk");
        let AggregatedMetrics::F64(MetricData::Histogram(h)) = ttfc.data() else {
            panic!("time to first chunk is not an f64 histogram");
        };
        assert_eq!(h.data_points().map(|p| p.count()).sum::<u64>(), 1);

        let requests = find("lgw.requests");
        assert_eq!(requests.unit(), "{request}");
        let AggregatedMetrics::U64(MetricData::Sum(s)) = requests.data() else {
            panic!("requests is not a u64 counter");
        };
        let series: Vec<Vec<String>> = s
            .data_points()
            .map(|p| {
                let mut kv: Vec<_> = p
                    .attributes()
                    .map(|kv| format!("{}={}", kv.key, kv.value))
                    .collect();
                kv.sort();
                kv
            })
            .collect();
        assert!(series.contains(&vec![
            "lgw.dialect=chat_completions".to_string(),
            "lgw.model=local-chat".into(),
            "lgw.outcome=success".into(),
        ]));
        assert!(series.contains(&vec![
            "error.type=invalid_request".to_string(),
            "lgw.dialect=messages".into(),
            "lgw.model=_OTHER".into(),
            "lgw.outcome=error".into(),
        ]));
        assert!(
            metrics
                .iter()
                .all(|m| !m.name().starts_with("gen_ai.client.embeddings")),
            "a chat request records no embedding metric"
        );
    }

    #[test]
    fn the_sync_age_counts_from_the_last_contact() {
        sync_started();
        std::thread::sleep(Duration::from_millis(200));
        assert!(sync_age().expect("syncing") >= Duration::from_millis(200));
        config_synced();
        assert!(sync_age().unwrap() < Duration::from_millis(200));
    }
}
