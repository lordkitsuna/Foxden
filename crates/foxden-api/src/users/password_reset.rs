//! `PasswordReset`: Jellyfin's `DefaultPasswordResetProvider`. Asking for
//! a reset from the local network writes a PIN to a file in the server's
//! data folder; whoever can read that file redeems the PIN, which becomes
//! the user's password.
//!
//! Ours (outside review, 2026-12-24): the PIN is 16 random bytes, not
//! Jellyfin's 4, as anyone may try to redeem one from anywhere; it is
//! typed as text, so clients take it as they are.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::enums::ForgotPasswordAction;
use foxden_model::generated::objects::ForgotPasswordResult;
use foxden_model::generated::objects::PinRedeemResult;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::AppState;
use crate::events::activity_entries::UserChange;
use crate::events::activity_log;
use crate::users::user_admin_routes;
use crate::users::user_checks;

/// Reset files are `passwordreset<md5 of the upper-cased name>.json`.
const FILE_PREFIX: &str = "passwordreset";
/// How long a PIN stays valid.
const PIN_LIFETIME: TimeDelta = TimeDelta::minutes(30);

/// `SerializablePasswordReset`, as Jellyfin writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ResetFile {
    pin_file: String,
    expiration_date: DateTime<Utc>,
    pin: String,
    user_name: String,
}

/// The reset files of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordReset {
    folder: PathBuf,
}

impl PasswordReset {
    /// Reset files in `folder` (Jellyfin's `ProgramDataPath`).
    #[must_use]
    pub fn in_folder(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
        }
    }

    /// `StartForgotPasswordProcess`: for a user that exists and a request
    /// from the local network, a new PIN in the reset file; the answer is
    /// the same either way, so it tells nothing about the name.
    ///
    /// # Errors
    /// The user lookup or the file write fails.
    pub async fn start(
        &self,
        state: &AppState,
        entered_username: &str,
        origin: RequestOrigin,
    ) -> Result<ForgotPasswordResult, ApiError> {
        let expires = Utc::now() + PIN_LIFETIME;
        let hash = foxden_core::md5_guid(&entered_username.to_uppercase()).simple();
        let pin_file = self.folder.join(format!("{FILE_PREFIX}{hash}.json"));
        let user = find_user(state, entered_username).await?;
        if let (Some(user), RequestOrigin::LocalNetwork) = (user, origin) {
            let pin = new_pin();
            let file = ResetFile {
                pin_file: pin_file.display().to_string(),
                expiration_date: expires,
                pin,
                user_name: user.username,
            };
            let text = serde_json::to_string(&file)
                .map_err(|error| ApiError::Internal(error.to_string()))?;
            tokio::fs::write(&pin_file, text).await.map_err(|error| {
                ApiError::Internal(format!("writing {}: {error}", pin_file.display()))
            })?;
        }
        // The folder only for the local network, where the PIN is made
        // (Jellyfin names it to anyone).
        let shown = match origin {
            RequestOrigin::LocalNetwork => pin_file.display().to_string(),
            RequestOrigin::Remote => format!("{FILE_PREFIX}{hash}.json"),
        };
        Ok(ForgotPasswordResult {
            action: ForgotPasswordAction::PinCode,
            pin_expiration_date: Some(expires.into()),
            pin_file: Some(shown),
        })
    }

    /// `RedeemPasswordResetPin`: every unexpired reset file whose PIN
    /// matches (dashes ignored) sets its user's password to the PIN as
    /// entered and is deleted; expired files are deleted. None matching
    /// is `ResourceNotFoundException` (404).
    ///
    /// Ours: a file is deleted before the password changes, so a PIN
    /// works once even when two redeem it at the same moment or the file
    /// cannot be deleted (Jellyfin ignores that, leaving the PIN usable);
    /// the user's devices are signed out, as on a password change.
    ///
    /// # Errors
    /// No PIN matches, or a user or the database cannot be reached.
    pub async fn redeem(&self, state: &AppState, pin: &str) -> Result<PinRedeemResult, ApiError> {
        let entered = pin.replace('-', "");
        let mut users_reset = Vec::new();
        let folder = self.folder.clone();
        let files = tokio::task::spawn_blocking(move || reset_files(&folder))
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        for (path, file) in files {
            if file.expiration_date < Utc::now() {
                let _ = tokio::fs::remove_file(&path).await;
                continue;
            }
            if !file.pin.replace('-', "").eq_ignore_ascii_case(&entered) {
                continue;
            }
            let Some(user) = find_user(state, &file.user_name).await? else {
                return Err(ApiError::Exception(axum::http::StatusCode::NOT_FOUND));
            };
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {}
                // Redeemed by another request just now.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(ApiError::Internal(format!(
                        "deleting {}: {error}",
                        path.display()
                    )));
                }
            }
            foxden_auth::change_password(&state.database, user.id, pin)
                .await
                .map_err(user_admin_routes::password_error)?;
            state
                .sign_in
                .login_throttle
                .forget_trusted(&user.username, None);
            let revoked = state
                .database
                .devices()
                .revoke_user_tokens(user.id, None)
                .await?;
            user_checks::end_sessions(state, &revoked);
            activity_log::log_user_change(
                state,
                UserChange::PasswordChanged,
                user.id,
                &user.username,
            )
            .await;
            users_reset.push(user.username);
        }
        if users_reset.is_empty() {
            return Err(ApiError::Exception(axum::http::StatusCode::NOT_FOUND));
        }
        Ok(PinRedeemResult {
            success: true,
            users_reset,
        })
    }

    /// Deletes every reset file: the resets under way are cancelled.
    pub async fn cancel_all(&self) {
        let folder = self.folder.clone();
        let files = tokio::task::spawn_blocking(move || reset_files(&folder))
            .await
            .unwrap_or_default();
        for (path, _) in files {
            if let Err(error) = tokio::fs::remove_file(&path).await {
                tracing::warn!(file = %path.display(), %error, "cannot cancel a password reset");
            }
        }
    }
}

/// A new PIN: 16 random bytes as four dash-separated groups of eight
/// upper-case hex digits (Jellyfin's `BitConverter.ToString` of 4 bytes
/// had one group per byte).
fn new_pin() -> String {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    let groups: Vec<String> = bytes
        .chunks(4)
        .map(|group| group.iter().map(|byte| format!("{byte:02X}")).collect())
        .collect();
    groups.join("-")
}

/// The readable reset files in `folder`; others are logged and skipped.
fn reset_files(folder: &Path) -> Vec<(PathBuf, ResetFile)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_reset_file = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(FILE_PREFIX));
        if !is_reset_file || !path.is_file() {
            continue;
        }
        let parsed = fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                serde_json::from_str::<ResetFile>(&text).map_err(|error| error.to_string())
            });
        match parsed {
            Ok(file) => files.push((path, file)),
            Err(error) => {
                tracing::warn!(file = %path.display(), %error, "unreadable password reset file")
            }
        }
    }
    files
}

/// Where a reset request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOrigin {
    LocalNetwork,
    Remote,
}

/// A user found by name.
struct FoundUser {
    id: uuid::Uuid,
    username: String,
}

/// `GetUserByName`: the user with this name ignoring case, if any and if
/// their password is local.
async fn find_user(state: &AppState, name: &str) -> Result<Option<FoundUser>, ApiError> {
    if name.trim().is_empty() {
        return Ok(None);
    }
    let users = state.database.users();
    let id = users
        .id_by_normalized_name(&foxden_core::normalize_username(name))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    let Some(id) = id else {
        return Ok(None);
    };
    let details = users
        .details(&[id])
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    // A sign-in provider keeps that user's password (ADR 0063): no reset,
    // answered as for a name nobody has.
    let user = details
        .into_iter()
        .next()
        .filter(|user| foxden_auth::uses_local_password(&user.authentication_provider_id));
    Ok(user.map(|user| FoundUser {
        id,
        username: user.username,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_sixteen_random_bytes() {
        let pin = new_pin();
        let groups: Vec<&str> = pin.split('-').collect();
        assert_eq!(groups.len(), 4, "{pin}");
        for group in groups {
            assert_eq!(group.len(), 8, "{pin}");
            assert!(
                group
                    .chars()
                    .all(|digit| digit.is_ascii_digit() || digit.is_ascii_uppercase()),
                "{pin}"
            );
        }
        assert_ne!(new_pin(), pin);
    }

    #[tokio::test]
    async fn cancelling_deletes_every_reset_file() {
        let folder = tempfile::tempdir().expect("temp dir");
        let file = ResetFile {
            pin_file: String::new(),
            expiration_date: Utc::now() + PIN_LIFETIME,
            pin: new_pin(),
            user_name: "gail".to_owned(),
        };
        let path = folder.path().join(format!("{FILE_PREFIX}1.json"));
        fs::write(&path, serde_json::to_string(&file).expect("JSON")).expect("written");
        let other = folder.path().join("other.json");
        fs::write(&other, "{}").expect("written");
        PasswordReset::in_folder(folder.path()).cancel_all().await;
        assert!(!path.exists(), "the reset is cancelled");
        assert!(other.exists(), "other files stay");
    }
}
