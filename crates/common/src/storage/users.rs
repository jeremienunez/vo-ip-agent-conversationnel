//! People allowed to use the platform.

use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{constraint_error, found, one_of, Storage};
use crate::errors::{Result, VoipError};
use crate::paging::PageRequest;

const MAX_NAME_LENGTH: usize = 200;

/// A person allowed to use the platform.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: Option<String>,
    pub role: String,
    pub status: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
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

impl Storage {
    pub async fn create_user(&self, new: NewUser) -> Result<User> {
        let email = new.email.trim();
        let is_out_of_place = |c: char| c.is_whitespace() || c.is_control();
        if email.len() > 254 || !email.contains('@') || email.contains(is_out_of_place) {
            return Err(VoipError::Validation("email is invalid".into()));
        }
        let name = new.display_name.as_deref().unwrap_or_default();
        if name.chars().count() > MAX_NAME_LENGTH || name.contains(char::is_control) {
            return Err(VoipError::Validation(format!(
                "display_name must have at most {MAX_NAME_LENGTH} characters, on one line"
            )));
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
}
