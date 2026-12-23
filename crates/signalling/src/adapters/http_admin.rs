//! `/health` and `/metrics` of the signalling service.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use voip_common::{EventBus, Metrics, Storage};

/// What the administration endpoints look at.
pub struct AdminState {
    pub metrics: Metrics,
    pub events: Option<EventBus>,
    pub storage: Option<Storage>,
}

/// Build the HTTP routes.
pub fn router(state: AdminState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .with_state(Arc::new(state))
}

/// Calls keep working without the database or NATS, so their failure is
/// reported as `degraded` and not as an error that would restart the service.
async fn health(State(state): State<Arc<AdminState>>) -> impl IntoResponse {
    let postgres = match &state.storage {
        Some(storage) => Some(storage.ping().await.is_ok()),
        None => None,
    };
    let nats = state.events.as_ref().map(EventBus::is_connected);
    let healthy = postgres != Some(false) && nats != Some(false);
    let describe = |check: Option<bool>| match check {
        None => "disabled",
        Some(true) => "healthy",
        Some(false) => "unhealthy",
    };
    let body = json!({
        "status": if healthy { "healthy" } else { "degraded" },
        "version": voip_common::VERSION,
        "checks": { "postgres": describe(postgres), "nats": describe(nats) },
    });
    (StatusCode::OK, Json(body))
}

async fn metrics(State(state): State<Arc<AdminState>>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        state.metrics.export(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn get(uri: &str) -> (StatusCode, String) {
        let app = router(AdminState {
            metrics: Metrics::new().unwrap(),
            events: None,
            storage: None,
        });
        let response = app
            .oneshot(Request::get(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn health_tells_disabled_backends_from_broken_ones() {
        let (status, body) = get("/health").await;
        assert_eq!(status, StatusCode::OK);
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["status"], "healthy");
        assert_eq!(body["checks"]["postgres"], "disabled");
    }

    #[tokio::test]
    async fn metrics_are_served_as_prometheus_text() {
        let (status, body) = get("/metrics").await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("# TYPE"));
    }
}
