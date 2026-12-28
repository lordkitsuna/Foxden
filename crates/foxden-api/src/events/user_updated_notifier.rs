//! `UserUpdatedNotifier`: after a user changed (a rename, the user's
//! configuration or policy), every session the user is in gets
//! `UserUpdated` with the user's `UserDto`, so open apps refresh their
//! cached user. Jellyfin's `SendMessageToUserSessions` picks the sessions
//! whose user or additional users include the user.

use foxden_model::generated::enums::SessionMessageType;
use foxden_model::generated::objects::UserUpdatedMessage;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::sessions::session_events;
use crate::sessions::web_socket_connection;
use crate::user_dto;
use crate::users::user_checks;

/// Sends `UserUpdated` with the stored user to the user's sessions;
/// nothing when the user is in none or no longer exists.
///
/// # Errors
/// The user cannot be read or the message cannot be written.
pub async fn send(state: &AppState, user_id: Uuid) -> Result<(), ApiError> {
    if state.sessions.session_ids_of_user(user_id).is_empty() {
        return Ok(());
    }
    let Some(user) = user_checks::find_user(state, user_id).await? else {
        return Ok(());
    };
    let message = UserUpdatedMessage {
        data: Some(user_dto(&user, &state.config.server(), &state.identity.id)),
        message_id: web_socket_connection::new_message_id(),
        message_type: SessionMessageType::UserUpdated,
    };
    let text =
        serde_json::to_string(&message).map_err(|error| ApiError::Internal(error.to_string()))?;
    session_events::send_to_user(state, user_id, &text);
    Ok(())
}
