//! `ServerEvent`: what happened on the server, as plugins hear of it
//! (ADR 0061). The types are named after the notification types of
//! Jellyfin's Webhook plugin, so plugins written for it map over; the
//! data is kept small, ids in Jellyfin's `N` form, and a plugin asks the
//! API for the rest.

use chrono::DateTime;
use chrono::Utc;
use jf_model::JfGuid;
use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::TaskResult;
use serde::Serialize;

/// One server event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "Type", content = "Data")]
pub enum ServerEvent {
    /// A scan or an edit added an item.
    ItemAdded(ItemEvent),
    /// A scan, a refresh or an edit changed an item.
    ItemUpdated(ItemEvent),
    /// An item left the library.
    ItemDeleted(ItemEvent),
    /// A client reported playback starting.
    PlaybackStart(PlaybackEvent),
    /// A client reported playback progress (not the server's automatic
    /// progress between reports).
    PlaybackProgress(PlaybackEvent),
    /// Playback stopped.
    PlaybackStop(PlaybackEvent),
    /// A user's data for an item was saved.
    UserDataSaved(UserDataEvent),
    UserCreated(UserEvent),
    /// A user's name, configuration or policy changed (Jellyfin: a
    /// rename only).
    UserUpdated(UserEvent),
    UserDeleted(UserEvent),
    UserPasswordChanged(UserEvent),
    /// Failed sign-ins disabled a user.
    UserLockedOut(UserEvent),
    /// A user signed in.
    AuthenticationSuccess(AuthenticationEvent),
    /// A sign-in with a wrong name or password.
    AuthenticationFailure(AuthenticationEvent),
    /// A session started.
    SessionStart(SessionDetails),
    /// A session ended.
    SessionEnd(SessionDetails),
    /// A scheduled task ended, as `/ScheduledTasks` reports it.
    TaskCompleted(TaskResult),
}

/// An item that changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ItemEvent {
    pub id: JfGuid,
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: BaseItemKind,
    pub parent_id: Option<JfGuid>,
}

/// A playback report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackEvent {
    pub session_id: String,
    /// The session's user (none for an API key's session).
    pub user_id: Option<JfGuid>,
    pub user_name: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub client: Option<String>,
    pub item_id: JfGuid,
    pub item_name: Option<String>,
    pub play_session_id: Option<String>,
    pub position_ticks: Option<i64>,
    pub is_paused: bool,
}

/// Why user data was saved (Jellyfin's `UserDataSaveReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UserDataReason {
    PlaybackStart,
    PlaybackProgress,
    PlaybackFinished,
    TogglePlayed,
    UpdateUserRating,
    UpdateUserData,
}

/// A user's data for an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserDataEvent {
    pub user_id: JfGuid,
    pub item_id: JfGuid,
    pub save_reason: UserDataReason,
}

/// A user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserEvent {
    pub user_id: JfGuid,
    pub user_name: String,
}

/// A sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthenticationEvent {
    /// The user signed in (none for a failure).
    pub user_id: Option<JfGuid>,
    /// The name signed in with.
    pub user_name: String,
    pub device_name: Option<String>,
    pub client: Option<String>,
    pub remote_end_point: Option<String>,
}

/// A session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SessionDetails {
    pub session_id: String,
    pub user_id: Option<JfGuid>,
    pub user_name: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub client: Option<String>,
    pub remote_end_point: Option<String>,
}

/// A published event: its number (one more than the last), time and
/// content.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct EventRecord {
    pub sequence: u64,
    pub date: DateTime<Utc>,
    #[serde(flatten)]
    pub event: ServerEvent,
}
