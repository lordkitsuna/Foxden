//! Logging in by name and password (`UserManager.AuthenticateUser` with the
//! `DefaultAuthenticationProvider`).

use chrono::DateTime;
use chrono::NaiveDateTime;
use chrono::Utc;
use jf_core::AccessSchedule;
use jf_core::PermissionKind;
use jf_core::normalize_username;
use jf_db::Database;
use jf_db::UserDetails;
use thiserror::Error;

use crate::DEFAULT_AUTHENTICATION_PROVIDER;
use crate::PasswordHash;
use crate::PasswordHashError;

/// Why a login failed, with the exception Jellyfin throws.
#[derive(Debug, Error)]
pub enum LoginError {
    /// `ArgumentException`: blank user name (400).
    #[error("Invalid username")]
    BlankUsername,
    /// `AuthenticationException` (401): unknown user or wrong password.
    #[error("Invalid username or password entered.")]
    InvalidCredentials,
    /// `SecurityException` (403): the account is disabled.
    #[error("The {0} account is currently disabled. Please consult with your administrator.")]
    Disabled(String),
    /// `SecurityException` (403): remote access is off for this user.
    #[error("Forbidden.")]
    RemoteAccessDenied,
    /// `SecurityException` (403): outside the user's access schedule.
    #[error("User is not allowed access at this time.")]
    OutsideSchedule,
    /// The stored hash is unreadable (`FormatException`, 500).
    #[error("stored password hash: {0}")]
    StoredHash(#[from] PasswordHashError),
    /// The password check could not run.
    #[error("password check: {0}")]
    Task(String),
    #[error(transparent)]
    Database(#[from] jf_db::Error),
}

/// Where and when the login happens.
#[derive(Debug, Clone, Copy)]
pub struct LoginContext {
    /// `IsInLocalNetwork` of the client address.
    pub is_local: bool,
    pub now: DateTime<Utc>,
    /// The server's local time, for access schedules.
    pub local_now: NaiveDateTime,
    /// A login that opens a session (`isUserSession`): records last login
    /// and activity. Checking a password for a change does not.
    pub new_session: bool,
}

/// Authenticates `username` with `password` and returns the user as stored
/// after the login (no failed attempts; for a new session, last login and
/// activity `now`).
///
/// The checks run in Jellyfin's order: the password first (rehashing an
/// outdated hash on success), then disabled, remote access and schedule,
/// whatever the password's result; only then does a wrong password count
/// as a failed attempt (disabling the user at its lockout limit).
///
/// # Errors
/// See [`LoginError`].
pub async fn authenticate_by_name(
    database: &Database,
    username: &str,
    password: &str,
    context: LoginContext,
) -> Result<UserDetails, LoginError> {
    if username.trim().is_empty() {
        return Err(LoginError::BlankUsername);
    }
    let users = database.users();
    let Some(id) = users
        .id_by_normalized_name(&normalize_username(username))
        .await?
    else {
        return Err(LoginError::InvalidCredentials);
    };
    let Some(mut user) = users.details(&[id]).await?.pop() else {
        return Err(LoginError::InvalidCredentials);
    };
    let success = check_password(database, &user, password).await?;
    check_access(&user, context)?;
    if !success {
        if users.record_failed_login(user.id).await? {
            tracing::warn!(user = %user.username, "disabling user after unsuccessful login attempts");
        }
        return Err(LoginError::InvalidCredentials);
    }
    if !user
        .authentication_provider_id
        .eq_ignore_ascii_case(DEFAULT_AUTHENTICATION_PROVIDER)
    {
        users
            .set_authentication_provider(user.id, DEFAULT_AUTHENTICATION_PROVIDER)
            .await?;
        DEFAULT_AUTHENTICATION_PROVIDER.clone_into(&mut user.authentication_provider_id);
    }
    let session_start = context.new_session.then_some(context.now);
    users.record_login(user.id, session_start).await?;
    if session_start.is_some() {
        user.last_login_date = session_start;
        user.last_activity_date = session_start;
    }
    user.invalid_login_attempt_count = 0;
    Ok(user)
}

/// The checks Jellyfin makes for a found user before the password result.
fn check_access(user: &UserDetails, context: LoginContext) -> Result<(), LoginError> {
    if user.has_permission(PermissionKind::IsDisabled) {
        return Err(LoginError::Disabled(user.username.clone()));
    }
    if !context.is_local && !user.has_permission(PermissionKind::EnableRemoteAccess) {
        return Err(LoginError::RemoteAccessDenied);
    }
    let schedules: Vec<AccessSchedule> = user
        .access_schedules
        .iter()
        .map(|stored| stored.schedule)
        .collect();
    if !AccessSchedule::any_allows(&schedules, context.local_now) {
        return Err(LoginError::OutsideSchedule);
    }
    Ok(())
}

/// `GetAuthenticationProviders` + `DefaultAuthenticationProvider.Authenticate`:
/// only the default provider exists, so a user assigned to another one
/// fails (Jellyfin's `InvalidAuthProvider`). No stored hash and an empty
/// password succeed. A correct password with an outdated hash is rehashed.
async fn check_password(
    database: &Database,
    user: &UserDetails,
    password: &str,
) -> Result<bool, LoginError> {
    let provider = &user.authentication_provider_id;
    if !provider.is_empty() && !provider.eq_ignore_ascii_case(DEFAULT_AUTHENTICATION_PROVIDER) {
        return Ok(false);
    }
    let stored = user.password_hash.as_deref();
    if stored.is_none_or(str::is_empty) && password.is_empty() {
        return Ok(true);
    }
    let Some(stored) = stored else {
        return Ok(false);
    };
    let hash = PasswordHash::parse(stored)?;
    let password = password.to_owned();
    let (verified, rehash) = tokio::task::spawn_blocking(move || {
        let verified = hash.verify(&password)?;
        let rehash =
            (verified && hash.needs_rehash()).then(|| PasswordHash::create(&password).to_string());
        Ok::<_, PasswordHashError>((verified, rehash))
    })
    .await
    .map_err(|error| LoginError::Task(error.to_string()))??;
    if let Some(rehash) = rehash {
        tracing::info!(user = %user.username, "migrating password hash to the latest default");
        database
            .users()
            .set_password_hash(user.id, Some(&rehash))
            .await?;
    }
    Ok(verified)
}
