//! `UserController`: updating a user's password, configuration, name and
//! policy.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Local;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_auth::LoginContext;
use foxden_auth::LoginError;
use foxden_core::PermissionKind;
use foxden_db::ConfigurationUpdate;
use foxden_db::PolicyChange;
use foxden_db::PreferenceValues;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::UpdateUserPassword;
use foxden_model::generated::objects::UserConfiguration;
use foxden_model::generated::objects::UserDto;
use foxden_model::generated::objects::UserPolicy;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::events::activity_entries::UserChange;
use crate::events::activity_log;
use crate::events::server_event::ServerEvent;
use crate::events::server_event::UserEvent;
use crate::events::server_events;
use crate::events::user_updated_notifier;
use crate::users::user_admin_routes;
use crate::users::user_checks;
use crate::users::user_checks::FailedLogin;
use crate::users::user_policy_update;

/// The user update routes in the spec.
pub const USER_UPDATE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Users",
        endpoint: |filter| routing::on(filter, update_user),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/Password",
        endpoint: |filter| routing::on(filter, update_password),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/Configuration",
        endpoint: |filter| routing::on(filter, update_configuration),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Policy",
        endpoint: |filter| routing::on(filter, update_policy),
    },
];

/// The obsolete `{userId}` route variants, left out of the spec
/// (`ApiExplorerSettings(IgnoreApi = true)`) but still served.
pub const HIDDEN_USER_UPDATE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}",
        endpoint: |filter| routing::on(filter, update_user_legacy),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Password",
        endpoint: |filter| routing::on(filter, update_password_legacy),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/Configuration",
        endpoint: |filter| routing::on(filter, update_configuration_legacy),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/EasyPassword",
        endpoint: |filter| routing::on(filter, update_easy_password),
    },
];

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// The request's target: the `userId` given, else the caller
/// (`userId ?? User.GetUserId()`), loaded with the caller's principal.
struct Target {
    principal: AuthorizationInfo,
    /// `None` when that user does not exist (`NotFound()`).
    user: Option<UserDetails>,
}

impl Target {
    async fn load(
        state: &AppState,
        auth: &RequestAuth,
        named: Option<Uuid>,
    ) -> Result<Self, ApiError> {
        let principal = auth
            .principal()
            .cloned()
            .ok_or(ApiError::Bare(StatusCode::UNAUTHORIZED))?;
        let id = named.unwrap_or_else(|| user_checks::principal_user_id(&principal));
        let user = user_checks::find_user(state, id).await?;
        Ok(Self { principal, user })
    }

    /// The user, when it exists and the caller may update it; else the
    /// controller's 404 or 403 with `forbidden_text`.
    fn updatable(
        &self,
        negotiation: &Negotiation,
        forbidden_text: &str,
    ) -> Result<Result<&UserDetails, Response>, ApiError> {
        let Some(user) = &self.user else {
            return Err(ApiError::Status(StatusCode::NOT_FOUND));
        };
        if !user_checks::can_update_user(&self.principal, user) {
            return user_checks::status_text(negotiation, StatusCode::FORBIDDEN, forbidden_text)
                .map(Err);
        }
        Ok(Ok(user))
    }
}

fn query_user_id(query: &QueryParams) -> Result<Option<Uuid>, ApiError> {
    Ok(query.optional::<JfGuid>("userId")?.map(JfGuid::into_uuid))
}

/// `POST /Users/Password?userId=` (`[Authorize]`, body `request`).
async fn update_password(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    query: QueryParams,
    body: Result<JsonBody<UpdateUserPassword>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let target = Target::load(&state, &auth, query_user_id(&query)?).await?;
    change_password(&state, &origin, &negotiation, &target, &request).await
}

/// `POST /Users/{userId}/Password` (obsolete).
async fn update_password_legacy(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<UpdateUserPassword>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let target = Target::load(&state, &auth, Some(user_id)).await?;
    change_password(&state, &origin, &negotiation, &target, &request).await
}

/// The caller's check of `user`'s current password, counted as a login:
/// `Some` refusal when it fails.
async fn check_current_password(
    state: &AppState,
    origin: &ClientOrigin,
    negotiation: &Negotiation,
    user: &UserDetails,
    request: &UpdateUserPassword,
) -> Result<Option<Response>, ApiError> {
    let address = origin.remote_ip.to_canonical();
    let attempt = user_checks::begin_login_attempt(state, address, Some(&user.username))?;
    let context = LoginContext {
        is_local: state.is_in_local_network(address),
        now: Utc::now(),
        local_now: Local::now().naive_local(),
        new_session: false,
    };
    let current = request.current_pw.as_deref().unwrap_or_default();
    let result =
        foxden_auth::authenticate_by_name(&state.database, &user.username, current, context).await;
    user_checks::record_login_result(attempt, &result);
    if let Err(error) = &result {
        user_checks::log_failed_login(state, error, FailedLogin::PasswordCheck).await;
    }
    match result {
        Ok(_) => Ok(None),
        Err(LoginError::InvalidCredentials | LoginError::LockedOut { .. }) => {
            user_checks::status_text(
                negotiation,
                StatusCode::FORBIDDEN,
                "Invalid user or password entered.",
            )
            .map(Some)
        }
        Err(error) => Err(user_checks::login_error(error)),
    }
}

/// `UpdateUserPassword`: a reset removes the password, a change sets the
/// new one. Either needs the current password unless an administrator
/// changes another user's, and then logs out the user's other devices
/// (Jellyfin checks neither for a reset).
async fn change_password(
    state: &AppState,
    origin: &ClientOrigin,
    negotiation: &Negotiation,
    target: &Target,
    request: &UpdateUserPassword,
) -> Result<Response, ApiError> {
    let user = match target.updatable(negotiation, "User is not allowed to update the password.")? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    if !foxden_auth::uses_local_password(&user.authentication_provider_id) {
        // A sign-in provider keeps the password (ADR 0063).
        return Err(user_admin_routes::password_error(
            foxden_auth::PasswordChangeError::KeptByProvider,
        ));
    }
    // Jellyfin skips the current password for an administrator who leaves
    // out `userId`, even for their own account; we always ask for it when
    // the target is the caller (M1 review, F).
    let caller = user_checks::principal_user_id(&target.principal);
    let checks_current = !user_checks::is_admin(&target.principal) || user.id == caller;
    if checks_current
        && let Some(refusal) =
            check_current_password(state, origin, negotiation, user, request).await?
    {
        return Ok(refusal);
    }
    let new_password = if request.reset_password {
        ""
    } else {
        request.new_pw.as_deref().unwrap_or_default()
    };
    foxden_auth::change_password(&state.database, user.id, new_password)
        .await
        .map_err(user_admin_routes::password_error)?;
    // The caller who proved the old password knows the new one.
    let kept = checks_current.then(|| origin.remote_ip.to_canonical());
    let throttle = &state.sign_in.login_throttle;
    throttle.forget_trusted(&user.username, kept);
    let change = UserChange::PasswordChanged;
    activity_log::log_user_change(state, change, user.id, &user.username).await;
    let revoked = state
        .database
        .devices()
        .revoke_user_tokens(user.id, target.principal.token.as_deref())
        .await?;
    user_checks::end_sessions(state, user.id, &revoked);
    Ok(no_content())
}

/// `POST /Users/{userId}/EasyPassword` (obsolete): always `Forbid()`.
async fn update_easy_password(_: Authorized<DefaultPolicy>) -> ApiError {
    ApiError::Bare(StatusCode::FORBIDDEN)
}

/// `POST /Users/Configuration?userId=` (`[Authorize]`, body `userConfig`).
async fn update_configuration(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    query: QueryParams,
    body: Result<JsonBody<UserConfiguration>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(config) = body.map_err(|rejection| rejection.for_parameter("userConfig"))?;
    let target = Target::load(&state, &auth, query_user_id(&query)?).await?;
    store_configuration(&state, &negotiation, &target, &config).await
}

/// `POST /Users/{userId}/Configuration` (obsolete).
async fn update_configuration_legacy(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    auth: RequestAuth,
    negotiation: Negotiation,
    body: Result<JsonBody<UserConfiguration>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let JsonBody(config) = body.map_err(|rejection| rejection.for_parameter("userConfig"))?;
    let target = Target::load(&state, &auth, Some(user_id)).await?;
    store_configuration(&state, &negotiation, &target, &config).await
}

async fn store_configuration(
    state: &AppState,
    negotiation: &Negotiation,
    target: &Target,
    config: &UserConfiguration,
) -> Result<Response, ApiError> {
    let user = match target.updatable(negotiation, "User configuration update not allowed")? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    save_configuration(state, user.id, config).await?;
    user_updated(state, user.id, &user.username);
    Ok(no_content())
}

/// `UserUpdated` for plugins.
fn user_updated(state: &AppState, user_id: Uuid, user_name: &str) {
    let user = UserEvent {
        user_id: JfGuid::from(user_id),
        user_name: user_name.to_owned(),
    };
    server_events::publish(state, ServerEvent::UserUpdated(user));
}

/// The `UserUpdated` message to the user's sessions, which Jellyfin sends
/// from `RenameUser` alone (a configuration or policy change sends none).
/// The change is saved by now, so a failure to send is only logged.
async fn send_user_updated(state: &AppState, user_id: Uuid) {
    if let Err(error) = user_updated_notifier::send(state, user_id).await {
        tracing::warn!(?error, %user_id, "cannot send UserUpdated");
    }
}

/// `UpdateConfigurationAsync`: `CastReceiverId` only when the server lists
/// it (ordinal), else the stored one stays.
async fn save_configuration(
    state: &AppState,
    id: Uuid,
    config: &UserConfiguration,
) -> Result<(), ApiError> {
    let server = state.config.server();
    let cast_receiver_id = config.cast_receiver_id.as_deref().filter(|wanted| {
        !wanted.is_empty()
            && server
                .cast_receiver_applications
                .iter()
                .any(|application| application.id == *wanted)
    });
    let guids = |values: &[JfGuid]| -> Vec<String> {
        values
            .iter()
            .map(|value| value.into_uuid().hyphenated().to_string())
            .collect()
    };
    let update = ConfigurationUpdate {
        subtitle_mode: config.subtitle_mode.as_str(),
        hide_played_in_latest: config.hide_played_in_latest,
        enable_local_password: config.enable_local_password,
        play_default_audio_track: config.play_default_audio_track,
        display_collections_view: config.display_collections_view,
        display_missing_episodes: config.display_missing_episodes,
        audio_language_preference: config.audio_language_preference.as_deref(),
        remember_audio_selections: config.remember_audio_selections,
        enable_next_episode_auto_play: config.enable_next_episode_auto_play,
        remember_subtitle_selections: config.remember_subtitle_selections,
        subtitle_language_preference: config.subtitle_language_preference.as_deref(),
        cast_receiver_id,
        preferences: vec![
            PreferenceValues {
                kind: "OrderedViews",
                values: guids(&config.ordered_views),
            },
            PreferenceValues {
                kind: "GroupedFolders",
                values: guids(&config.grouped_folders),
            },
            PreferenceValues {
                kind: "MyMediaExcludes",
                values: guids(&config.my_media_excludes),
            },
            PreferenceValues {
                kind: "LatestItemExcludes",
                values: guids(&config.latest_items_excludes),
            },
        ],
    };
    if !state
        .database
        .users()
        .update_configuration(id, &update)
        .await?
    {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    Ok(())
}

/// `POST /Users?userId=` (`[Authorize]`, body `updateUser`).
async fn update_user(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    query: QueryParams,
    body: Result<JsonBody<UserDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("updateUser"))?;
    let target = Target::load(&state, &auth, query_user_id(&query)?).await?;
    rename_and_configure(&state, &negotiation, &target, &dto).await
}

/// `POST /Users/{userId}` (obsolete).
async fn update_user_legacy(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    auth: RequestAuth,
    negotiation: Negotiation,
    body: Result<JsonBody<UserDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("updateUser"))?;
    let target = Target::load(&state, &auth, Some(user_id)).await?;
    rename_and_configure(&state, &negotiation, &target, &dto).await
}

/// `UpdateUser`: renames when `Name` differs (ordinal; `RenameUser` then
/// needs a valid name, different ignoring case and not taken, else 400),
/// then stores `Configuration`. A missing `Configuration` is a 400 before
/// anything changes (Jellyfin: a null dereference, 500, after the rename;
/// M1 review, J).
async fn rename_and_configure(
    state: &AppState,
    negotiation: &Negotiation,
    target: &Target,
    dto: &UserDto,
) -> Result<Response, ApiError> {
    let user = match target.updatable(negotiation, "User update not allowed.")? {
        Ok(user) => user,
        Err(response) => return Ok(response),
    };
    let Some(config) = &dto.configuration else {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    };
    let name = dto.name.as_deref().unwrap_or_default();
    let renamed = name != user.username;
    if renamed {
        rename(state, user, name).await?;
    }
    save_configuration(state, user.id, config).await?;
    user_updated(state, user.id, name);
    if renamed {
        send_user_updated(state, user.id).await;
    }
    Ok(no_content())
}

async fn rename(state: &AppState, user: &UserDetails, name: &str) -> Result<(), ApiError> {
    let bad_request = ApiError::Exception(StatusCode::BAD_REQUEST);
    let normalized = foxden_core::normalize_username(name);
    if name.trim().is_empty()
        || !foxden_core::is_valid_username(name)
        || normalized == foxden_core::normalize_username(&user.username)
    {
        return Err(bad_request);
    }
    let users = state.database.users();
    if users.name_taken(&normalized, user.id).await? {
        return Err(bad_request);
    }
    users.rename(user.id, name, &normalized).await?;
    Ok(())
}

/// `POST /Users/{userId}/Policy` (`RequiresElevation`, body `newPolicy`):
/// keeps at least one administrator and one enabled user, never disables an
/// administrator, never moves a provider's user with no local password to
/// the local password, and logs out a user being disabled (except the
/// caller's own token). The user's open sockets close.
async fn update_policy(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    auth: RequestAuth,
    negotiation: Negotiation,
    body: Result<JsonBody<UserPolicy>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let JsonBody(policy) = body.map_err(|rejection| rejection.for_parameter("newPolicy"))?;
    user_policy_update::check_required(&policy)?;
    let Some(user) = user_checks::find_user(&state, user_id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let forbidden = |text| user_checks::status_text(&negotiation, StatusCode::FORBIDDEN, text);
    let is_admin = user.has_permission(PermissionKind::IsAdministrator);
    if policy.is_disabled && is_admin {
        return forbidden("Administrators cannot be disabled.");
    }
    let mut update = user_policy_update::policy_update(&policy)?;
    // A sign-in provider's user without a local password keeps their
    // provider: the local one would let anyone in with an empty password
    // (stock jellyfin-web posts the default provider for a provider it
    // does not list, a disabled one). Turning the provider off or
    // removing it gives them a password instead.
    if !foxden_auth::uses_local_password(&user.authentication_provider_id)
        && foxden_auth::uses_local_password(update.authentication_provider_id)
        && user.password_hash.as_deref().is_none_or(str::is_empty)
    {
        update.authentication_provider_id = &user.authentication_provider_id;
    }
    match state
        .database
        .users()
        .update_policy(user_id, &update)
        .await?
    {
        // Libraries, ratings, tags and blocked items decide what plays.
        PolicyChange::Updated => state.media.hls_sources.clear(),
        PolicyChange::Missing => return Err(ApiError::Exception(StatusCode::BAD_REQUEST)),
        PolicyChange::LastAdministrator => {
            return forbidden(
                "There must be at least one user in the system with administrative access.",
            );
        }
        PolicyChange::LastEnabled => {
            return forbidden("There must be at least one enabled user in the system.");
        }
    }
    if policy.is_disabled && !user.has_permission(PermissionKind::IsDisabled) {
        let token = auth
            .principal()
            .and_then(|principal| principal.token.clone());
        let revoked = state
            .database
            .devices()
            .revoke_user_tokens(user_id, token.as_deref())
            .await?;
        user_checks::end_sessions(&state, user_id, &revoked);
    }
    // An open socket keeps the rights it opened with (the session list it
    // may follow, the dashboard feeds): closed, the client opens another
    // under the new policy (stricter than Jellyfin).
    state.session_sockets.close_user(user_id);
    user_updated(&state, user_id, &user.username);
    Ok(no_content())
}
