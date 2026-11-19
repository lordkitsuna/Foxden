//! `SessionRegistry`: the active sessions, in memory (Jellyfin
//! `SessionManager._activeConnections`). P4.6 adds capabilities, playback
//! state and the session endpoints.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Utc;
use jf_core::md5_guid;
use jf_model::JfGuid;
use jf_model::generated::objects::ClientCapabilitiesDto;
use jf_model::generated::objects::PlayerStateInfo;
use jf_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

/// A request's activity on a session (`LogSessionActivity`'s arguments).
#[derive(Debug, Clone, Copy)]
pub struct SessionActivity<'a> {
    pub app_name: &'a str,
    pub app_version: &'a str,
    pub device_id: &'a str,
    pub device_name: &'a str,
    pub remote_end_point: &'a str,
    pub user_id: Uuid,
    pub user_name: &'a str,
    pub server_id: &'a str,
    pub now: DateTime<Utc>,
}

/// The active sessions, keyed by client name + device id (ignoring case).
#[derive(Debug, Default)]
pub struct SessionRegistry {
    sessions: Mutex<HashMap<String, SessionInfoDto>>,
}

/// .NET `StringComparer.OrdinalIgnoreCase` key.
fn session_key(app_name: &str, device_id: &str) -> String {
    format!("{app_name}{device_id}").to_uppercase()
}

impl SessionRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SessionInfoDto>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `LogSessionActivity`: finds or starts the session and records the
    /// request on it; returns the session as `ToSessionInfoDto` shows it.
    pub fn log_activity(&self, activity: &SessionActivity<'_>) -> SessionInfoDto {
        let mut sessions = self.lock();
        let session = sessions
            .entry(session_key(activity.app_name, activity.device_id))
            .or_insert_with(|| new_session(activity));
        session.user_id = JfGuid::from(activity.user_id);
        session.user_name = Some(activity.user_name.to_owned());
        session.remote_end_point = Some(activity.remote_end_point.to_owned());
        session.client = Some(activity.app_name.to_owned());
        if !session.has_custom_device_name
            || session.device_name.as_deref().is_none_or(str::is_empty)
        {
            session.device_name = Some(activity.device_name.to_owned());
        }
        session.application_version = Some(activity.app_version.to_owned());
        session.last_activity_date = activity.now.into();
        session.clone()
    }

    /// How many sessions belong to the user.
    #[must_use]
    pub fn count_for_user(&self, user_id: Uuid) -> usize {
        let user_id = JfGuid::from(user_id);
        self.lock()
            .values()
            .filter(|session| session.user_id == user_id)
            .count()
    }

    /// Ends every session on this device, whatever its client or user
    /// (`Logout(Device)`: device ids compared ignoring case).
    pub fn end_device_sessions(&self, device_id: &str) {
        let device_id = device_id.to_uppercase();
        self.lock().retain(|_, session| {
            session
                .device_id
                .as_deref()
                .is_none_or(|id| id.to_uppercase() != device_id)
        });
    }
}

/// `CreateSessionInfo` + `OnSessionStarted`: id = MD5 of the key, the
/// device's capabilities (none reported yet: the defaults), and the
/// `SessionInfo` constructor's empty lists and play state.
fn new_session(activity: &SessionActivity<'_>) -> SessionInfoDto {
    let device_name = if activity.device_name.is_empty() {
        "Network Device"
    } else {
        activity.device_name
    };
    let key = format!("{}{}", activity.app_name, activity.device_id);
    SessionInfoDto {
        additional_users: Some(Vec::new()),
        capabilities: Some(ClientCapabilitiesDto {
            supports_persistent_identifier: true,
            ..ClientCapabilitiesDto::default()
        }),
        client: Some(activity.app_name.to_owned()),
        device_id: Some(activity.device_id.to_owned()),
        device_name: Some(device_name.to_owned()),
        id: Some(md5_guid(&key).simple().to_string()),
        is_active: true,
        now_playing_queue: Some(Vec::new()),
        now_playing_queue_full_items: Some(Vec::new()),
        play_state: Some(PlayerStateInfo::default()),
        server_id: Some(activity.server_id.to_owned()),
        ..SessionInfoDto::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn activity<'a>(app: &'a str, device: &'a str, user: Uuid) -> SessionActivity<'a> {
        SessionActivity {
            app_name: app,
            app_version: "1.0",
            device_id: device,
            device_name: "Phone",
            remote_end_point: "192.168.1.5",
            user_id: user,
            user_name: "erin",
            server_id: "s",
            now: Utc::now(),
        }
    }

    #[test]
    fn sessions_are_keyed_by_client_and_device_ignoring_case() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let first = registry.log_activity(&activity("Web", "dev", user));
        let again = registry.log_activity(&activity("WEB", "DEV", user));
        assert_eq!(first.id, again.id, "same session");
        assert_eq!(again.client.as_deref(), Some("WEB"));
        registry.log_activity(&activity("Android", "dev", user));
        assert_eq!(registry.count_for_user(user), 2);
        registry.end_device_sessions("Dev");
        assert_eq!(registry.count_for_user(user), 0);
    }

    #[test]
    fn session_id_is_the_md5_of_the_key() {
        let registry = SessionRegistry::new();
        let session = registry.log_activity(&activity("Web", "dev", Uuid::nil()));
        assert_eq!(session.id, Some(md5_guid("Webdev").simple().to_string()));
        let capabilities = session.capabilities.unwrap();
        assert!(capabilities.supports_persistent_identifier);
        assert!(session.is_active);
    }
}
