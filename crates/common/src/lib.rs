//! Common types, utilities, and proto definitions for VoIP microservices

pub mod env;
pub mod errors;
pub mod events;
pub mod telemetry;
pub mod types;

/// Generated gRPC contracts.
// The generated code is not ours to lint.
#[allow(clippy::all)]
pub mod proto {
    pub mod common {
        tonic::include_proto!("voip.common");
    }

    pub mod sip {
        tonic::include_proto!("voip.sip");
    }

    pub mod media {
        tonic::include_proto!("voip.media");
    }

    pub mod routing {
        tonic::include_proto!("voip.routing");
    }

    pub mod provisioning {
        tonic::include_proto!("voip.provisioning");
    }

    pub mod auth {
        tonic::include_proto!("voip.auth");
    }

    pub mod monitoring {
        tonic::include_proto!("voip.monitoring");
    }
}

// Re-export commonly used types
pub use env::Env;
pub use errors::{Result, VoipError};
pub use events::{EventBus, EventHandler};
pub use telemetry::{init_telemetry, Metrics, TelemetryGuard, TraceContext};
pub use types::{CallId, ServiceConfig, ServiceInfo};

// Version information
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SERVICE_PREFIX: &str = "voip";

/// What a running service shares with the rest of the platform.
pub struct ServiceContext {
    pub info: ServiceInfo,
    pub metrics: Metrics,
    /// Present when `NATS_URL` is set.
    pub events: Option<EventBus>,
}

/// Connect a service to the backends its configuration names.
///
/// A backend that is configured but unreachable is an error: starting without
/// it would silently lose events or call records.
pub async fn init_service(config: &ServiceConfig) -> Result<ServiceContext> {
    let info = ServiceInfo::new(&config.name, &config.version);

    let events = match &config.nats_url {
        Some(url) => Some(EventBus::connect(url).await?.with_service_name(&info.name)),
        None => None,
    };

    tracing::info!(
        service = %info.name,
        version = %info.version,
        instance_id = %info.instance_id,
        nats = events.is_some(),
        "service initialised"
    );
    Ok(ServiceContext {
        info,
        metrics: Metrics::new(),
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version() {
        assert!(!VERSION.is_empty());
        assert_eq!(SERVICE_PREFIX, "voip");
    }

    #[tokio::test]
    async fn service_starts_without_optional_backends() {
        let context = init_service(&ServiceConfig::default()).await.unwrap();
        assert!(context.events.is_none());
    }

    #[tokio::test]
    async fn configured_but_unreachable_backend_is_an_error() {
        let config = ServiceConfig {
            // Port 9 (discard) is not served on the loopback interface.
            nats_url: Some("nats://127.0.0.1:9".into()),
            ..Default::default()
        };
        assert!(init_service(&config).await.is_err());
    }
}
