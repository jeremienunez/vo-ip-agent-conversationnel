use thiserror::Error;
use uuid::Uuid;

/// Why a request on calls could not be satisfied.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    #[error("call {0}")]
    UnknownCall(Uuid),
    /// Nobody can be reached at this address. `status` is the SIP status that
    /// a phone would receive.
    #[error("{reason}")]
    Unreachable { status: u16, reason: String },
    /// The call is not at a stage where this makes sense.
    #[error("{0}")]
    WrongStage(&'static str),
    #[error("the service is stopping")]
    Stopping,
}
