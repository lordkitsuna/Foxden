//! `SessionController` (`Jellyfin.Api/Controllers/SessionController.cs`):
//! listing sessions, capabilities, extra users, logout and the
//! authentication provider lists. "Now viewing" and remote control are
//! in `session_control_routes`.

use std::collections::HashSet;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER;
use foxden_auth::DEFAULT_PASSWORD_RESET_PROVIDER;
use foxden_core::PermissionKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::GeneralCommandType;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::enums::PlayMethod;
use foxden_model::generated::objects::ClientCapabilitiesDto;
use foxden_model::generated::objects::NameIdPair;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::ControlledUser;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::SessionCaller;
use crate::SessionError;
use crate::SessionFilter;
use crate::sessions::remote_control;
use crate::sessions::session_activity;
use crate::sessions::session_events;
use crate::sessions::session_registry;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_registry::SharedSession;
use crate::users::user_checks;

/// The Session routes implemented so far.
pub const SESSION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Sessions",
        endpoint: |filter| routing::on(filter, sessions),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Capabilities",
        endpoint: |filter| routing::on(filter, post_capabilities),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Capabilities/Full",
        endpoint: |filter| routing::on(filter, post_full_capabilities),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Logout",
        endpoint: |filter| routing::on(filter, logout),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/User/{userId}",
        endpoint: |filter| routing::on(filter, add_user),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Sessions/{sessionId}/User/{userId}",
        endpoint: |filter| routing::on(filter, remove_user),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Auth/Providers",
        endpoint: |filter| routing::on(filter, auth_providers),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Auth/PasswordResetProviders",
        endpoint: |filter| routing::on(filter, password_reset_providers),
    },
];

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn principal(auth: &RequestAuth) -> Result<&AuthorizationInfo, ApiError> {
    auth.principal()
        .ok_or(ApiError::Bare(StatusCode::UNAUTHORIZED))
}

fn session_error(error: &SessionError) -> ApiError {
    match error {
        SessionError::NotFound(_) => ApiError::Exception(StatusCode::NOT_FOUND),
        SessionError::PrimaryUser => ApiError::Exception(StatusCode::BAD_REQUEST),
        // Jellyfin dereferences the missing user: a 500 (M1 review, J).
        SessionError::UnknownUser => ApiError::Exception(StatusCode::NOT_FOUND),
    }
}

/// `GET /Sessions?controllableByUserId=&deviceId=&activeWithinSeconds=`
/// (`[Authorize]`): administrators and API keys see every session, users
/// their own and anonymous ones (a guest's only when it is in a SyncPlay
/// group with them or came in through their link). Naming another user as
/// `controllableByUserId` needs an administrator (`SecurityException`, 403).
async fn sessions(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let principal = principal(&auth)?;
    let caller_id = user_checks::principal_user_id(principal);
    let controlled_id = controlled_user_id(principal, &query)?;
    let active_within_seconds = query.optional::<i32>("activeWithinSeconds")?;
    let device_id = query.get("deviceId").map(str::to_owned);
    let caller_user = if principal.is_api_key || caller_id.is_nil() {
        None
    } else {
        let Some(user) = user_checks::find_user(&state, caller_id).await? else {
            return negotiation.json(&Vec::<()>::new());
        };
        Some(user)
    };
    let caller = (!principal.is_api_key).then(|| SessionCaller {
        id: caller_id,
        is_admin: caller_user
            .as_ref()
            .is_some_and(|user| user.has_permission(PermissionKind::IsAdministrator)),
        can_control_others: caller_user.as_ref().is_some_and(|user| {
            user.has_permission(PermissionKind::EnableRemoteControlOfOtherUsers)
        }),
    });
    let can_access = |device_id: &str| {
        caller_user
            .as_ref()
            .is_some_and(|user| user_checks::can_access_device(&state, user, device_id))
    };
    let mut controllable = None;
    if let Some(id) = controlled_id.filter(|id| !id.is_nil()) {
        let Some(controlled) = user_checks::find_user(&state, id).await? else {
            return negotiation.json(&Vec::<()>::new());
        };
        controllable = Some(ControlledUser {
            enable_shared_device_control: controlled
                .has_permission(PermissionKind::EnableSharedDeviceControl),
            can_access_device: if principal.is_api_key {
                None
            } else {
                Some(&can_access)
            },
        });
    }
    let all = state.sessions.all_shared();
    let mut guests_in_groups = HashSet::new();
    if !caller_id.is_nil() {
        for session in &all {
            if session.guest_owner().is_some()
                && remote_control::shares_group(&state, session.id(), caller_id)
            {
                guests_in_groups.insert(session.id().to_owned());
            }
        }
    }
    let filter = SessionFilter {
        device_id: device_id.as_deref(),
        caller,
        controllable_by: controllable,
        active_within_seconds,
        now: Utc::now(),
        guests_in_callers_groups: &guests_in_groups,
    };
    let mut sessions = session_registry::filter_sessions(all, &filter);
    for session in &mut sessions {
        fill_transcoding_info(&state, session);
    }
    negotiation.json(&sessions)
}

/// `TranscodingInfo` of a session playing by transcode, from its
/// device's transcode (Jellyfin's `ReportTranscodingProgress`), on this
/// copy of the session: for `GET /Sessions` and the `Sessions` messages.
pub fn fill_transcoding_info(state: &AppState, session: &mut SharedSession) {
    let info = session.info();
    let transcoding = info
        .play_state
        .as_ref()
        .is_some_and(|play| play.play_method == Some(PlayMethod::Transcode));
    if !transcoding || info.now_playing_item.is_none() {
        return;
    }
    if let Some(device_id) = info.device_id.clone() {
        let transcoding_info = state
            .media
            .transcode_summaries
            .info(&device_id, &state.media.transcodes);
        session.set_transcoding_info(transcoding_info);
    }
}

/// `controllableByUserId` through `RequestHelpers.GetUserId`: absent stays
/// absent, the empty GUID means the caller, another user needs an
/// administrator (`SecurityException`, 403).
fn controlled_user_id(
    principal: &AuthorizationInfo,
    query: &QueryParams,
) -> Result<Option<Uuid>, ApiError> {
    let caller_id = user_checks::principal_user_id(principal);
    match query
        .optional::<JfGuid>("controllableByUserId")?
        .map(JfGuid::into_uuid)
    {
        None => Ok(None),
        Some(id) if id.is_nil() => Ok(Some(caller_id)),
        Some(id) if id != caller_id && !user_checks::is_admin(principal) => {
            Err(ApiError::Exception(StatusCode::FORBIDDEN))
        }
        Some(id) => Ok(Some(id)),
    }
}

/// The session a capabilities report names (`id`), or the caller's own.
/// Another session's needs an administrator (403): Jellyfin lets anyone
/// rewrite any session's capabilities, including the persistent
/// identifier flag `EnabledDevices` relies on.
async fn target_session_id(
    state: &AppState,
    auth: &RequestAuth,
    origin: &ClientOrigin,
    query: &QueryParams,
) -> Result<String, ApiError> {
    let principal = principal(auth)?;
    let named = query.get("id").filter(|id| !id.trim().is_empty());
    if let Some(id) = named
        && user_checks::is_admin(principal)
    {
        return Ok(id.to_owned());
    }
    let session = session_activity::current_session(state, principal, origin.remote_ip).await?;
    let own = session.id().to_owned();
    match named {
        Some(id) if !id.eq_ignore_ascii_case(&own) => {
            Err(ApiError::Exception(StatusCode::FORBIDDEN))
        }
        _ => Ok(own),
    }
}

/// `POST /Sessions/Capabilities?id=&playableMediaTypes=&supportedCommands=
/// &supportsMediaControl=false&supportsPersistentIdentifier=true`.
async fn post_capabilities(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let capabilities = ClientCapabilitiesDto {
        playable_media_types: query.comma_list::<MediaType>("playableMediaTypes"),
        supported_commands: query.comma_list::<GeneralCommandType>("supportedCommands"),
        supports_media_control: query
            .optional_bool("supportsMediaControl")?
            .unwrap_or(false),
        supports_persistent_identifier: query
            .optional_bool("supportsPersistentIdentifier")?
            .unwrap_or(true),
        ..ClientCapabilitiesDto::default()
    };
    let id = target_session_id(&state, &auth, &origin, &query).await?;
    state
        .sessions
        .report_capabilities(&id, capabilities)
        .map_err(|error| session_error(&error))?;
    session_events::publish(&state, SessionEvent::CapabilitiesChanged);
    Ok(no_content())
}

/// `POST /Sessions/Capabilities/Full?id=` (body `capabilities`; a missing
/// `SupportsPersistentIdentifier` is false here, unlike the query form).
async fn post_full_capabilities(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    query: QueryParams,
    body: Result<JsonBody<ClientCapabilitiesDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(capabilities) =
        body.map_err(|rejection| rejection.for_parameter("capabilities"))?;
    let id = target_session_id(&state, &auth, &origin, &query).await?;
    state
        .sessions
        .report_capabilities(&id, capabilities)
        .map_err(|error| session_error(&error))?;
    session_events::publish(&state, SessionEvent::CapabilitiesChanged);
    Ok(no_content())
}

/// `POST /Sessions/Logout`: deletes the caller's device (by token; an API
/// key has none) and ends the caller's sessions on that device (another
/// user's session there stays; Jellyfin ends every user's).
async fn logout(
    _: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    auth: RequestAuth,
) -> Result<Response, ApiError> {
    let principal = principal(&auth)?;
    let token = principal.token.clone().unwrap_or_default();
    if token.is_empty() {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    if let Some(device_id) = state
        .database
        .devices()
        .delete_by_access_token(&token)
        .await?
    {
        match principal.user_id.filter(|id| !id.is_nil()) {
            Some(user_id) => {
                session_events::end_user_device_sessions(&state, user_id, &device_id);
            }
            None => session_events::end_device_sessions(&state, &device_id),
        }
    }
    Ok(no_content())
}

/// `POST /Sessions/{sessionId}/User/{userId}`: adds a user to a session
/// (unknown session 404, its primary user 400, unknown user 404). Only
/// administrators (stricter than Jellyfin: the added user's playback is
/// then recorded from a device they may not hold).
async fn add_user(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path((session_id, user_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let user = user_checks::find_user(&state, user_id).await?;
    let name = user.as_ref().map(|user| user.username.as_str());
    state
        .sessions
        .add_user(&session_id, user_id, name)
        .map_err(|error| session_error(&error))?;
    Ok(no_content())
}

/// `DELETE /Sessions/{sessionId}/User/{userId}`: by an administrator, the
/// session's primary user or the removed user (403 otherwise; stricter
/// than Jellyfin).
async fn remove_user(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((session_id, user_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user_id: Uuid = user_checks::route_guid("userId", &user_id)?;
    let principal = &authorized.auth.info;
    let caller = user_checks::principal_user_id(principal);
    let target = remote_control::target(&state, &session_id)?;
    let allowed = user_checks::is_admin(principal)
        || (!caller.is_nil()
            && (caller == user_id || target.info().user_id == JfGuid::from(caller)));
    if !allowed {
        return Err(ApiError::Exception(StatusCode::FORBIDDEN));
    }
    state
        .sessions
        .remove_user(&session_id, user_id)
        .map_err(|error| session_error(&error))?;
    Ok(no_content())
}

/// `GET /Auth/Providers` (`RequiresElevation`): the enabled providers.
async fn auth_providers(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut providers = vec![NameIdPair {
        id: Some(DEFAULT_AUTHENTICATION_PROVIDER.to_owned()),
        name: Some("Default".to_owned()),
    }];
    // ADR 0063: each enabled external provider, by the id users name it,
    // after Default by name (as Jellyfin orders them).
    let mut external = state.database.sign_in_providers().list().await?;
    external.retain(|provider| provider.enabled);
    external.sort_by(|first, second| first.name.cmp(&second.name));
    for provider in external {
        providers.push(NameIdPair {
            id: Some(foxden_auth::authentication_provider_id(provider.id)),
            name: Some(provider.name),
        });
    }
    negotiation.json(&providers)
}

/// `GET /Auth/PasswordResetProviders` (`RequiresElevation`).
async fn password_reset_providers(
    _: Authorized<RequiresElevation>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&[NameIdPair {
        id: Some(DEFAULT_PASSWORD_RESET_PROVIDER.to_owned()),
        name: Some("Default Password Reset Provider".to_owned()),
    }])
}
