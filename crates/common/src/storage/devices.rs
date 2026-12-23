//! SIP terminals and their secrets.

use serde::Serialize;
use sqlx::FromRow;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{constraint_error, found, one_of, Storage};
use crate::digest;
use crate::errors::{Result, VoipError};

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
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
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

impl Storage {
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
}
