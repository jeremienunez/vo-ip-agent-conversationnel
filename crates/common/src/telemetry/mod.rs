//! Logs, traces and metrics shared by every service.
//!
//! | File      | Role                                                 |
//! |-----------|------------------------------------------------------|
//! | `metrics` | Prometheus registry, and what every service measures |

mod metrics;

use opentelemetry::trace::{TraceContextExt, TracerProvider as _};
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::trace::SdkTracerProvider;
use opentelemetry_sdk::Resource;
use tracing::info;
use tracing_opentelemetry::OpenTelemetrySpanExt;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Registry};

use crate::config::ServiceConfig;
use crate::errors::{Result, VoipError};

pub use metrics::Metrics;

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
    let env_filter =
        EnvFilter::try_from_default_env().or_else(|_| EnvFilter::try_new(&config.log_level));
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

/// Identifier of the current trace. It is all zeros when trace export is off,
/// which W3C Trace Context defines as "no trace".
pub fn current_trace_id() -> String {
    let context = tracing::Span::current().context();
    context.span().span_context().trace_id().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trace_identifier_follows_the_current_span() {
        let provider = SdkTracerProvider::builder().build();
        let subscriber = Registry::default()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(current_trace_id(), "0".repeat(32));

            let parent = tracing::info_span!("parent");
            let _parent = parent.enter();
            let outer = current_trace_id();
            let child = tracing::info_span!("child");
            let _child = child.enter();

            assert_ne!(outer, "0".repeat(32));
            assert_eq!(outer, current_trace_id());
        });
    }
}
