//! PostgreSQL persistence. One file per subject, each with its table:
//!
//! | File      | Table           |
//! |-----------|-----------------|
//! | `users`   | `users`         |
//! | `devices` | `devices`       |
//! | `calls`   | `call_sessions` |

mod calls;
mod devices;
mod users;

use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};

use crate::errors::{Result, VoipError};

pub use calls::CallRecord;
pub use devices::{validate_sip_username, Device, NewDevice};
pub use users::{NewUser, User};

const MAX_CONNECTIONS: u32 = 10;
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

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
}

pub(super) fn one_of(
    field: &str,
    value: Option<String>,
    default: &str,
    allowed: &[&str],
) -> Result<String> {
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

pub(super) fn found(rows: u64, what: impl FnOnce() -> String) -> Result<()> {
    if rows == 0 {
        Err(VoipError::NotFound(what()))
    } else {
        Ok(())
    }
}

pub(super) fn constraint_error(error: sqlx::Error, duplicate: &str) -> VoipError {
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
    fn enumerations_fall_back_to_their_default() {
        assert_eq!(one_of("role", None, "agent", &["agent"]).unwrap(), "agent");
        assert!(one_of("role", Some("root".into()), "agent", &["agent"]).is_err());
    }
}
