//! Start and stop of a service.

use time::OffsetDateTime;
use uuid::Uuid;

use crate::config::ServiceConfig;
use crate::errors::Result;
use crate::{EventBus, Metrics, Storage, VERSION};

/// Identity of a running service.
#[derive(Debug, Clone)]
pub struct ServiceInfo {
    pub name: String,
    pub version: String,
    pub instance_id: Uuid,
    pub started_at: OffsetDateTime,
    pub environment: String,
    pub hostname: String,
}

impl ServiceInfo {
    pub fn new(name: &str, environment: &str) -> Self {
        let hostname = hostname::get().map(|name| name.to_string_lossy().into_owned());
        Self {
            name: name.to_string(),
            version: VERSION.to_string(),
            instance_id: Uuid::new_v4(),
            started_at: OffsetDateTime::now_utc(),
            environment: environment.to_string(),
            hostname: hostname.unwrap_or_else(|_| "unknown".to_string()),
        }
    }
}

/// What a running service shares with the rest of the platform.
pub struct ServiceContext {
    pub info: ServiceInfo,
    pub metrics: Metrics,
    /// Present when `NATS_URL` is set.
    pub events: Option<EventBus>,
    /// Present when `DATABASE_URL` is set.
    pub storage: Option<Storage>,
}

/// Connect a service to the backends its configuration names.
///
/// A backend that is configured but unreachable is an error: starting without
/// it would silently lose events or call records.
pub async fn init_service(config: &ServiceConfig) -> Result<ServiceContext> {
    let info = ServiceInfo::new(&config.name, &config.environment);
    let events = match &config.nats_url {
        Some(url) => Some(EventBus::connect(url).await?),
        None => None,
    };
    let storage = match &config.postgres_url {
        Some(url) => Some(Storage::connect(url).await?),
        None => None,
    };

    tracing::info!(
        service = %info.name,
        version = %info.version,
        instance_id = %info.instance_id,
        nats = events.is_some(),
        postgres = storage.is_some(),
        "service initialised"
    );
    Ok(ServiceContext {
        info,
        metrics: Metrics::new()?,
        events,
        storage,
    })
}

/// Resolve when the process is asked to stop (Ctrl+C or SIGTERM).
pub async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    tracing::info!("stop requested");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Env;

    #[tokio::test]
    async fn a_service_starts_without_optional_backends() {
        let config = ServiceConfig::from_env(&Env::from_pairs::<&str, &str>([]), "test");
        let context = init_service(&config).await.unwrap();
        assert_eq!(context.info.name, "test");
        assert!(context.events.is_none());
        assert!(context.storage.is_none());
    }

    #[tokio::test]
    async fn a_configured_but_unreachable_backend_is_an_error() {
        // Port 9 (discard) is not served on the loopback interface.
        let env = Env::from_pairs([("NATS_URL", "nats://127.0.0.1:9")]);
        let config = ServiceConfig::from_env(&env, "test");
        assert!(init_service(&config).await.is_err());
    }
}
