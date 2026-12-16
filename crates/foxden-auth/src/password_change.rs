//! `UserManager.ChangePassword` with the `DefaultAuthenticationProvider`.

use foxden_core::PermissionKind;
use foxden_db::Database;
use thiserror::Error;
use uuid::Uuid;

use crate::PasswordHash;
use crate::login;

/// Why a password change failed.
#[derive(Debug, Error)]
pub enum PasswordChangeError {
    /// `ResourceNotFoundException` (404).
    #[error("no user {0}")]
    NotFound(Uuid),
    /// `ArgumentException` (400).
    #[error("Admin user passwords must not be empty")]
    EmptyAdminPassword,
    /// The user signs in through a sign-in provider, which keeps their
    /// password (ADR 0063; 403). An administrator unlinks them first.
    #[error("the user's password is kept by their sign-in provider")]
    KeptByProvider,
    /// Hashing could not run.
    #[error("password hashing: {0}")]
    Task(String),
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
}

/// `password` hashed with the current default (off the async threads).
///
/// # Errors
/// [`PasswordChangeError::Task`] when hashing cannot run.
pub async fn hash_password(password: &str) -> Result<String, PasswordChangeError> {
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || PasswordHash::create(&password).to_string())
        .await
        .map_err(|error| PasswordChangeError::Task(error.to_string()))
}

/// Sets the user's password: empty removes it (`Password = null`), any
/// other value is hashed with the current default. An administrator's
/// password must not be blank (null, empty or white space). A user who
/// signs in through a sign-in provider has no local password to change.
///
/// # Errors
/// See [`PasswordChangeError`].
pub async fn change_password(
    database: &Database,
    user_id: Uuid,
    new_password: &str,
) -> Result<(), PasswordChangeError> {
    let users = database.users();
    let Some(user) = users.details(&[user_id]).await?.pop() else {
        return Err(PasswordChangeError::NotFound(user_id));
    };
    if !login::uses_local_password(&user.authentication_provider_id) {
        return Err(PasswordChangeError::KeptByProvider);
    }
    if user.has_permission(PermissionKind::IsAdministrator) && new_password.trim().is_empty() {
        return Err(PasswordChangeError::EmptyAdminPassword);
    }
    let hash = if new_password.is_empty() {
        None
    } else {
        Some(hash_password(new_password).await?)
    };
    if !users.set_password_hash(user_id, hash.as_deref()).await? {
        return Err(PasswordChangeError::NotFound(user_id));
    }
    Ok(())
}
