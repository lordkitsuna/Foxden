//! Logging in by name and password (`UserManager.AuthenticateUser` with the
//! `DefaultAuthenticationProvider`).

use std::sync::LazyLock;

use chrono::DateTime;
use chrono::NaiveDateTime;
use chrono::Utc;
use foxden_core::AccessSchedule;
use foxden_core::PermissionKind;
use foxden_db::Database;
use foxden_db::UserDetails;
use thiserror::Error;
use uuid::Uuid;

use crate::DEFAULT_AUTHENTICATION_PROVIDER;
use crate::PasswordHash;
use crate::PasswordHashError;
use crate::external_sign_in;
use crate::external_sign_in::Vouching;
use crate::password_hash;

/// Why a login failed, with the exception Jellyfin throws.
#[derive(Debug, Error)]
pub enum LoginError {
    /// `ArgumentException`: blank user name (400).
    #[error("Invalid username")]
    BlankUsername,
    /// `AuthenticationException` (401): unknown user or wrong password.
    #[error("Invalid username or password entered.")]
    InvalidCredentials,
    /// `InvalidCredentials` that reached the user's lockout limit and
    /// disabled the account (Jellyfin raises `UserLockedOut`).
    #[error("Invalid username or password entered.")]
    LockedOut { user_id: Uuid, username: String },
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
    Database(#[from] foxden_db::Error),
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
/// as a failed attempt (disabling the user at its lockout limit, except an
/// administrator). An unknown name costs a password check too, as does
/// one longer than [`foxden_core::MAX_USERNAME_BYTES`], which is not
/// looked up.
///
/// # Errors
/// See [`LoginError`].
pub async fn authenticate_by_name(
    database: &Database,
    username: &str,
    password: &str,
    context: LoginContext,
) -> Result<UserDetails, LoginError> {
    sign_in_by_name(database, username, password, context)
        .await
        .map(|signed_in| signed_in.user)
}

/// Someone signed in by name.
#[derive(Debug, Clone)]
pub struct SignedIn {
    /// The user, as stored after the sign-in.
    pub user: UserDetails,
    /// Made at this sign-in (a directory's person, ADR 0063).
    pub created: bool,
}

/// [`authenticate_by_name`], also saying whether the user was made at
/// this sign-in.
///
/// # Errors
/// See [`LoginError`].
pub async fn sign_in_by_name(
    database: &Database,
    username: &str,
    password: &str,
    context: LoginContext,
) -> Result<SignedIn, LoginError> {
    if username.trim().is_empty() {
        return Err(LoginError::BlankUsername);
    }
    if username.len() > foxden_core::MAX_USERNAME_BYTES {
        // Nobody's name: refused as an unknown one is, without looking
        // it up (audit, 2026-12-23).
        spend_a_password_check(password).await?;
        return Err(LoginError::InvalidCredentials);
    }
    let Checked {
        user,
        verdict,
        created,
        administrator,
    } = find_and_check(database, username, password).await?;
    check_access(&user, context)?;
    match verdict {
        Verdict::Valid => {}
        Verdict::Invalid => return Err(failed_attempt(database, user).await?),
        // Not the person's doing (an outage, a link to sort out): refused,
        // but not counted towards the lockout.
        Verdict::Unavailable => return Err(LoginError::InvalidCredentials),
    }
    complete_sign_in(database, user, created, administrator, context).await
}

/// After the checks: records the sign-in, clears failed attempts and
/// follows a provider's administrators' group (`administrator`), for a
/// user who passed the access checks.
pub(crate) async fn complete_sign_in(
    database: &Database,
    mut user: UserDetails,
    created: bool,
    administrator: Option<bool>,
    context: LoginContext,
) -> Result<SignedIn, LoginError> {
    let users = database.users();
    // Jellyfin records the provider that vouched when the user named none
    // (only the local password can vouch for such a user).
    if user.authentication_provider_id.is_empty() {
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
    // A provider's administrators' group, followed at each sign-in that
    // passed the access checks (not at a password check).
    if let (true, Some(administrator)) = (context.new_session, administrator)
        && users.set_administrator(user.id, administrator).await?
    {
        tracing::info!(user = %user.username, administrator, "administration follows the directory group");
        if let Some(stored) = users.details(&[user.id]).await?.pop() {
            user = stored;
        }
    }
    Ok(SignedIn { user, created })
}

/// The `AuthenticationProviderId` users of external provider `id` have
/// (ADR 0063): its GUID without dashes.
#[must_use]
pub fn authentication_provider_id(id: Uuid) -> String {
    id.simple().to_string()
}

/// Whether this failure reaches an administrator's lockout limit (which,
/// unlike Jellyfin, never disables an administrator: M1 review, C).
fn reached_lockout(user: &UserDetails) -> bool {
    user.has_permission(PermissionKind::IsAdministrator)
        && user
            .login_attempts_before_lockout
            .is_some_and(|limit| user.invalid_login_attempt_count + 1 >= limit)
}

/// For an unknown user name, a password check against a fixed hash, so the
/// answer takes as long as for a real user (M1 review, H).
pub(crate) async fn spend_a_password_check(password: &str) -> Result<(), LoginError> {
    static DUMMY: LazyLock<PasswordHash> =
        LazyLock::new(|| PasswordHash::create("no user has this password"));
    let password = password.to_owned();
    password_hash::off_thread(move || DUMMY.verify(&password))
        .await
        .map_err(LoginError::Task)??;
    Ok(())
}

/// The checks Jellyfin makes for a found user before the password result.
pub(crate) fn check_access(user: &UserDetails, context: LoginContext) -> Result<(), LoginError> {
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

/// The user a name stands for, and what checking the password found.
struct Checked {
    user: UserDetails,
    verdict: Verdict,
    /// Made at this sign-in.
    created: bool,
    /// What a provider's administrators' group says the user should be.
    administrator: Option<bool>,
}

/// The local user called `username` and whether `password` is theirs; or,
/// with no local user of that name, the user a directory vouches for.
async fn find_and_check(
    database: &Database,
    username: &str,
    password: &str,
) -> Result<Checked, LoginError> {
    let users = database.users();
    let local = users
        .id_by_normalized_name(&foxden_core::normalize_username(username))
        .await?;
    if let Some(id) = local {
        let Some(user) = users.details(&[id]).await?.pop() else {
            return Err(LoginError::InvalidCredentials);
        };
        let vouching = check_credentials(database, &user, password).await?;
        return Ok(Checked {
            user,
            verdict: vouching.verdict,
            created: false,
            administrator: vouching.administrator,
        });
    }
    // No local user of that name: a directory may know the person.
    match external_sign_in::directory_user(database, username, password).await? {
        Some(found) => Ok(Checked {
            user: found.user,
            verdict: Verdict::Valid,
            created: found.created,
            administrator: found.administrator,
        }),
        None => Err(LoginError::InvalidCredentials),
    }
}

/// What checking a password found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The password is the user's.
    Valid,
    /// It is not (counts towards the lockout).
    Invalid,
    /// It could not be checked: the directory is down, or the link to
    /// the directory entry needs an administrator (not counted).
    Unavailable,
}

/// Counts a wrong password for `user`; the error to answer.
async fn failed_attempt(database: &Database, user: UserDetails) -> Result<LoginError, LoginError> {
    if database.users().record_failed_login(user.id).await? {
        tracing::warn!(user = %user.username, "disabling user after unsuccessful login attempts");
        return Ok(LoginError::LockedOut {
            user_id: user.id,
            username: user.username,
        });
    } else if reached_lockout(&user) {
        tracing::warn!(
            user = %user.username,
            "administrator reached the lockout limit; not disabled (login attempts are throttled instead)"
        );
    }
    Ok(LoginError::InvalidCredentials)
}

/// Whether `password` is `user`'s: the local password for Jellyfin's
/// default provider, otherwise the provider the user's
/// `AuthenticationProviderId` names (ADR 0063).
async fn check_credentials(
    database: &Database,
    user: &UserDetails,
    password: &str,
) -> Result<Vouching, LoginError> {
    if uses_local_password(&user.authentication_provider_id) {
        let valid = check_password(database, user, password).await?;
        let verdict = if valid {
            Verdict::Valid
        } else {
            Verdict::Invalid
        };
        return Ok(Vouching::from(verdict));
    }
    external_sign_in::check_linked_user(database, user, password).await
}

/// Whether a user whose `AuthenticationProviderId` is `provider` signs in
/// with their local password (Jellyfin's default provider, or none named);
/// otherwise a sign-in provider keeps their password (ADR 0063).
#[must_use]
pub fn uses_local_password(provider: &str) -> bool {
    provider.is_empty() || provider.eq_ignore_ascii_case(DEFAULT_AUTHENTICATION_PROVIDER)
}

/// `DefaultAuthenticationProvider.Authenticate`: whether `password` is
/// `user`'s local password. No stored hash and an empty password
/// succeed; a correct password with an outdated hash is rehashed.
async fn check_password(
    database: &Database,
    user: &UserDetails,
    password: &str,
) -> Result<bool, LoginError> {
    let stored = user.password_hash.as_deref();
    if stored.is_none_or(str::is_empty) && password.is_empty() {
        return Ok(true);
    }
    let Some(stored) = stored else {
        return Ok(false);
    };
    let hash = PasswordHash::parse(stored)?;
    let password = password.to_owned();
    let (verified, rehash) = password_hash::off_thread(move || {
        let verified = hash.verify(&password)?;
        let rehash =
            (verified && hash.needs_rehash()).then(|| PasswordHash::create(&password).to_string());
        Ok::<_, PasswordHashError>((verified, rehash))
    })
    .await
    .map_err(LoginError::Task)??;
    if let Some(rehash) = rehash {
        tracing::info!(user = %user.username, "migrating password hash to the latest default");
        database
            .users()
            .set_password_hash(user.id, Some(&rehash))
            .await?;
    }
    Ok(verified)
}
