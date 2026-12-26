//! `remote_control`: commands to a session (`SessionManager`'s
//! `SendPlaystateCommand`, `SendGeneralCommand`, `SendMessageCommand`),
//! sent to the session's open WebSocket that received data last
//! (`WebSocketController.SendMessage`); a session without one gets
//! nothing. The target is found by id (404 otherwise), then
//! `check_control` decides whether the caller may control it (Jellyfin's
//! `AssertCanControl` checks nothing).

use axum::http::StatusCode;
use foxden_auth::AuthorizationInfo;
use foxden_core::PermissionKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::GeneralCommandType;
use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::GeneralCommand;
use foxden_model::generated::objects::GeneralCommandMessage;
use foxden_model::generated::objects::MessageCommand;
use foxden_model::generated::objects::PlaystateMessage;
use foxden_model::generated::objects::PlaystateRequest;
use foxden_model::generated::objects::SessionInfoDto;
use serde::Serialize;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::sessions::session_registry;
use crate::sessions::session_registry::SharedSession;
use crate::sessions::web_socket_connection;
use crate::users::user_checks;

/// `SendPlaystateCommand`: from `controlling` (the caller's session, if
/// any), whose user becomes the command's `ControllingUserId` (`N`).
///
/// # Errors
/// No session `session_id` (404).
pub fn send_playstate(
    state: &AppState,
    controlling: Option<&SessionInfoDto>,
    session_id: &str,
    mut request: PlaystateRequest,
) -> Result<(), ApiError> {
    target(state, session_id)?;
    if let Some(user) = controlling
        .map(|session| session.user_id)
        .filter(|user| !user.is_nil())
    {
        request.controlling_user_id = Some(user.into_uuid().simple().to_string());
    }
    let message = PlaystateMessage {
        data: Some(request),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::Playstate,
    };
    send(state, session_id, &message)
}

/// `SendGeneralCommand`.
///
/// # Errors
/// No session `session_id` (404).
pub fn send_general(
    state: &AppState,
    session_id: &str,
    command: GeneralCommand,
) -> Result<(), ApiError> {
    target(state, session_id)?;
    let message = GeneralCommandMessage {
        data: Some(command),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::GeneralCommand,
    };
    send(state, session_id, &message)
}

/// `SendMessageCommand`: a `DisplayMessage` general command with
/// `Header`, `Text` and, when given, `TimeoutMs`. Jellyfin leaves its
/// `ControllingUserId` empty.
///
/// # Errors
/// No session `session_id` (404).
pub fn send_message(
    state: &AppState,
    session_id: &str,
    message: MessageCommand,
) -> Result<(), ApiError> {
    let mut command = GeneralCommand {
        name: GeneralCommandType::DisplayMessage,
        controlling_user_id: JfGuid::default(),
        ..GeneralCommand::default()
    };
    command
        .arguments
        .insert("Header".to_owned(), message.header);
    command
        .arguments
        .insert("Text".to_owned(), Some(message.text));
    if let Some(timeout) = message.timeout_ms {
        command
            .arguments
            .insert("TimeoutMs".to_owned(), Some(timeout.to_string()));
    }
    send_general(state, session_id, command)
}

/// `GetSessionToRemoteControl`: the session with this id (ordinal).
///
/// # Errors
/// No such session (404).
pub fn target(state: &AppState, session_id: &str) -> Result<SharedSession, ApiError> {
    state
        .sessions
        .get(session_id)
        .ok_or(ApiError::Exception(StatusCode::NOT_FOUND))
}

/// Whether the caller may send commands to `target` (stricter than
/// Jellyfin, as `GET /Sessions?controllableByUserId=` lists them):
/// administrators and API keys any session; other users a session they
/// are in, one without a user with `EnableSharedDeviceControl`, and
/// another user's with `EnableRemoteControlOfOtherUsers`, each only on a
/// device they may use. A guest's session (which has no user) only its
/// link's creator and the users in its SyncPlay group control.
///
/// # Errors
/// The caller may not control `target` (403); the user lookup fails.
pub async fn check_control(
    state: &AppState,
    principal: &AuthorizationInfo,
    target: &SharedSession,
) -> Result<(), ApiError> {
    let forbidden = ApiError::Exception(StatusCode::FORBIDDEN);
    if principal.is_guest {
        return Err(forbidden);
    }
    if user_checks::is_admin(principal) {
        return Ok(());
    }
    let caller_id = user_checks::principal_user_id(principal);
    if caller_id.is_nil() {
        return Err(forbidden);
    }
    let Some(user) = user_checks::find_user(state, caller_id).await? else {
        return Err(forbidden);
    };
    let info = target.info();
    let allowed = match target.guest_owner() {
        Some(owner) => owner == caller_id || shares_group(state, target.id(), caller_id),
        None if info.user_id.is_nil() => {
            user.has_permission(PermissionKind::EnableSharedDeviceControl)
        }
        None => {
            session_registry::contains_user(info, JfGuid::from(caller_id))
                || user.has_permission(PermissionKind::EnableRemoteControlOfOtherUsers)
        }
    };
    let device_allowed = info
        .device_id
        .as_deref()
        .is_none_or(|id| id.trim().is_empty() || user_checks::can_access_device(state, &user, id));
    if allowed && device_allowed {
        Ok(())
    } else {
        Err(forbidden)
    }
}

/// Whether the session `session_id` is in a SyncPlay group with a
/// session of `user_id`.
#[must_use]
pub fn shares_group(state: &AppState, session_id: &str, user_id: Uuid) -> bool {
    let member = foxden_sync_play::SessionId::new(session_id);
    state.sync_play.read(|groups| {
        groups
            .group_of(&member)
            .is_some_and(|group| group.user_ids().contains(&user_id))
    })
}

/// Sends `message` to the session's latest socket, if it has one.
///
/// # Errors
/// The message does not serialize (never).
pub fn send(state: &AppState, session_id: &str, message: &impl Serialize) -> Result<(), ApiError> {
    let text =
        serde_json::to_string(message).map_err(|error| ApiError::Internal(error.to_string()))?;
    state.session_sockets.send(session_id, text);
    Ok(())
}
