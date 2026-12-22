//! PostgreSQL persistence: users, SIP devices and the call journal.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::FromRow;
use uuid::Uuid;

use crate::digest;
use crate::errors::{Result, VoipError};
use crate::types::PageRequest;

const MAX_CONNECTIONS: u32 = 10;
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// A person allowed to use the platform.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: Option<String>,
    pub role: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Data needed to create a [`User`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUser {
    pub email: String,
    pub display_name: Option<String>,
    /// `admin` or `agent` (default).
    pub role: Option<String>,
}

/// A SIP terminal. The digest secret is deliberately not part of this type.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Device {
    pub id: Uuid,
    pub user_id: Uuid,
    pub auth_username: String,
    pub realm: String,
    #[sqlx(rename = "type")]
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

/// Data needed to create a [`Device`].
#[derive(Clone)]
pub struct NewDevice {
    pub user_id: Uuid,
    pub username: String,
    pub realm: String,
    pub password: String,
    /// `softphone` (default), `ip_phone` or `gateway`.
    pub kind: Option<String>,
}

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

/// Handle on the database. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Storage {
    pool: PgPool,
}

impl Storage {
    /// Connect and bring the schema up to date.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect(url)
            .await?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .map_err(|e| VoipError::Internal(format!("database migration failed: {e}")))?;
        Ok(Self { pool })
    }

    /// Check that the database answers.
    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Close every connection.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    pub async fn create_user(&self, new: NewUser) -> Result<User> {
        let email = new.email.trim();
        if email.len() > 254 || !email.contains('@') {
            return Err(VoipError::Validation("email is invalid".into()));
        }
        let role = one_of("role", new.role, "agent", &["admin", "agent"])?;
        sqlx::query_as(
            "INSERT INTO users (id, email, display_name, role) VALUES ($1, $2, $3, $4)
             RETURNING *",
        )
        .bind(Uuid::now_v7())
        .bind(email)
        .bind(new.display_name)
        .bind(role)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| constraint_error(e, "a user with this email already exists"))
    }

    pub async fn get_user(&self, id: Uuid) -> Result<User> {
        sqlx::query_as("SELECT * FROM users WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| VoipError::NotFound(format!("user {id}")))
    }

    pub async fn list_users(&self, page: &PageRequest) -> Result<(Vec<User>, u64)> {
        let users = sqlx::query_as("SELECT * FROM users ORDER BY id LIMIT $1 OFFSET $2")
            .bind(i64::from(page.limit()))
            .bind(i64::from(page.offset()))
            .fetch_all(&self.pool)
            .await?;
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok((users, total.unsigned_abs()))
    }

    /// Delete a user and, by cascade, their devices.
    pub async fn delete_user(&self, id: Uuid) -> Result<()> {
        let result = sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        found(result.rows_affected(), || format!("user {id}"))
    }

    pub async fn create_device(&self, new: NewDevice) -> Result<Device> {
        validate_sip_username(&new.username)?;
        if new.password.chars().count() < 8 {
            return Err(VoipError::Validation(
                "password must have at least 8 characters".into(),
            ));
        }
        let kind = one_of(
            "type",
            new.kind,
            "softphone",
            &["softphone", "ip_phone", "gateway"],
        )?;
        sqlx::query_as(
            "INSERT INTO devices (id, user_id, auth_username, realm, auth_ha1, type)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, user_id, auth_username, realm, type, status, created_at",
        )
        .bind(Uuid::now_v7())
        .bind(new.user_id)
        .bind(&new.username)
        .bind(&new.realm)
        .bind(digest::ha1(&new.username, &new.realm, &new.password))
        .bind(kind)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| constraint_error(e, "a device with this username already exists"))
    }

    pub async fn list_devices(&self, user_id: Uuid) -> Result<Vec<Device>> {
        Ok(sqlx::query_as(
            "SELECT id, user_id, auth_username, realm, type, status, created_at
             FROM devices WHERE user_id = $1 ORDER BY id",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_device(&self, id: Uuid) -> Result<()> {
        let result = sqlx::query("DELETE FROM devices WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        found(result.rows_affected(), || format!("device {id}"))
    }

    /// Digest secret of an active device owned by an active user.
    pub async fn find_device_ha1(&self, username: &str, realm: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT d.auth_ha1 FROM devices d JOIN users u ON u.id = d.user_id
             WHERE d.auth_username = $1 AND d.realm = $2
               AND d.status = 'active' AND u.status = 'active'",
        )
        .bind(username)
        .bind(realm)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Insert or update a call in the journal.
    pub async fn save_call(&self, call: &CallRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO call_sessions (
                 id, sip_call_id, node, caller, callee, direction, codec, started_at,
                 answered_at, ended_at, outcome, sip_status, end_reason,
                 packet_loss_percent, jitter_ms, mos)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
             ON CONFLICT (id) DO UPDATE SET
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

/// Accept only the characters that need no escaping in a SIP URI user part and
/// cannot break the `username:realm:password` digest input.
pub fn validate_sip_username(username: &str) -> Result<()> {
    let valid = !username.is_empty()
        && username.len() <= 64
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'));
    if valid {
        Ok(())
    } else {
        Err(VoipError::Validation(
            "SIP username must be 1 to 64 letters, digits, '-', '_', '.' or '+'".into(),
        ))
    }
}

fn one_of(field: &str, value: Option<String>, default: &str, allowed: &[&str]) -> Result<String> {
    let value = value.unwrap_or_else(|| default.to_string());
    if allowed.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(VoipError::Validation(format!(
            "{field} must be one of: {}",
            allowed.join(", ")
        )))
    }
}

fn found(rows: u64, what: impl FnOnce() -> String) -> Result<()> {
    if rows == 0 {
        Err(VoipError::NotFound(what()))
    } else {
        Ok(())
    }
}

fn constraint_error(error: sqlx::Error, duplicate: &str) -> VoipError {
    match error.as_database_error() {
        Some(db) if db.is_unique_violation() => VoipError::AlreadyExists(duplicate.to_string()),
        Some(db) if db.is_foreign_key_violation() => VoipError::NotFound("user".to_string()),
        _ => error.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sip_usernames_are_restricted_to_safe_characters() {
        for valid in ["alice", "1001", "+33123456789", "a.b-c_d"] {
            assert!(validate_sip_username(valid).is_ok(), "{valid}");
        }
        for invalid in ["", "a b", "a:b", "a@b", "é", "a\"b", &"x".repeat(65)] {
            assert!(validate_sip_username(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn enumerations_fall_back_to_their_default() {
        assert_eq!(one_of("role", None, "agent", &["agent"]).unwrap(), "agent");
        assert!(one_of("role", Some("root".into()), "agent", &["agent"]).is_err());
    }
}
