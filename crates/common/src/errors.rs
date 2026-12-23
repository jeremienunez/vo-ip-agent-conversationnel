//! Errors of the services, and how the clients see them.

use thiserror::Error;
use tonic::Status;

pub type Result<T> = std::result::Result<T, VoipError>;

/// Everything that can go wrong in a service.
#[derive(Debug, Error)]
pub enum VoipError {
    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Service discovery error: {0}")]
    Discovery(String),

    /// The client did not prove who they are.
    #[error("Authentication failed: {0}")]
    Auth(String),

    #[error("Validation error: {0}")]
    Validation(String),

    /// A call was refused, with a status that comes from SIP.
    #[error("SIP error: code={code}, reason={reason}")]
    Sip { code: u16, reason: String },

    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("gRPC error: {0}")]
    Grpc(Box<Status>),

    #[error("NATS error: {0}")]
    Nats(Box<dyn std::error::Error + Send + Sync>),

    #[error("Metrics error: {0}")]
    Metrics(#[from] prometheus::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Resource already exists: {0}")]
    AlreadyExists(String),

    /// The request makes no sense at this moment.
    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Service unavailable: {0}")]
    Unavailable(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<Status> for VoipError {
    fn from(status: Status) -> Self {
        Self::Grpc(Box::new(status))
    }
}

impl From<VoipError> for Status {
    fn from(error: VoipError) -> Self {
        error.to_status()
    }
}

impl VoipError {
    /// Status for a gRPC client.
    pub fn to_status(&self) -> Status {
        match self {
            Self::Config(message) | Self::Validation(message) => Status::invalid_argument(message),
            Self::Auth(message) => Status::unauthenticated(message),
            Self::NotFound(message) => Status::not_found(message),
            Self::AlreadyExists(message) => Status::already_exists(message),
            Self::Conflict(message) => Status::aborted(message),
            Self::Unavailable(message) => Status::unavailable(message),
            Self::Grpc(status) => Status::clone(status),
            Self::Sip { code, reason } => match code {
                403 => Status::permission_denied(reason),
                404 => Status::not_found(reason),
                480 | 486 => Status::failed_precondition(reason),
                _ => Status::internal(self.to_string()),
            },
            _ => Status::internal(self.to_string()),
        }
    }

    /// Status for an HTTP client.
    pub fn to_http_status(&self) -> u16 {
        match self {
            Self::Config(_) | Self::Validation(_) => 400,
            Self::Auth(_) => 401,
            Self::NotFound(_) => 404,
            Self::AlreadyExists(_) | Self::Conflict(_) => 409,
            Self::Unavailable(_) => 503,
            // SIP statuses are not HTTP statuses, even when they look alike.
            Self::Sip { code, .. } => match code {
                403 => 403,
                404 => 404,
                480 | 486 => 409,
                _ => 502,
            },
            _ => 500,
        }
    }

    /// Stable identifier of the kind of error, for the clients and the logs.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Config(_) => "CONFIG_ERROR",
            Self::Discovery(_) => "DISCOVERY_ERROR",
            Self::Auth(_) => "AUTH_FAILED",
            Self::Validation(_) => "VALIDATION_ERROR",
            Self::Sip { .. } => "SIP_ERROR",
            Self::Database(_) => "DATABASE_ERROR",
            Self::Grpc(_) => "GRPC_ERROR",
            Self::Nats(_) => "NATS_ERROR",
            Self::Metrics(_) => "METRICS_ERROR",
            Self::Io(_) => "IO_ERROR",
            Self::NotFound(_) => "NOT_FOUND",
            Self::AlreadyExists(_) => "ALREADY_EXISTS",
            Self::Conflict(_) => "CONFLICT",
            Self::Unavailable(_) => "SERVICE_UNAVAILABLE",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }
}

#[cfg(test)]
mod tests {
    use tonic::Code;

    use super::*;

    #[test]
    fn errors_are_translated_for_each_kind_of_client() {
        for (error, code, http, grpc) in [
            (
                VoipError::Validation("x".into()),
                "VALIDATION_ERROR",
                400,
                Code::InvalidArgument,
            ),
            (
                VoipError::Auth("x".into()),
                "AUTH_FAILED",
                401,
                Code::Unauthenticated,
            ),
            (
                VoipError::NotFound("x".into()),
                "NOT_FOUND",
                404,
                Code::NotFound,
            ),
            (
                VoipError::Conflict("x".into()),
                "CONFLICT",
                409,
                Code::Aborted,
            ),
        ] {
            assert_eq!(error.error_code(), code);
            assert_eq!(error.to_http_status(), http);
            assert_eq!(error.to_status().code(), grpc);
        }
    }

    #[test]
    fn sip_statuses_are_translated() {
        let sip = |code| VoipError::Sip {
            code,
            reason: "x".into(),
        };
        assert_eq!(sip(480).to_http_status(), 409);
        assert_eq!(sip(603).to_http_status(), 502);
        assert_eq!(sip(404).to_status().code(), Code::NotFound);
        assert_eq!(sip(480).to_status().code(), Code::FailedPrecondition);
    }
}
