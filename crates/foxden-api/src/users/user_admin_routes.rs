//! `UserController`: listing, reading, creating and deleting users.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_auth::AuthorizationInfo;
use foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER;
use foxden_auth::DEFAULT_PASSWORD_RESET_PROVIDER;
use foxden_auth::PasswordChangeError;
use foxden_core::PermissionKind;
use foxden_db::NewUser;
use foxden_db::UserDeletion;
use foxden_db::UserDetails;
use foxden_model::generated::objects::CreateUserByName;
use foxden_model::generated::objects::UserDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::IgnoreParentalControl;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::events::activity_entries::UserChange;
use crate::events::activity_log;
use crate::user_dto;
use crate::users::user_checks;

/// The user listing and lifecycle routes.
pub const USER_ADMIN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Users",
        endpoint: |filter| routing::on(filter, users),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/Public",
        endpoint: |filter| routing::on(filter, public_users),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/Me",
        endpoint: |filter| routing::on(filter, current_user),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Users/{userId}",
        endpoint: |filter| routing::on(filter, user_by_id),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}",
        endpoint: |filter| routing::on(filter, delete_user),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/New",
        endpoint: |filter| routing::on(filter, create_user),
    },
];

fn dtos(state: &AppState, users: &[UserDetails]) -> Vec<UserDto> {
    let server = state.config.server();
    users
        .iter()
        .map(|user| user_dto(user, &server, &state.identity.id))
        .collect()
}

/// `GET /Users?isHidden=&isDisabled=` (`[Authorize]`). A non-
/// administrator sees itself and the users neither hidden nor disabled
/// (Jellyfin lists every user to anyone signed in).
async fn users(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let is_hidden = query.optional_bool("isHidden")?;
    let is_disabled = query.optional_bool("isDisabled")?;
    let principal = &authorized.auth.info;
    let mut users = user_checks::all_users(&state).await?;
    users.retain(|user| {
        let hidden = user.has_permission(PermissionKind::IsHidden);
        let disabled = user.has_permission(PermissionKind::IsDisabled);
        visible_to(principal, user)
            && is_disabled.is_none_or(|wanted| disabled == wanted)
            && is_hidden.is_none_or(|wanted| hidden == wanted)
    });
    negotiation.json(&dtos(&state, &users))
}

/// Whether `principal` may see `user`: administrators (and API keys) see
/// everyone, a user itself and the users neither hidden nor disabled.
fn visible_to(principal: &AuthorizationInfo, user: &UserDetails) -> bool {
    user_checks::is_admin(principal)
        || user.id == user_checks::principal_user_id(principal)
        || !(user.has_permission(PermissionKind::IsHidden)
            || user.has_permission(PermissionKind::IsDisabled))
}

/// `GET /Users/Public` (anonymous): users neither hidden nor disabled; once
/// the wizard is done, also only those the signed-in device may use and,
/// outside the LAN, those with remote access.
async fn public_users(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut users = user_checks::all_users(&state).await?;
    users.retain(|user| {
        !user.has_permission(PermissionKind::IsDisabled)
            && !user.has_permission(PermissionKind::IsHidden)
    });
    if state.config.server().is_startup_wizard_completed {
        let device_id = auth
            .principal()
            .and_then(|principal| principal.device_id.as_deref())
            .filter(|id| !id.trim().is_empty());
        if let Some(device_id) = device_id {
            users.retain(|user| user_checks::can_access_device(&state, user, device_id));
        }
        if !state.is_in_local_network(origin.remote_ip.to_canonical()) {
            users.retain(|user| user.has_permission(PermissionKind::EnableRemoteAccess));
        }
    }
    negotiation.json(&dtos(&state, &users))
}

/// `GET /Users/{userId}` (`IgnoreParentalControl`): a user `GET /Users`
/// would not list to the caller (hidden or disabled) is not found, as an
/// unknown one (Jellyfin answers any signed-in user).
async fn user_by_id(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let found = user_checks::find_user(&state, user_id)
        .await?
        .filter(|user| visible_to(&authorized.auth.info, user));
    let Some(user) = found else {
        return user_checks::status_text(&negotiation, StatusCode::NOT_FOUND, "User not found");
    };
    negotiation.json(&user_dto(&user, &state.config.server(), &state.identity.id))
}

/// `GET /Users/Me` (`[Authorize]`): `BadRequest()` for an API key or a
/// user that no longer exists.
async fn current_user(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user_id = auth
        .principal()
        .map_or_else(Uuid::nil, user_checks::principal_user_id);
    if user_id.is_nil() {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    }
    let Some(user) = user_checks::find_user(&state, user_id).await? else {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    };
    negotiation.json(&user_dto(&user, &state.config.server(), &state.identity.id))
}

/// `POST /Users/New` (`RequiresElevation`, body `request`): a valid, free
/// name (else `ArgumentException` 400); a given password is set (empty:
/// none).
async fn create_user(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    body: Result<JsonBody<CreateUserByName>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let bad_request = ApiError::Exception(StatusCode::BAD_REQUEST);
    if request.name.trim().is_empty() || !foxden_core::is_valid_username(&request.name) {
        return Err(bad_request);
    }
    let id = Uuid::new_v4();
    let created = state
        .database
        .users()
        .create(&NewUser {
            id,
            username: &request.name,
            normalized_username: &foxden_core::normalize_username(&request.name),
            authentication_provider_id: DEFAULT_AUTHENTICATION_PROVIDER,
            password_reset_provider_id: DEFAULT_PASSWORD_RESET_PROVIDER,
            administrator: false,
        })
        .await?;
    if !created {
        return Err(bad_request);
    }
    activity_log::log_user_change(&state, UserChange::Created, id, &request.name).await;
    if let Some(password) = &request.password {
        foxden_auth::change_password(&state.database, id, password)
            .await
            .map_err(password_error)?;
        if !password.is_empty() {
            let change = UserChange::PasswordChanged;
            activity_log::log_user_change(&state, change, id, &request.name).await;
        }
    }
    let user = user_checks::find_user(&state, id)
        .await?
        .ok_or_else(|| ApiError::Internal(format!("created user {id} is gone")))?;
    negotiation.json(&user_dto(&user, &state.config.server(), &state.identity.id))
}

/// `DELETE /Users/{userId}` (`RequiresElevation`): never the last user
/// (400; Jellyfin's `InvalidOperationException` is a 500) or the last administrator
/// (`ArgumentException`, 400); the user's devices and sessions end with it.
///
/// Jellyfin revokes the tokens before those checks, so a refused delete
/// still logs the user out; here a refused delete changes nothing.
async fn delete_user(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let Some(user) = user_checks::find_user(&state, user_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let device_ids = match state.database.users().delete(user_id).await? {
        UserDeletion::Deleted { device_ids } => device_ids,
        UserDeletion::Missing => return Err(ApiError::Status(StatusCode::NOT_FOUND)),
        // Jellyfin: `InvalidOperationException`, a 500 (M1 review, J).
        UserDeletion::LastUser | UserDeletion::LastAdministrator => {
            return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
        }
    };
    user_checks::end_sessions(&state, user_id, &device_ids);
    state.media.hls_sources.clear();
    activity_log::log_user_change(&state, UserChange::Deleted, user_id, &user.username).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `ChangePassword`'s exceptions: 404, `ArgumentException` 400.
pub fn password_error(error: PasswordChangeError) -> ApiError {
    match error {
        PasswordChangeError::NotFound(_) => ApiError::Exception(StatusCode::NOT_FOUND),
        PasswordChangeError::EmptyAdminPassword => ApiError::Exception(StatusCode::BAD_REQUEST),
        PasswordChangeError::KeptByProvider => ApiError::Exception(StatusCode::FORBIDDEN),
        PasswordChangeError::Task(_) | PasswordChangeError::Database(_) => {
            ApiError::Internal(format!("changing a password: {error}"))
        }
    }
}
