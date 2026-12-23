//! The call journal.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use uuid::Uuid;

use super::Storage;
use crate::errors::{Result, VoipError};
use crate::paging::PageRequest;

/// One row of the call journal.
#[derive(Debug, Clone, PartialEq, Serialize, FromRow)]
pub struct CallRecord {
    pub id: Uuid,
    pub sip_call_id: String,
    #[serde(skip)]
    pub node: String,
    pub caller: String,
    pub callee: String,
    pub direction: String,
    /// Who took the place of a party, after a transfer.
    pub transferred_to: Option<String>,
    pub codec: Option<String>,
    pub started_at: DateTime<Utc>,
    pub answered_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub outcome: String,
    pub sip_status: Option<i32>,
    pub end_reason: Option<String>,
    pub packet_loss_percent: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub mos: Option<f64>,
}

impl Storage {
    /// Insert or update a call in the journal.
    pub async fn save_call(&self, call: &CallRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO call_sessions (
                 id, sip_call_id, node, caller, callee, direction, transferred_to, codec,
                 started_at, answered_at, ended_at, outcome, sip_status, end_reason,
                 packet_loss_percent, jitter_ms, mos)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
             ON CONFLICT (id) DO UPDATE SET
                 transferred_to = EXCLUDED.transferred_to,
                 codec = EXCLUDED.codec,
                 answered_at = EXCLUDED.answered_at,
                 ended_at = EXCLUDED.ended_at,
                 outcome = EXCLUDED.outcome,
                 sip_status = EXCLUDED.sip_status,
                 end_reason = EXCLUDED.end_reason,
                 packet_loss_percent = EXCLUDED.packet_loss_percent,
                 jitter_ms = EXCLUDED.jitter_ms,
                 mos = EXCLUDED.mos",
        )
        .bind(call.id)
        .bind(&call.sip_call_id)
        .bind(&call.node)
        .bind(&call.caller)
        .bind(&call.callee)
        .bind(&call.direction)
        .bind(&call.transferred_to)
        .bind(&call.codec)
        .bind(call.started_at)
        .bind(call.answered_at)
        .bind(call.ended_at)
        .bind(&call.outcome)
        .bind(call.sip_status)
        .bind(&call.end_reason)
        .bind(call.packet_loss_percent)
        .bind(call.jitter_ms)
        .bind(call.mos)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Close the calls that `node` left open when it last stopped abruptly.
    /// Returns how many were closed.
    pub async fn close_interrupted_calls(&self, node: &str) -> Result<u64> {
        let result = sqlx::query(
            "UPDATE call_sessions
             SET ended_at = now(), outcome = 'interrupted', end_reason = 'service restarted'
             WHERE node = $1 AND ended_at IS NULL",
        )
        .bind(node)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn get_call(&self, id: Uuid) -> Result<CallRecord> {
        sqlx::query_as("SELECT * FROM call_sessions WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| VoipError::NotFound(format!("call {id}")))
    }

    /// Call journal, most recent first.
    pub async fn list_calls(&self, page: &PageRequest) -> Result<(Vec<CallRecord>, u64)> {
        let calls = sqlx::query_as(
            "SELECT * FROM call_sessions ORDER BY started_at DESC, id LIMIT $1 OFFSET $2",
        )
        .bind(i64::from(page.limit()))
        .bind(i64::from(page.offset()))
        .fetch_all(&self.pool)
        .await?;
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM call_sessions")
            .fetch_one(&self.pool)
            .await?;
        Ok((calls, total.unsigned_abs()))
    }
}
