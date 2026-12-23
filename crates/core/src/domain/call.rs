use time::OffsetDateTime;
use uuid::Uuid;

use super::{Address, CallQuality};

/// Progress of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Initiating,
    Ringing,
    Answered,
    Held,
    Terminated,
    Failed,
}

/// Who started the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallOrigin {
    /// A phone called.
    Phone,
    /// The call was requested through the API.
    Api,
}

/// One party left the call to someone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub by: Address,
    pub to: Address,
}

/// A call, as it is at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: Uuid,
    /// Identifier of the first line in the SIP messages.
    pub sip_call_id: String,
    /// The parties at the start of the call.
    pub caller: Address,
    pub callee: Address,
    pub origin: CallOrigin,
    pub state: CallState,
    pub codec: Option<String>,
    pub started_at: OffsetDateTime,
    pub answered_at: Option<OffsetDateTime>,
    pub ended_at: Option<OffsetDateTime>,
    /// The last transfer.
    pub transfer: Option<Transfer>,
    /// SIP status given to the caller, when nobody answered.
    pub sip_status: Option<u16>,
    pub end_reason: Option<String>,
    pub quality: Option<CallQuality>,
}

/// How a call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEnd {
    /// SIP status for the caller. `None` once the call was answered.
    pub status: Option<u16>,
    pub reason: String,
}

impl CallEnd {
    /// The call was answered, then ended.
    pub fn hang_up(reason: impl Into<String>) -> Self {
        Self {
            status: None,
            reason: reason.into(),
        }
    }

    /// The call was never answered.
    pub fn failure(status: u16, reason: impl Into<String>) -> Self {
        Self {
            status: Some(status),
            reason: reason.into(),
        }
    }

    /// Of two failures, the one that tells the caller the most.
    #[must_use]
    pub fn most_informative(self, other: Self) -> Self {
        let rank = |end: &Self| match end.status {
            Some(600..) => 0,
            Some(486) => 1,
            Some(408 | 480) => 3,
            Some(400..=499) => 2,
            _ => 4,
        };
        if rank(&other) < rank(&self) {
            other
        } else {
            self
        }
    }
}

impl Call {
    pub fn new(
        id: Uuid,
        sip_call_id: String,
        caller: Address,
        callee: Address,
        origin: CallOrigin,
    ) -> Self {
        Self {
            id,
            sip_call_id,
            caller,
            callee,
            origin,
            state: CallState::Initiating,
            codec: None,
            started_at: OffsetDateTime::now_utc(),
            answered_at: None,
            ended_at: None,
            transfer: None,
            sip_status: None,
            end_reason: None,
            quality: None,
        }
    }

    /// Result kept in the journal and counted in the metrics.
    pub fn outcome(&self) -> &'static str {
        match (self.ended_at, self.answered_at, self.sip_status) {
            (None, ..) => "in_progress",
            (_, Some(_), _) => "completed",
            (_, _, Some(486 | 600)) => "busy",
            (_, _, Some(487)) => "cancelled",
            (_, _, Some(408 | 480)) => "no_answer",
            (_, _, Some(403 | 603)) => "rejected",
            _ => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_informative_refusal_wins() {
        let pick = |statuses: &[u16]| {
            statuses
                .iter()
                .map(|status| CallEnd::failure(*status, ""))
                .reduce(CallEnd::most_informative)
                .unwrap()
                .status
                .unwrap()
        };
        assert_eq!(pick(&[480, 486]), 486);
        assert_eq!(pick(&[486, 480, 503]), 486);
        assert_eq!(pick(&[503, 488]), 488);
        assert_eq!(pick(&[486, 603]), 603);
        assert_eq!(pick(&[503]), 503);
    }

    #[test]
    fn unanswered_calls_are_classified_by_status() {
        let mut call = Call::new(
            Uuid::nil(),
            String::new(),
            Address::new("a", "h"),
            Address::new("b", "h"),
            CallOrigin::Phone,
        );
        assert_eq!(call.outcome(), "in_progress");
        call.ended_at = Some(OffsetDateTime::now_utc());
        for (status, expected) in [
            (486, "busy"),
            (487, "cancelled"),
            (480, "no_answer"),
            (603, "rejected"),
            (503, "failed"),
        ] {
            call.sip_status = Some(status);
            assert_eq!(call.outcome(), expected);
        }
        call.answered_at = Some(OffsetDateTime::now_utc());
        assert_eq!(call.outcome(), "completed");
    }
}
