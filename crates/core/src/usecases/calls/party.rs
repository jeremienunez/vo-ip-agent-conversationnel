use std::sync::Arc;

use crate::domain::Address;
use crate::ports::{LineId, MediaGateway, MediaId};

/// Place of someone in a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Caller = 0,
    Callee = 1,
}

impl Side {
    pub const BOTH: [Self; 2] = [Self::Caller, Self::Callee];

    pub fn other(self) -> Self {
        match self {
            Self::Caller => Self::Callee,
            Self::Callee => Self::Caller,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Callee => "callee",
        }
    }
}

/// Someone on the phone.
pub(super) struct Party {
    pub address: Address,
    pub line: LineId,
    pub audio: Audio,
    /// Their phone was told that the other party does not listen.
    pub on_hold: bool,
}

/// The audio of one party, closed when it is dropped.
pub(super) struct Audio {
    id: MediaId,
    gateway: Arc<dyn MediaGateway>,
}

impl Audio {
    pub fn new(id: MediaId, gateway: Arc<dyn MediaGateway>) -> Self {
        Self { id, gateway }
    }

    pub fn id(&self) -> MediaId {
        self.id
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.gateway.close(self.id);
    }
}
