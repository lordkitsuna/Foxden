//! Checks and lookups shared by the `UserController` routes.

use std::cmp::Ordering;
use std::net::IpAddr;

use axum::http::StatusCode;
use axum::response::Response;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_auth::ClientNetwork;
use foxden_auth::LoginError;
use foxden_auth::RetryAfter;
use foxden_core::MAX_USERNAME_BYTES;
use foxden_core::PermissionKind;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::Negotiation;
use crate::QueryError;
use crate::QueryParams;
use crate::events::activity_entries;
use crate::events::activity_log;
use crate::events::server_event::AuthenticationEvent;
use crate::events::server_event::ServerEvent;
use crate::events::server_event::UserEvent;
use crate::events::server_events;
use crate::items::items_request;
use crate::sessions::session_events;

/// A `Guid` route value; MVC's binding error when it does not parse.
///
/// # Errors
/// `raw` is not a GUID: a validation 400 naming `name`.
pub fn route_guid(name: &str, raw: &str) -> Result<Uuid, ApiError> {
    raw.parse::<JfGuid>().map(JfGuid::into_uuid).map_err(|_| {
        ApiError::from(QueryError {
            name: name.to_owned(),
            value: raw.to_owned(),
        })
    })
}

/// The user's details, if the user exists.
///
/// # Errors
/// The query fails.
pub async fn find_user(state: &AppState, id: Uuid) -> Result<Option<UserDetails>, ApiError> {
    Ok(state.database.users().details(&[id]).await?.pop())
}

/// The user named by the route's `raw` id, when the caller is that user
/// or an administrator: a validation 400 for a bad id, 404 for an
/// unknown user, 403 for anyone else.
///
/// # Errors
/// As above, or the query fails.
pub async fn self_or_admin(
    state: &AppState,
    principal: &AuthorizationInfo,
    raw: &str,
) -> Result<UserDetails, ApiError> {
    let id = route_guid("userId", raw)?;
    let user = find_user(state, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if principal_user_id(principal) != user.id && !is_admin(principal) {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    Ok(user)
}

/// Every user, ordered by name (`OrderBy(u => u.Username)`).
///
/// # Errors
/// A query fails.
pub async fn all_users(state: &AppState) -> Result<Vec<UserDetails>, ApiError> {
    let users = state.database.users();
    let mut all = users.details(&users.all_ids().await?).await?;
    all.sort_by(|left, right| name_order(&left.username, &right.username));
    Ok(all)
}

/// .NET's culture-aware string order, as far as names need it: letters
/// compare ignoring case first, then lower case before upper case.
pub(crate) fn name_order(left: &str, right: &str) -> Ordering {
    let swap_case = |name: &str| -> String {
        name.chars()
            .map(|letter| {
                if letter.is_uppercase() {
                    letter.to_lowercase().next().unwrap_or(letter)
                } else {
                    letter.to_uppercase().next().unwrap_or(letter)
                }
            })
            .collect()
    };
    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| swap_case(left).cmp(&swap_case(right)))
}

/// A controller's `StatusCode(status, "text")` (or `NotFound("text")`): the
/// text as a negotiated string with that status.
///
/// # Errors
/// Serializing the string fails.
pub fn status_text(
    negotiation: &Negotiation,
    status: StatusCode,
    text: &str,
) -> Result<Response, ApiError> {
    let mut response = negotiation.string(text)?;
    *response.status_mut() = status;
    Ok(response)
}

/// The Administrator role claim: an API key or an administrator.
#[must_use]
pub fn is_admin(principal: &AuthorizationInfo) -> bool {
    principal.is_api_key
        || principal
            .user
            .as_ref()
            .is_some_and(|user| user.has_permission(PermissionKind::IsAdministrator))
}

/// `RequestHelpers.GetUserId`: the requested user, or the caller when none
/// (or the empty GUID) is named; `Uuid::nil()` for an API key naming none.
///
/// # Errors
/// Another user named by a caller who is not an administrator (403).
pub fn request_user_id(
    principal: &AuthorizationInfo,
    requested: Option<Uuid>,
) -> Result<Uuid, ApiError> {
    let own = principal_user_id(principal);
    match requested.filter(|id| !id.is_nil()) {
        None => Ok(own),
        Some(id) if id == own || is_admin(principal) => Ok(id),
        Some(_) => Err(ApiError::Exception(StatusCode::FORBIDDEN)),
    }
}

/// `RequestHelpers.GetUserId` and the lookup: the user `requested` names
/// (or the caller); `None` for an API key naming none, or an unknown user.
///
/// # Errors
/// Another user named by a caller who is not an administrator (403).
pub async fn requested_user(
    state: &AppState,
    principal: &AuthorizationInfo,
    requested: Option<Uuid>,
) -> Result<Option<UserDetails>, ApiError> {
    let id = request_user_id(principal, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    find_user(state, id).await
}

/// [`requested_user`] for the `userId` query parameter.
///
/// # Errors
/// `userId` is not a GUID (400), or names another user for a caller who
/// is not an administrator (403).
pub async fn query_user(
    state: &AppState,
    principal: &AuthorizationInfo,
    params: &QueryParams,
) -> Result<Option<UserDetails>, ApiError> {
    let requested = items_request::optional_guid(params, "userId")?;
    requested_user(state, principal, requested).await
}

/// `ClaimsPrincipal.GetUserId()`: the user, or `Guid.Empty` for API keys.
#[must_use]
pub fn principal_user_id(principal: &AuthorizationInfo) -> Uuid {
    principal.user_id.unwrap_or_else(Uuid::nil)
}

/// `RequestHelpers.AssertCanUpdateUser(user, target, restrictUserPreferences:
/// true)`: administrators may update anyone; users only themselves, and only
/// with `EnableUserPreferenceAccess`.
#[must_use]
pub fn can_update_user(principal: &AuthorizationInfo, target: &UserDetails) -> bool {
    let admin = is_admin(principal);
    if target.id != principal_user_id(principal) && !admin {
        return false;
    }
    admin || target.enable_user_preference_access
}

/// `DeviceManager.CanAccessDevice`: administrators, `EnableAllDevices`, a
/// device in `EnabledDevices` (ignoring case), or a device whose reported
/// capabilities lack a persistent identifier.
#[must_use]
pub fn can_access_device(state: &AppState, user: &UserDetails, device_id: &str) -> bool {
    let upper = device_id.to_uppercase();
    user.has_permission(PermissionKind::EnableAllDevices)
        || user.has_permission(PermissionKind::IsAdministrator)
        || user
            .preference("EnabledDevices")
            .iter()
            .any(|enabled| enabled.to_uppercase() == upper)
        || !state.sessions.supports_persistent_identifier(device_id)
}

/// Ends the sessions of devices whose tokens were revoked.
pub fn end_sessions(state: &AppState, device_ids: &[String]) {
    for device_id in device_ids {
        session_events::end_device_sessions(state, device_id);
    }
}

/// Refuses a login attempt from an address that must wait (M1 review, C).
///
/// # Errors
/// 429 with the wait.
pub fn check_login_throttle(state: &AppState, address: IpAddr) -> Result<(), ApiError> {
    state
        .sign_in
        .login_throttle
        .check(address, Utc::now())
        .map_err(|retry| ApiError::TooManyRequests {
            retry_after_seconds: retry.seconds,
        })
}

/// Begins a password check from `address` for `account` (the user name,
/// when the check has one), counted as a failure of both until its
/// result is recorded, or the 429 to wait. The account's wait spares the
/// local network and addresses that signed in to the account lately.
///
/// # Errors
/// The address or the account must wait.
pub fn begin_login_attempt(
    state: &AppState,
    address: IpAddr,
    account: Option<&str>,
) -> Result<(), ApiError> {
    let throttle = &state.sign_in.login_throttle;
    let now = Utc::now();
    let too_many = |retry: RetryAfter| ApiError::TooManyRequests {
        retry_after_seconds: retry.seconds,
    };
    throttle.begin(address, now).map_err(too_many)?;
    let network = if state.is_in_local_network(address) {
        ClientNetwork::Local
    } else {
        ClientNetwork::Remote
    };
    if let Some(account) = account
        && let Err(retry) = throttle.begin_account(account, address, network, now)
    {
        throttle.release(address);
        return Err(too_many(retry));
    }
    Ok(())
}

/// Counts a login's result for its address and account (ending the
/// check [`begin_login_attempt`] began): a wrong name or password is a
/// failure; a success ends the check and spares the address the
/// account's wait from then on.
pub fn record_login_result<T>(
    state: &AppState,
    address: IpAddr,
    account: Option<&str>,
    result: &Result<T, LoginError>,
) {
    let throttle = &state.sign_in.login_throttle;
    match result {
        Err(LoginError::InvalidCredentials | LoginError::LockedOut { .. }) => {
            let now = Utc::now();
            throttle.record_failure(address, now);
            if let Some(account) = account {
                throttle.record_account_failure(account, now);
            }
        }
        Ok(_) => {
            throttle.record_success(address);
            if let Some(account) = account {
                throttle.record_account_success(account, address, Utc::now());
            }
        }
        Err(_) => {
            throttle.release(address);
            if let Some(account) = account {
                throttle.release_account(account);
            }
        }
    }
}

/// The activity entries of a failed login: `UserLockedOut` when it
/// disabled the account, then, for a new session's login (not a password
/// check), `AuthenticationFailed` with the name tried.
pub async fn log_failed_login(state: &AppState, error: &LoginError, attempt: FailedLogin<'_>) {
    let culture = state.config.server().ui_culture.clone();
    if let LoginError::LockedOut { user_id, username } = error {
        let user = UserEvent {
            user_id: JfGuid::from(*user_id),
            user_name: username.clone(),
        };
        server_events::publish(state, ServerEvent::UserLockedOut(user));
        let entry = activity_entries::locked_out(&culture, *user_id, username);
        activity_log::add_activity(state, entry).await;
    }
    let wrong = matches!(
        error,
        LoginError::InvalidCredentials | LoginError::LockedOut { .. }
    );
    if wrong && let FailedLogin::Session { username, remote } = attempt {
        // Any text may have been tried: the log keeps no more than a
        // name can be.
        let username = &username[..username.floor_char_boundary(MAX_USERNAME_BYTES)];
        let failure = AuthenticationEvent {
            user_id: None,
            user_name: username.to_owned(),
            device_name: None,
            client: None,
            remote_end_point: Some(remote.to_owned()),
        };
        server_events::publish(state, ServerEvent::AuthenticationFailure(failure));
        let entry = activity_entries::login_failed(&culture, username, Some(remote));
        activity_log::add_activity(state, entry).await;
    }
}

/// Which login failed.
#[derive(Debug, Clone, Copy)]
pub enum FailedLogin<'a> {
    /// A login opening a session, with the name tried and the address.
    Session { username: &'a str, remote: &'a str },
    /// The current password checked for a password change.
    PasswordCheck,
}

/// Jellyfin's exception for each login failure: `ArgumentException` 400,
/// `AuthenticationException` 401, `SecurityException` 403.
#[must_use]
pub fn login_error(error: LoginError) -> ApiError {
    match error {
        LoginError::BlankUsername => ApiError::Exception(StatusCode::BAD_REQUEST),
        LoginError::InvalidCredentials | LoginError::LockedOut { .. } => {
            ApiError::Exception(StatusCode::UNAUTHORIZED)
        }
        LoginError::Disabled(_) | LoginError::RemoteAccessDenied | LoginError::OutsideSchedule => {
            ApiError::Exception(StatusCode::FORBIDDEN)
        }
        LoginError::StoredHash(_) | LoginError::Task(_) | LoginError::Database(_) => {
            ApiError::Internal(format!("login: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_order_like_the_invariant_culture() {
        let mut names = vec!["bob", "Alice", "alice", "Carl", "b"];
        names.sort_by(|left, right| name_order(left, right));
        assert_eq!(names, ["alice", "Alice", "b", "bob", "Carl"]);
    }
}
