//! Settings shared by every service.

use crate::env::Env;

/// Name of the service, and the backends it uses. A backend that is not
/// configured is not used.
///
/// `Debug` is not derived because the URLs can embed credentials.
#[derive(Clone)]
pub struct ServiceConfig {
    pub name: String,
    /// `dev`, `staging`, `prod`...
    pub environment: String,
    /// `trace`, `debug`, `info`, `warn` or `error`.
    pub log_level: String,
    pub nats_url: Option<String>,
    pub postgres_url: Option<String>,
    pub consul_addr: Option<String>,
    /// OpenTelemetry collector.
    pub otlp_endpoint: Option<String>,
}

impl ServiceConfig {
    /// Read the settings from environment variables.
    pub fn from_env(env: &Env, default_name: &str) -> Self {
        let or = |name, default: &str| env.get(name).unwrap_or_else(|| default.to_string());
        Self {
            name: or("SERVICE_NAME", default_name),
            environment: or("ENVIRONMENT", "dev"),
            log_level: or("LOG_LEVEL", "info"),
            nats_url: env.get("NATS_URL"),
            postgres_url: env.get("DATABASE_URL"),
            consul_addr: env.get("CONSUL_ADDR"),
            otlp_endpoint: env.get("OTLP_ENDPOINT"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_backends_are_off_by_default() {
        let config = ServiceConfig::from_env(&Env::from_pairs([("LOG_LEVEL", "debug")]), "api");
        assert_eq!(config.name, "api");
        assert_eq!(config.log_level, "debug");
        assert!(config.nats_url.is_none());
        assert!(config.postgres_url.is_none());
        assert!(config.consul_addr.is_none());
    }
}
