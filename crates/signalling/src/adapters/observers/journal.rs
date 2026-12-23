use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::sleep;
use tracing::{error, warn};

use voip_common::storage::CallRecord;
use voip_common::{Metrics, Result, Storage};
use voip_core::domain::{Call, CallOrigin};
use voip_core::ports::{CallEvent, Notice, Observer};

use super::Backlog;

const ATTEMPTS: u32 = 5;

/// Writes the calls in the database.
pub struct CallJournal {
    /// Name of this instance of the service.
    node: String,
    backlog: Backlog<CallRecord>,
}

impl CallJournal {
    pub fn new(storage: Storage, node: String, metrics: &Metrics) -> Result<Self> {
        let lost = metrics.register_counter(
            "voip_call_journal_errors_total",
            "Call records that could not be written to the database",
        )?;
        // One after the other: the states of a call must be written in order.
        let backlog = Backlog::new(|mut records: UnboundedReceiver<CallRecord>| async move {
            while let Some(record) = records.recv().await {
                if !write(&storage, &record).await {
                    lost.inc();
                }
            }
        });
        Ok(Self { node, backlog })
    }

    /// Wait until everything is written, at most `limit`.
    pub async fn finish(&self, limit: Duration) {
        self.backlog.finish(limit).await;
    }

    fn record(&self, call: &Call) -> CallRecord {
        let quality = call.quality.filter(|_| call.answered_at.is_some());
        CallRecord {
            id: call.id,
            sip_call_id: call.sip_call_id.clone(),
            node: self.node.clone(),
            caller: call.caller.to_string(),
            callee: call.callee.to_string(),
            direction: match call.origin {
                CallOrigin::Phone => "inbound".into(),
                CallOrigin::Api => "outbound".into(),
            },
            transferred_to: call.transfer.as_ref().map(|t| t.to.to_string()),
            codec: call.codec.clone(),
            started_at: call.started_at,
            answered_at: call.answered_at,
            ended_at: call.ended_at,
            outcome: call.outcome().to_string(),
            sip_status: call.sip_status.map(i32::from),
            end_reason: call.end_reason.clone(),
            packet_loss_percent: quality.map(|quality| quality.packet_loss_percent()),
            jitter_ms: quality.map(|quality| quality.jitter_ms()),
            mos: quality.and_then(|quality| quality.mos()),
        }
    }
}

impl Observer for CallJournal {
    fn notify(&self, notice: &Notice) {
        // Ringing and holds are not worth a write.
        if let Notice::Call(
            CallEvent::Started
            | CallEvent::Answered
            | CallEvent::Transferred
            | CallEvent::Ended
            | CallEvent::Failed,
            call,
        ) = notice
        {
            self.backlog.push(self.record(call));
        }
    }
}

/// Insist a little: the database may only be restarting.
async fn write(storage: &Storage, record: &CallRecord) -> bool {
    for attempt in 1..=ATTEMPTS {
        match storage.save_call(record).await {
            Ok(()) => return true,
            Err(error) if attempt == ATTEMPTS => {
                error!(%error, call_id = %record.id, outcome = record.outcome, "call record lost");
            }
            Err(error) => {
                warn!(%error, call_id = %record.id, attempt, "call record not written, retrying");
                sleep(Duration::from_millis(200) * 2_u32.pow(attempt)).await;
            }
        }
    }
    false
}
