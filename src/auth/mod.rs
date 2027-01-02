//! Authentication subsystem for local offline accounts and session handling.

use crate::db::{Database, MinecraftUser};
use chrono::Utc;
use sha2::{Digest, Sha256};
use std::fmt;
use uuid::Uuid;

/// Sentinel value stored in `minecraft_users.refresh_token` for offline/local accounts.
pub const OFFLINE_REFRESH_MARKER: &str = "offline";

/// Refresh margin before token expiry (5 minutes).
const TOKEN_REFRESH_MARGIN_SECS: i64 = 300;

/// Redacts a sensitive secret value (token, verifier, code) for logs and `Debug` output.
pub fn redact_secret(_secret: &str) -> String {
    "[REDACTED]".to_string()
}

/// Errors produced by the authentication subsystem.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("No active Minecraft account is currently signed in.")]
    NoActiveAccount,

    #[error("Invalid offline username: {0}")]
    InvalidUsername(String),

    #[error(
        "Microsoft sign-in is currently disabled. Create or select an Offline Account in Accounts & Java."
    )]
    MicrosoftAuthUnavailable,

    #[error("Database error: {0}")]
    Database(#[from] anyhow::Error),
}

/// Active Minecraft authentication session passed to the launcher.
///
/// Implements a custom [`fmt::Debug`] that redacts `access_token`.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthSession {
    pub uuid: String,
    pub username: String,
    pub access_token: String,
    pub expires: i64,
}

impl fmt::Debug for AuthSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthSession")
            .field("uuid", &self.uuid)
            .field("username", &self.username)
            .field("access_token", &redact_secret(&self.access_token))
            .field("expires", &self.expires)
            .finish()
    }
}

/// Returns `true` when `user` is an offline/local singleplayer account.
pub fn is_offline_user(user: &MinecraftUser) -> bool {
    user.refresh_token == OFFLINE_REFRESH_MARKER
}

/// Replaces every occurrence of `access_token` in a command argument list with `"[REDACTED]"`.
pub fn redact_command_args(args: &[String], access_token: &str) -> Vec<String> {
    if access_token.is_empty() || access_token == "0" {
        return args.to_vec();
    }
    args.iter()
        .map(|arg| arg.replace(access_token, "[REDACTED]"))
        .collect()
}

fn needs_refresh(expires_unix_secs: i64, now_unix_secs: i64) -> bool {
    expires_unix_secs <= now_unix_secs.saturating_add(TOKEN_REFRESH_MARGIN_SECS)
}

/// Creates (or replaces) a deterministic offline singleplayer account in SQLite.
pub async fn create_offline_account(
    db: &Database,
    username: &str,
) -> Result<MinecraftUser, AuthError> {
    let trimmed = username.trim();
    if trimmed.len() < 3
        || trimmed.len() > 16
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AuthError::InvalidUsername(
            "Username must be 3-16 characters (letters, digits, or '_').".to_string(),
        ));
    }

    // Derive a deterministic v3-like UUID from `OfflinePlayer:<username>`.
    let hash = Sha256::digest(format!("OfflinePlayer:{trimmed}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let uuid = Uuid::from_bytes(bytes).as_hyphenated().to_string();

    let user = MinecraftUser {
        uuid,
        active: true,
        username: trimmed.to_string(),
        access_token: "0".to_string(),
        refresh_token: OFFLINE_REFRESH_MARKER.to_string(),
        expires: i64::MAX,
    };
    db.upsert_minecraft_user(&user).await?;
    Ok(user)
}

/// Loads the active Minecraft account from SQLite, returning offline or unexpired
/// sessions immediately and reporting Microsoft sign-in as disabled if refresh is needed.
pub async fn ensure_valid_session(db: &Database) -> Result<AuthSession, AuthError> {
    let user = db
        .get_active_minecraft_user()
        .await?
        .ok_or(AuthError::NoActiveAccount)?;

    if is_offline_user(&user) || !needs_refresh(user.expires, Utc::now().timestamp()) {
        return Ok(AuthSession {
            uuid: user.uuid,
            username: user.username,
            access_token: user.access_token,
            expires: user.expires,
        });
    }

    Err(AuthError::MicrosoftAuthUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_leaks_secrets() {
        let secret = "SUPER_SECRET_TOKEN_XYZ";
        assert_eq!(redact_secret(secret), "[REDACTED]");

        let session = AuthSession {
            uuid: "00000000-0000-0000-0000-000000000001".into(),
            username: "Steve".into(),
            access_token: secret.into(),
            expires: 1_900_000_000,
        };
        assert!(!format!("{session:?}").contains(secret));
    }

    #[test]
    fn redact_command_args_replaces_access_token_occurrences() {
        let token = "eyJhbGciOiJSUzI1NiJ9.secret-payload.signature";
        let args = vec![
            "--username".to_string(),
            "Steve".to_string(),
            "--accessToken".to_string(),
            token.to_string(),
        ];
        let redacted = redact_command_args(&args, token);
        assert_eq!(redacted[3], "[REDACTED]");
        assert!(redacted.iter().all(|a| !a.contains(token)));
    }

    #[tokio::test]
    async fn offline_account_bypasses_network_refresh() {
        let db = Database::connect_in_memory().await.unwrap();
        let user = create_offline_account(&db, "Alex_01").await.unwrap();
        assert!(is_offline_user(&user));
        assert_eq!(user.username, "Alex_01");

        let err = create_offline_account(&db, "bad name!").await;
        assert!(matches!(err, Err(AuthError::InvalidUsername(_))));

        let session = ensure_valid_session(&db).await.unwrap();
        assert_eq!(session.username, "Alex_01");
        assert_eq!(session.uuid, user.uuid);
        assert_eq!(session.access_token, "0");
    }
}
