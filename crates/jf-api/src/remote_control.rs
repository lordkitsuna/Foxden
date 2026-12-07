//! `remote_control`: commands to a session (`SessionManager`'s
//! `SendPlaystateCommand`, `SendGeneralCommand`, `SendMessageCommand`),
//! sent to the session's open WebSocket that received data last
//! (`WebSocketController.SendMessage`); a session without one gets
//! nothing. The target is found by id (404 otherwise); `AssertCanControl`
//! checks nothing more.

use jf_model::JfGuid;
use jf_model::generated::enums::GeneralCommandType;
use jf_model::generated::enums::SessionMessageType;
use jf_model::generated::objects::GeneralCommand;
use jf_model::generated::objects::GeneralCommandMessage;
use jf_model::generated::objects::MessageCommand;
use jf_model::generated::objects::PlaystateMessage;
use jf_model::generated::objects::PlaystateRequest;
use jf_model::generated::objects::SessionInfoDto;
use serde::Serialize;

use crate::ApiError;
use crate::AppState;
use crate::web_socket_connection;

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
pub fn target(state: &AppState, session_id: &str) -> Result<SessionInfoDto, ApiError> {
    state
        .sessions
        .get(session_id)
        .ok_or(ApiError::Exception(axum::http::StatusCode::NOT_FOUND))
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
