//! The startup wizard's user (`UserManager.InitializeAsync`,
//! `StartupController.UpdateStartupUser`, `RenameUser`, `ChangePassword`).

use foxden_db::Database;
use foxden_db::NewUser;
use foxden_db::UserName;
use thiserror::Error;
use uuid::Uuid;

use crate::PasswordHash;

/// `DefaultAuthenticationProvider`'s type name, stored per user.
pub const DEFAULT_AUTHENTICATION_PROVIDER: &str =
    "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";
/// `DefaultPasswordResetProvider`'s type name, stored per user.
pub const DEFAULT_PASSWORD_RESET_PROVIDER: &str =
    "Jellyfin.Server.Implementations.Users.DefaultPasswordResetProvider";

/// Why the wizard user could not be updated.
#[derive(Debug, Error)]
pub enum StartupUserError {
    /// No user exists (`NotFound()`).
    #[error("no user exists")]
    NoUser,
    /// `BadRequest("Password must not be empty")`.
    #[error("Password must not be empty")]
    EmptyPassword,
    /// `ArgumentException` from `ThrowIfInvalidUsername`.
    #[error(
        "Usernames can contain unicode symbols, numbers (0-9), dashes (-), underscores (_), apostrophes ('), and periods (.)"
    )]
    InvalidName,
    /// `ArgumentException`: "A user with the name '{0}' already exists."
    #[error("A user with the name '{0}' already exists.")]
    NameTaken(String),
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
}

/// `InitializeAsync` + `GetFirstUser`: the first user, created as an
/// administrator named after the account the server runs as (or
/// `MyJellyfinUser`) when there is none.
///
/// # Errors
/// A query fails, or the user vanished right after creation.
pub async fn ensure_first_user(
    database: &Database,
    account_name: Option<&str>,
) -> Result<UserName, foxden_db::Error> {
    if let Some(user) = database.users().first().await? {
        return Ok(user);
    }
    let name = foxden_core::default_username(account_name);
    let normalized = foxden_core::normalize_username(&name);
    let created = database
        .users()
        .create_if_none(&NewUser {
            id: Uuid::new_v4(),
            username: &name,
            normalized_username: &normalized,
            authentication_provider_id: DEFAULT_AUTHENTICATION_PROVIDER,
            password_reset_provider_id: DEFAULT_PASSWORD_RESET_PROVIDER,
            administrator: true,
        })
        .await?;
    if created {
        tracing::warn!(user = %name, "no users; created the first user");
    }
    database.users().first().await?.ok_or_else(|| {
        foxden_db::Error::InvalidValue(foxden_core::UnknownName {
            type_name: "user",
            value: "first user missing after creation".to_owned(),
        })
    })
}

/// `UpdateStartupUser`: the password must not be blank; a different name
/// (ignoring case) renames the user; then the password is set.
///
/// # Errors
/// No user, a blank password, an invalid or taken name, or a failed query.
pub async fn update_first_user(
    database: &Database,
    name: Option<&str>,
    password: Option<&str>,
) -> Result<(), StartupUserError> {
    let user = database
        .users()
        .first()
        .await?
        .ok_or(StartupUserError::NoUser)?;
    let Some(password) = password.filter(|password| !password.trim().is_empty()) else {
        return Err(StartupUserError::EmptyPassword);
    };
    if let Some(name) = name
        && foxden_core::normalize_username(name) != foxden_core::normalize_username(&user.username)
    {
        rename(database, &user, name).await?;
    }
    let password = password.to_owned();
    let hash = tokio::task::spawn_blocking(move || PasswordHash::create(&password).to_string())
        .await
        .map_err(|error| {
            foxden_db::Error::InvalidValue(foxden_core::UnknownName {
                type_name: "password hash task",
                value: error.to_string(),
            })
        })?;
    database
        .users()
        .set_password_hash(user.id, Some(&hash))
        .await?;
    Ok(())
}

/// `RenameUser`: a valid name not used by another user.
async fn rename(database: &Database, user: &UserName, name: &str) -> Result<(), StartupUserError> {
    if name.trim().is_empty() || !foxden_core::is_valid_username(name) {
        return Err(StartupUserError::InvalidName);
    }
    let normalized = foxden_core::normalize_username(name);
    if database.users().name_taken(&normalized, user.id).await? {
        return Err(StartupUserError::NameTaken(name.to_owned()));
    }
    database.users().rename(user.id, name, &normalized).await?;
    Ok(())
}
