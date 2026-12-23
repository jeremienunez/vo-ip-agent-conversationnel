use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::{json, Value};

use super::ApiResult;
use crate::auth::Claims;
use crate::views::date;
use crate::AppState;

/// Always answers 200 while the API runs: restarting it would not repair a
/// database or a signalling service that is down.
pub async fn health(State(state): State<AppState>) -> Json<Value> {
    let signalling = state.signalling.stats().await.is_ok();
    let postgres = match &state.storage {
        Some(storage) => Some(storage.ping().await.is_ok()),
        None => None,
    };
    let describe = |healthy: bool| if healthy { "healthy" } else { "unhealthy" };
    let healthy = signalling && postgres != Some(false);
    Json(json!({
        "status": if healthy { "healthy" } else { "degraded" },
        "version": voip_common::VERSION,
        "checks": {
            "signalling": describe(signalling),
            "postgres": postgres.map_or("disabled", describe),
        },
    }))
}

pub async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    let format = [(header::CONTENT_TYPE, "text/plain; version=0.0.4")];
    (format, state.metrics.export())
}

pub async fn info() -> Json<Value> {
    Json(json!({ "service": "voip-api", "version": voip_common::VERSION }))
}

/// What the signalling service is doing.
pub async fn stats(State(state): State<AppState>, _: Claims) -> ApiResult<Json<Value>> {
    let stats = state.signalling.stats().await?;
    Ok(Json(json!({
        "active_calls": stats.active_calls,
        "registrations": stats.registrations,
        "media_sessions": stats.media_sessions,
        "signalling_started_at": date(stats.started_at),
    })))
}
