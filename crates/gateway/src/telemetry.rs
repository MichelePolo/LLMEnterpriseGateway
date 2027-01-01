//! Logs, traces and metrics. Traces and metrics are exported with OTLP over HTTP only when
//! the standard `OTEL_EXPORTER_OTLP_ENDPOINT` (or the per-signal `..._TRACES_ENDPOINT`,
//! `..._METRICS_ENDPOINT`) variable is set: the backend is the installer's choice
//! (docs/observability.md). With trace export, the requests to the Bifrost sidecar carry
//! the W3C trace context.

use std::time::Duration;

use lgw_egress::outbound::Outbound;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response};
use opentelemetry_otlp::WithHttpConfig;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Keeps the exporters alive; flushes pending spans and metrics on drop.
pub struct Telemetry {
    tracer: Option<SdkTracerProvider>,
    meter: Option<SdkMeterProvider>,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some(p) = self.tracer.take() {
            let _ = p.shutdown();
        }
        if let Some(p) = self.meter.take() {
            let _ = p.shutdown();
        }
    }
}

fn set(signal: &str) -> bool {
    [
        "OTEL_EXPORTER_OTLP_ENDPOINT".to_string(),
        format!("OTEL_EXPORTER_OTLP_{signal}_ENDPOINT"),
    ]
    .iter()
    .any(|v| std::env::var(v).is_ok_and(|s| !s.is_empty()))
}

/// The timeout the standard variables set, in milliseconds; 10 seconds without them.
fn export_timeout(signal: &str) -> Duration {
    [
        format!("OTEL_EXPORTER_OTLP_{signal}_TIMEOUT"),
        "OTEL_EXPORTER_OTLP_TIMEOUT".to_string(),
    ]
    .iter()
    .find_map(|v| std::env::var(v).ok()?.parse().ok())
    .map_or(Duration::from_secs(10), Duration::from_millis)
}

/// The HTTP client of the exporters. The collector is an address of the installation, as the
/// control plane is: reached directly inside the network, otherwise through the outbound
/// proxy (ADR-0067). Blocking, because the exporters run on threads of their own.
#[derive(Debug, Clone)]
struct Exporter {
    direct: reqwest::blocking::Client,
    proxied: Option<reqwest::blocking::Client>,
}

impl Exporter {
    fn new(signal: &str) -> anyhow::Result<Self> {
        let timeout = export_timeout(signal);
        // A blocking client cannot be built on a thread of the async runtime.
        let built = std::thread::spawn(move || {
            let outbound = Outbound::installed();
            let builder = || {
                reqwest::blocking::Client::builder()
                    .no_proxy()
                    .timeout(timeout)
                    .tls_certs_merge(outbound.certificates())
            };
            Ok::<_, reqwest::Error>(Self {
                direct: builder().build()?,
                proxied: match outbound.proxy() {
                    Some(proxy) => Some(builder().proxy(proxy).build()?),
                    None => None,
                },
            })
        });
        let built = built.join();
        Ok(built.map_err(|_| anyhow::anyhow!("the exporter client could not start"))??)
    }
}

#[async_trait::async_trait]
impl HttpClient for Exporter {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let client = match &self.proxied {
            Some(proxied)
                if Outbound::installed().own_through_proxy_blocking(&request.uri().to_string()) =>
            {
                proxied
            }
            _ => &self.direct,
        };
        client.send_bytes(request).await
    }
}

fn resource() -> Resource {
    Resource::builder().with_service_name("lgw-gateway").build()
}

/// Installs the global subscriber and meter provider. Logs go to stderr, so that stdout
/// stays free for the usage events of the stdout sink.
pub fn init() -> anyhow::Result<Telemetry> {
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    let fmt = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(filter());
    let tracer = if set("TRACES") {
        let exporter = opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .with_http_client(Exporter::new("TRACES")?)
            .build()?;
        Some(
            SdkTracerProvider::builder()
                .with_batch_exporter(exporter)
                .with_resource(resource())
                .build(),
        )
    } else {
        None
    };
    // Cumulative temporality (the exporter's default) and OTEL_METRIC_EXPORT_INTERVAL,
    // read by the periodic reader.
    let meter = if set("METRICS") {
        let exporter = opentelemetry_otlp::MetricExporter::builder()
            .with_http()
            .with_http_client(Exporter::new("METRICS")?)
            .build()?;
        let provider = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(exporter).build())
            .with_resource(resource())
            .build();
        opentelemetry::global::set_meter_provider(provider.clone());
        Some(provider)
    } else {
        None
    };
    let otel = tracer.as_ref().map(|p| {
        tracing_opentelemetry::layer()
            .with_tracer(p.tracer("lgw-gateway"))
            .with_filter(EnvFilter::new("gateway=info,tower_http=info"))
    });
    tracing_subscriber::registry().with(fmt).with(otel).init();
    if tracer.is_some() {
        // W3C trace context on the requests to the Bifrost sidecar, so that its spans join
        // ours (lgw_adapter_common::Upstream::propagate_trace). Without export, no propagator.
        opentelemetry::global::set_text_map_propagator(
            opentelemetry_sdk::propagation::TraceContextPropagator::new(),
        );
        tracing::info!("OpenTelemetry trace export enabled (OTLP/HTTP)");
    }
    if meter.is_some() {
        tracing::info!("OpenTelemetry metric export enabled (OTLP/HTTP)");
    }
    crate::metrics::init();
    Ok(Telemetry { tracer, meter })
}
