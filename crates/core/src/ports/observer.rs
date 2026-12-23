use crate::domain::{Call, Phone};

/// What happened to a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEvent {
    Started,
    Ringing,
    Answered,
    Held,
    Resumed,
    Transferred,
    /// It was answered, and is over.
    Ended,
    /// It was never answered.
    Failed,
}

/// What happened to a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationEvent {
    Registered,
    Expired,
}

/// Something worth telling.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    Call(CallEvent, Box<Call>),
    Registration(RegistrationEvent, Phone),
}

/// Told about everything that happens: metrics, journal, events... Must return
/// at once.
pub trait Observer: Send + Sync {
    fn notify(&self, notice: &Notice);
}
