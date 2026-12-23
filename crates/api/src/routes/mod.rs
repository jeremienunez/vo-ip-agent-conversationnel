//! Routes of the API.
//!
//! | File            | Routes                                               |
//! |-----------------|------------------------------------------------------|
//! | `calls`         | `/api/v1/calls`: place, follow, transfer, end        |
//! | `history`       | `/api/v1/history`: call journal                      |
//! | `registrations` | `/api/v1/registrations`: connected phones            |
//! | `users`         | `/api/v1/users`                                      |
//! | `devices`       | `/api/v1/users/:id/devices`, `/api/v1/devices/:id`   |
//! | `system`        | `/health`, `/metrics`, `/info`, `/api/v1/stats`      |
//! | `input`         | Read what the clients send                           |

mod calls;
mod devices;
mod history;
mod input;
mod registrations;
mod system;
mod users;

use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::middleware;
use axum::routing::{delete, get, post};
use axum::Router;

use voip_common::Storage;

use crate::auth::Claims;
use crate::error::ApiError;
use crate::request_metrics::measure;
use crate::server::limit_time;
use crate::AppState;

const MAX_BODY_BYTES: usize = 64 * 1024;

type ApiResult<T> = Result<T, ApiError>;

/// Build the HTTP routes.
pub fn router(state: AppState) -> Router {
    let v1 = Router::new()
        .route("/stats", get(system::stats))
        .route("/calls", get(calls::list).post(calls::create))
        .route("/calls/:id", get(calls::get).delete(calls::end))
        .route("/calls/:id/transfer", post(calls::transfer))
        .route("/history", get(history::list))
        .route("/registrations", get(registrations::list))
        .route("/users", get(users::list).post(users::create))
        .route("/users/:id", get(users::get).delete(users::delete))
        .route(
            "/users/:id/devices",
            get(devices::list).post(devices::create),
        )
        .route("/devices/:id", delete(devices::delete));
    Router::new()
        .route("/health", get(system::health))
        .route("/metrics", get(system::metrics))
        .route("/info", get(system::info))
        .nest("/api/v1", v1)
        .fallback(|| async { ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "unknown route") })
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.request_timeout,
            limit_time,
        ))
        .layer(middleware::from_fn_with_state(
            state.requests.clone(),
            measure,
        ))
        .with_state(state)
}

/// The database, for an administrator.
fn admin_storage<'a>(state: &'a AppState, claims: &Claims) -> ApiResult<&'a Storage> {
    claims.require_admin()?;
    state
        .storage
        .as_ref()
        .ok_or_else(ApiError::database_disabled)
}
