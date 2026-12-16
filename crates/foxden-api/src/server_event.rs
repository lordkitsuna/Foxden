//! `ServerEvent`: what happened on the server, as plugins hear of it
//! (ADR 0061). The types are named after the notification types of
//! Jellyfin's Webhook plugin, so plugins written for it map over; the
//! data is kept small, ids in Jellyfin's `N` form, and a plugin asks the
//! API for the rest.

use chrono::DateTime;
use chrono::Utc;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::TaskResult;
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
    /// A plugin registered for the first time.
    PluginInstalled(PluginEvent),
    /// A plugin registered with another version.
    PluginUpdated(PluginEvent),
    /// An administrator uninstalled (forgot) a plugin.
    PluginUninstalled(PluginEvent),
    /// An administrator enabled a plugin (ours).
    PluginEnabled(PluginEvent),
    /// An administrator disabled a plugin (ours); it should pause.
    PluginDisabled(PluginEvent),
    /// A plugin's configuration was saved (ours); it should read it again.
    PluginConfigurationChanged(PluginEvent),
}

impl ServerEvent {
    /// Every event type's name, as `Type` gives it.
    pub const TYPES: &[&str] = &[
        "ItemAdded",
        "ItemUpdated",
        "ItemDeleted",
        "PlaybackStart",
        "PlaybackProgress",
        "PlaybackStop",
        "UserDataSaved",
        "UserCreated",
        "UserUpdated",
        "UserDeleted",
        "UserPasswordChanged",
        "UserLockedOut",
        "AuthenticationSuccess",
        "AuthenticationFailure",
        "SessionStart",
        "SessionEnd",
        "TaskCompleted",
        "PluginInstalled",
        "PluginUpdated",
        "PluginUninstalled",
        "PluginEnabled",
        "PluginDisabled",
        "PluginConfigurationChanged",
    ];

    /// The event's type name (`Type`).
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::ItemAdded(_) => "ItemAdded",
            Self::ItemUpdated(_) => "ItemUpdated",
            Self::ItemDeleted(_) => "ItemDeleted",
            Self::PlaybackStart(_) => "PlaybackStart",
            Self::PlaybackProgress(_) => "PlaybackProgress",
            Self::PlaybackStop(_) => "PlaybackStop",
            Self::UserDataSaved(_) => "UserDataSaved",
            Self::UserCreated(_) => "UserCreated",
            Self::UserUpdated(_) => "UserUpdated",
            Self::UserDeleted(_) => "UserDeleted",
            Self::UserPasswordChanged(_) => "UserPasswordChanged",
            Self::UserLockedOut(_) => "UserLockedOut",
            Self::AuthenticationSuccess(_) => "AuthenticationSuccess",
            Self::AuthenticationFailure(_) => "AuthenticationFailure",
            Self::SessionStart(_) => "SessionStart",
            Self::SessionEnd(_) => "SessionEnd",
            Self::TaskCompleted(_) => "TaskCompleted",
            Self::PluginInstalled(_) => "PluginInstalled",
            Self::PluginUpdated(_) => "PluginUpdated",
            Self::PluginUninstalled(_) => "PluginUninstalled",
            Self::PluginEnabled(_) => "PluginEnabled",
            Self::PluginDisabled(_) => "PluginDisabled",
            Self::PluginConfigurationChanged(_) => "PluginConfigurationChanged",
        }
    }
}

/// A plugin that changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PluginEvent {
    /// The plugin's own GUID.
    pub id: JfGuid,
    pub name: String,
    /// As `/Plugins` gives it.
    pub version: String,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn playback(item_id: JfGuid) -> PlaybackEvent {
        PlaybackEvent {
            session_id: "s".to_owned(),
            user_id: None,
            user_name: None,
            device_id: None,
            device_name: None,
            client: None,
            item_id,
            item_name: None,
            play_session_id: None,
            position_ticks: None,
            is_paused: false,
        }
    }

    fn session() -> SessionDetails {
        SessionDetails {
            session_id: "s".to_owned(),
            user_id: None,
            user_name: None,
            device_id: None,
            device_name: None,
            client: None,
            remote_end_point: None,
        }
    }

    /// One event of every type.
    fn samples() -> Vec<ServerEvent> {
        let id = JfGuid::from(uuid::Uuid::from_u128(1));
        let item = ItemEvent {
            id,
            name: "Heat".to_owned(),
            kind: BaseItemKind::Movie,
            parent_id: None,
        };
        let playback = playback(id);
        let plugin = PluginEvent {
            id,
            name: "Chat".to_owned(),
            version: "1.0".to_owned(),
        };
        let user = UserEvent {
            user_id: id,
            user_name: "anna".to_owned(),
        };
        let sign_in = AuthenticationEvent {
            user_id: None,
            user_name: "anna".to_owned(),
            device_name: None,
            client: None,
            remote_end_point: None,
        };
        let session = session();
        vec![
            ServerEvent::ItemAdded(item.clone()),
            ServerEvent::ItemUpdated(item.clone()),
            ServerEvent::ItemDeleted(item),
            ServerEvent::PlaybackStart(playback.clone()),
            ServerEvent::PlaybackProgress(playback.clone()),
            ServerEvent::PlaybackStop(playback),
            ServerEvent::UserDataSaved(UserDataEvent {
                user_id: id,
                item_id: id,
                save_reason: UserDataReason::TogglePlayed,
            }),
            ServerEvent::UserCreated(user.clone()),
            ServerEvent::UserUpdated(user.clone()),
            ServerEvent::UserDeleted(user.clone()),
            ServerEvent::UserPasswordChanged(user.clone()),
            ServerEvent::UserLockedOut(user),
            ServerEvent::AuthenticationSuccess(sign_in.clone()),
            ServerEvent::AuthenticationFailure(sign_in),
            ServerEvent::SessionStart(session.clone()),
            ServerEvent::SessionEnd(session),
            ServerEvent::TaskCompleted(TaskResult::default()),
            ServerEvent::PluginInstalled(plugin.clone()),
            ServerEvent::PluginUpdated(plugin.clone()),
            ServerEvent::PluginUninstalled(plugin.clone()),
            ServerEvent::PluginEnabled(plugin.clone()),
            ServerEvent::PluginDisabled(plugin.clone()),
            ServerEvent::PluginConfigurationChanged(plugin),
        ]
    }

    #[test]
    fn type_names_match_the_serialized_types() {
        let samples = samples();
        assert_eq!(
            samples.len(),
            ServerEvent::TYPES.len(),
            "one sample per type"
        );
        for event in &samples {
            let json = serde_json::to_value(event).expect("serializes");
            assert_eq!(json["Type"], event.type_name());
            assert!(
                ServerEvent::TYPES.contains(&event.type_name()),
                "{}",
                event.type_name()
            );
        }
    }
}
