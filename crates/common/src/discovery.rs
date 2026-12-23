//! Service registration with Consul, through its HTTP agent API.

use std::time::Duration;

use serde_json::json;
use tracing::{info, warn};

use crate::errors::{Result, VoipError};
use crate::service::ServiceInfo;

const TIMEOUT: Duration = Duration::from_secs(5);

/// Where other services can reach the registered instance.
#[derive(Debug, Clone)]
pub struct ServiceEndpoint {
    pub host: String,
    pub port: u16,
    /// URL that Consul polls to know whether the instance is healthy.
    pub health_url: Option<String>,
}

/// An active Consul registration.
#[derive(Debug, Clone)]
pub struct ConsulRegistration {
    client: reqwest::Client,
    base_url: String,
    service_id: String,
}

impl ConsulRegistration {
    /// Register `info` on the Consul agent at `consul_addr`
    /// (`host:port` or a full URL).
    pub async fn register(
        consul_addr: &str,
        info: &ServiceInfo,
        endpoint: &ServiceEndpoint,
    ) -> Result<Self> {
        let base_url = if consul_addr.contains("://") {
            consul_addr.trim_end_matches('/').to_string()
        } else {
            format!("http://{consul_addr}")
        };
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(discovery_error)?;
        let service_id = format!("{}-{}", info.name, info.instance_id);

        let mut body = json!({
            "ID": service_id,
            "Name": info.name,
            "Address": endpoint.host,
            "Port": endpoint.port,
            "Meta": {
                "version": info.version,
                "environment": info.environment,
                "hostname": info.hostname,
            },
        });
        if let Some(url) = &endpoint.health_url {
            body["Check"] = json!({
                "HTTP": url,
                "Interval": "10s",
                "Timeout": "3s",
                "DeregisterCriticalServiceAfter": "5m",
            });
        }

        client
            .put(format!("{base_url}/v1/agent/service/register"))
            .json(&body)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(discovery_error)?;

        info!(service_id, "registered with Consul");
        Ok(Self {
            client,
            base_url,
            service_id,
        })
    }

    /// Identifier of this instance in Consul.
    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    /// Remove the registration. A failure is only logged: the health check
    /// makes Consul drop the instance by itself later on.
    pub async fn deregister(&self) {
        let url = format!(
            "{}/v1/agent/service/deregister/{}",
            self.base_url, self.service_id
        );
        let result = self
            .client
            .put(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status);
        if let Err(error) = result {
            warn!(error = %error.without_url(), "Consul deregistration failed");
        }
    }
}

fn discovery_error(error: reqwest::Error) -> VoipError {
    // The URL may embed credentials, so it is left out of the message.
    VoipError::Discovery(error.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, State};
    use axum::http::StatusCode;
    use axum::routing::put;
    use axum::{Json, Router};
    use serde_json::Value;
    use tokio::sync::mpsc;

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await });
        addr.to_string()
    }

    fn endpoint() -> ServiceEndpoint {
        ServiceEndpoint {
            host: "10.0.0.5".into(),
            port: 50051,
            health_url: Some("http://10.0.0.5:9090/health".into()),
        }
    }

    #[tokio::test]
    async fn registers_then_deregisters() {
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, Value)>();
        let router = Router::new()
            .route(
                "/v1/agent/service/register",
                put(
                    |State(tx): State<mpsc::UnboundedSender<(String, Value)>>,
                     Json(body): Json<Value>| async move {
                        tx.send(("register".into(), body)).unwrap();
                    },
                ),
            )
            .route(
                "/v1/agent/service/deregister/:id",
                put(
                    |State(tx): State<mpsc::UnboundedSender<(String, Value)>>,
                     Path(id): Path<String>| async move {
                        tx.send((id, Value::Null)).unwrap();
                    },
                ),
            )
            .with_state(tx);
        let addr = serve(router).await;
        let info = ServiceInfo::new("signalling", "test");

        let registration = ConsulRegistration::register(&addr, &info, &endpoint())
            .await
            .unwrap();
        let (_, body) = rx.recv().await.unwrap();
        assert_eq!(body["Name"], "signalling");
        assert_eq!(body["ID"], registration.service_id());
        assert_eq!(body["Port"], 50051);
        assert_eq!(body["Check"]["HTTP"], "http://10.0.0.5:9090/health");

        registration.deregister().await;
        let (id, _) = rx.recv().await.unwrap();
        assert_eq!(id, registration.service_id());
    }

    #[tokio::test]
    async fn refused_registration_is_an_error() {
        let router = Router::new().route(
            "/v1/agent/service/register",
            put(|| async { StatusCode::FORBIDDEN }),
        );
        let addr = serve(router).await;
        let info = ServiceInfo::new("signalling", "test");
        let error = ConsulRegistration::register(&addr, &info, &endpoint())
            .await
            .unwrap_err();
        assert!(matches!(error, VoipError::Discovery(_)), "{error}");
    }
}
