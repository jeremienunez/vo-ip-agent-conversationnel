//! Logs, traces and metrics shared by every service.

use std::collections::HashMap;
use std::sync::Arc;

use opentelemetry::trace::{TraceContextExt, TracerProvider as _};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::trace::SdkTracerProvider;
use opentelemetry_sdk::Resource;
use tracing::info;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Registry};

use crate::errors::{Result, VoipError};
use crate::types::ServiceConfig;

/// The SIP stack logs every packet at the `info` level. A plain level keeps it
/// quiet; `info,rvoip=info` brings these logs back.
fn log_filter(level: &str) -> String {
    match level.to_ascii_lowercase().as_str() {
        "info" | "debug" | "trace" => format!("{level},rvoip=warn"),
        _ => level.to_string(),
    }
}

/// Keeps the trace exporter alive. Dropping it flushes the pending spans, so
/// hold it until the end of `main`.
#[must_use = "dropping the guard stops trace export"]
pub struct TelemetryGuard {
    provider: Option<SdkTracerProvider>,
}

impl Drop for TelemetryGuard {
    fn drop(&mut self) {
        if let Some(provider) = &self.provider {
            if let Err(error) = provider.shutdown() {
                eprintln!("trace exporter did not shut down cleanly: {error}");
            }
        }
    }
}

/// Install the JSON logger and, when `config.otlp_endpoint` is set, export
/// spans over OTLP/gRPC.
///
/// `RUST_LOG` takes precedence over `config.log_level`. Must be called from a
/// Tokio runtime when an OTLP endpoint is configured.
pub fn init_telemetry(service_name: &str, config: &ServiceConfig) -> Result<TelemetryGuard> {
    let env_filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(log_filter(&config.log_level)));
    let env_filter =
        env_filter.map_err(|e| VoipError::Config(format!("LOG_LEVEL is invalid: {e}")))?;

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_timer(tracing_subscriber::fmt::time::UtcTime::rfc_3339())
        .json();

    let provider = config
        .otlp_endpoint
        .as_deref()
        .map(|endpoint| tracer_provider(service_name, endpoint))
        .transpose()?;
    let otel_layer = provider
        .as_ref()
        .map(|p| tracing_opentelemetry::layer().with_tracer(p.tracer(service_name.to_string())));

    Registry::default()
        .with(env_filter)
        .with(fmt_layer)
        .with(otel_layer)
        .try_init()
        .map_err(|e| VoipError::Internal(format!("telemetry is already initialised: {e}")))?;

    info!(
        service = service_name,
        trace_export = provider.is_some(),
        "telemetry initialised"
    );
    Ok(TelemetryGuard { provider })
}

fn tracer_provider(service_name: &str, endpoint: &str) -> Result<SdkTracerProvider> {
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .with_endpoint(endpoint)
        .build()
        .map_err(|e| VoipError::Config(format!("OTLP_ENDPOINT is invalid: {e}")))?;
    Ok(SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name(service_name.to_string())
                .build(),
        )
        .build())
}

/// Metrics collector. All metric names are prefixed with `voip_` by callers.
#[derive(Clone)]
pub struct Metrics {
    registry: Arc<prometheus::Registry>,
}

impl Metrics {
    /// Create a collector that already exposes the process metrics
    /// (`voip_process_resident_memory_bytes`, CPU, open file descriptors…).
    pub fn new() -> Self {
        let registry = prometheus::Registry::new();
        #[cfg(target_os = "linux")]
        registry
            .register(Box::new(
                prometheus::process_collector::ProcessCollector::new(
                    std::process::id() as i32,
                    "voip",
                ),
            ))
            .expect("process metrics are registered once");
        Self {
            registry: Arc::new(registry),
        }
    }

    /// Register a counter
    pub fn register_counter(&self, name: &str, help: &str) -> prometheus::Counter {
        self.register(prometheus::Counter::new(name, help))
    }

    /// Register a counter with labels
    pub fn register_counter_vec(
        &self,
        name: &str,
        help: &str,
        labels: &[&str],
    ) -> prometheus::CounterVec {
        self.register(prometheus::CounterVec::new(
            prometheus::Opts::new(name, help),
            labels,
        ))
    }

    /// Register a gauge
    pub fn register_gauge(&self, name: &str, help: &str) -> prometheus::Gauge {
        self.register(prometheus::Gauge::new(name, help))
    }

    /// Register a histogram with the default buckets
    pub fn register_histogram(&self, name: &str, help: &str) -> prometheus::Histogram {
        self.register_histogram_with_buckets(name, help, prometheus::DEFAULT_BUCKETS)
    }

    /// Register a histogram with explicit buckets
    pub fn register_histogram_with_buckets(
        &self,
        name: &str,
        help: &str,
        buckets: &[f64],
    ) -> prometheus::Histogram {
        self.register(prometheus::Histogram::with_opts(
            prometheus::HistogramOpts::new(name, help).buckets(buckets.to_vec()),
        ))
    }

    /// Register a histogram with labels
    pub fn register_histogram_vec(
        &self,
        name: &str,
        help: &str,
        labels: &[&str],
    ) -> prometheus::HistogramVec {
        self.register(prometheus::HistogramVec::new(
            prometheus::HistogramOpts::new(name, help),
            labels,
        ))
    }

    /// Names and labels are constants of the code: a failure here is a
    /// programming error, found the first time the service starts.
    fn register<C>(&self, collector: prometheus::Result<C>) -> C
    where
        C: prometheus::core::Collector + Clone + 'static,
    {
        let collector = collector.expect("metric definition is valid");
        self.registry
            .register(Box::new(collector.clone()))
            .expect("metric is registered once");
        collector
    }

    /// Gather all metrics
    pub fn gather(&self) -> Vec<prometheus::proto::MetricFamily> {
        self.registry.gather()
    }

    /// Export metrics in the Prometheus text format
    pub fn export(&self) -> String {
        prometheus::TextEncoder::new()
            .encode_to_string(&self.gather())
            .unwrap_or_else(|error| {
                tracing::error!(%error, "metrics could not be encoded");
                String::new()
            })
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Trace context for distributed tracing
#[derive(Clone)]
pub struct TraceContext {
    trace_id: String,
    span_id: String,
    trace_flags: u8,
}

impl TraceContext {
    /// Create from the current span. The identifiers are all zeros when trace
    /// export is off, which W3C Trace Context defines as "no trace".
    pub fn current() -> Self {
        let context = tracing::Span::current().context();
        let span_context = context.span().span_context().clone();
        Self {
            trace_id: span_context.trace_id().to_string(),
            span_id: span_context.span_id().to_string(),
            trace_flags: span_context.trace_flags().to_u8(),
        }
    }

    /// Create from headers
    pub fn from_headers(headers: &HashMap<String, String>) -> Option<Self> {
        let trace_id = headers.get("x-trace-id")?;
        let span_id = headers.get("x-span-id")?;
        let trace_flags = headers
            .get("x-trace-flags")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        Some(Self {
            trace_id: trace_id.clone(),
            span_id: span_id.clone(),
            trace_flags,
        })
    }

    /// Convert to headers
    pub fn to_headers(&self) -> HashMap<String, String> {
        let mut headers = HashMap::new();
        headers.insert("x-trace-id".to_string(), self.trace_id.clone());
        headers.insert("x-span-id".to_string(), self.span_id.clone());
        headers.insert("x-trace-flags".to_string(), self.trace_flags.to_string());
        headers
    }

    /// Get trace ID
    pub fn trace_id(&self) -> &str {
        &self.trace_id
    }

    /// Get span ID
    pub fn span_id(&self) -> &str {
        &self.span_id
    }
}

/// Common metrics for services
pub struct ServiceMetrics {
    pub requests_total: prometheus::Counter,
    pub requests_duration: prometheus::Histogram,
    pub requests_in_flight: prometheus::Gauge,
    pub errors_total: prometheus::Counter,
}

impl ServiceMetrics {
    /// Create standard service metrics
    pub fn new(service_name: &str, metrics: &Metrics) -> Self {
        let prefix = format!("{}_", service_name.replace('-', "_"));

        Self {
            requests_total: metrics.register_counter(
                &format!("{}requests_total", prefix),
                "Total number of requests",
            ),
            requests_duration: metrics.register_histogram(
                &format!("{}request_duration_seconds", prefix),
                "Request duration in seconds",
            ),
            requests_in_flight: metrics.register_gauge(
                &format!("{}requests_in_flight", prefix),
                "Number of requests currently being processed",
            ),
            errors_total: metrics
                .register_counter(&format!("{}errors_total", prefix), "Total number of errors"),
        }
    }

    /// Record a request
    pub fn record_request(&self, duration_secs: f64, success: bool) {
        self.requests_total.inc();
        self.requests_duration.observe(duration_secs);

        if !success {
            self.errors_total.inc();
        }
    }

    /// Start tracking a request
    pub fn start_request(&self) {
        self.requests_in_flight.inc();
    }

    /// End tracking a request
    pub fn end_request(&self) {
        self.requests_in_flight.dec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_trace_context() {
        let mut headers = HashMap::new();
        headers.insert(
            "x-trace-id".to_string(),
            "12345678901234567890123456789012".to_string(),
        );
        headers.insert("x-span-id".to_string(), "1234567890123456".to_string());
        headers.insert("x-trace-flags".to_string(), "1".to_string());

        let context = TraceContext::from_headers(&headers).unwrap();
        assert_eq!(context.trace_id(), "12345678901234567890123456789012");
        assert_eq!(context.span_id(), "1234567890123456");

        let headers2 = context.to_headers();
        assert_eq!(
            headers2.get("x-trace-id").unwrap(),
            "12345678901234567890123456789012"
        );
    }

    #[test]
    fn test_metrics() {
        let metrics = Metrics::new();
        let counter = metrics.register_counter("test_counter", "Test counter");
        counter.inc();
        assert_eq!(counter.get(), 1.0);
        assert!(metrics.export().contains("test_counter 1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_plain_level_keeps_the_sip_stack_quiet() {
        assert_eq!(log_filter("info"), "info,rvoip=warn");
        assert_eq!(log_filter("error"), "error");
        assert_eq!(log_filter("info,rvoip=debug"), "info,rvoip=debug");
    }

    #[test]
    fn process_memory_is_exported() {
        assert!(Metrics::new()
            .export()
            .contains("voip_process_resident_memory_bytes"));
    }

    #[test]
    fn trace_context_follows_the_current_span() {
        let provider = SdkTracerProvider::builder().build();
        let subscriber = Registry::default()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(TraceContext::current().trace_id(), "0".repeat(32));

            let parent = tracing::info_span!("parent");
            let _parent = parent.enter();
            let outer = TraceContext::current();
            let child = tracing::info_span!("child");
            let _child = child.enter();
            let inner = TraceContext::current();

            assert_ne!(outer.trace_id(), "0".repeat(32));
            assert_eq!(outer.trace_id(), inner.trace_id());
            assert_ne!(outer.span_id(), inner.span_id());
        });
    }
}
