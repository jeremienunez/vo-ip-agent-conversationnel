//! Errors as seen by the clients of the API.

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use tracing::error;

use voip_common::VoipError;

/// `{"error": {"code": "NOT_FOUND", "message": "…"}}`
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn unauthenticated(message: &str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "AUTH_FAILED", message)
    }

    pub fn forbidden(message: &str) -> Self {
        Self::new(StatusCode::FORBIDDEN, "UNAUTHORIZED", message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "VALIDATION_ERROR", message)
    }

    pub fn database_disabled() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "this feature needs a database: set DATABASE_URL",
        )
    }
}

impl From<VoipError> for ApiError {
    fn from(error: VoipError) -> Self {
        if let VoipError::Grpc(status) = error {
            return Self::from(*status);
        }
        let status = StatusCode::from_u16(error.to_http_status())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        if status.is_server_error() {
            // The details can describe the infrastructure: they go to the
            // logs, not to the client.
            error!(%error, code = error.error_code(), "request failed");
            return Self::new(status, error.error_code(), "internal error");
        }
        Self::new(status, error.error_code(), error.to_string())
    }
}

impl From<tonic::Status> for ApiError {
    fn from(status: tonic::Status) -> Self {
        use tonic::Code;
        let (http, code) = match status.code() {
            Code::NotFound => (StatusCode::NOT_FOUND, "NOT_FOUND"),
            Code::InvalidArgument => (StatusCode::BAD_REQUEST, "VALIDATION_ERROR"),
            Code::FailedPrecondition => (StatusCode::CONFLICT, "NOT_REACHABLE"),
            Code::Aborted => (StatusCode::CONFLICT, "CONFLICT"),
            Code::PermissionDenied => (StatusCode::FORBIDDEN, "UNAUTHORIZED"),
            code => {
                error!(
                    ?code,
                    message = status.message(),
                    "signalling request failed"
                );
                return Self::new(
                    StatusCode::BAD_GATEWAY,
                    "SIGNALLING_UNAVAILABLE",
                    "the signalling service did not answer",
                );
            }
        };
        Self::new(http, code, status.message())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({ "error": { "code": self.code, "message": self.message } }));
        if self.status == StatusCode::UNAUTHORIZED {
            return (self.status, [(header::WWW_AUTHENTICATE, "Bearer")], body).into_response();
        }
        (self.status, body).into_response()
    }
}
