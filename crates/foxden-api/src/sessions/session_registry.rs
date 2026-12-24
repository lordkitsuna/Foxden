//! `SessionRegistry`: the active sessions and the capabilities devices
//! reported, in memory (Jellyfin `SessionManager._activeConnections` and
//! `DeviceManager._capabilitiesMap`). Nothing survives a restart, as in
//! Jellyfin.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use foxden_model::JfGuid;
use foxden_model::generated::objects::ClientCapabilitiesDto;
use foxden_model::generated::objects::DeviceProfile;
use foxden_model::generated::objects::PlayerStateInfo;
use foxden_model::generated::objects::SessionInfoDto;
use foxden_model::generated::objects::SessionUserInfo;
use thiserror::Error;
use uuid::Uuid;

/// The user a session belongs to.
#[derive(Debug, Clone, Copy)]
pub struct SessionUser<'a> {
    pub id: Uuid,
    pub name: &'a str,
}

/// A request's activity on a session (`LogSessionActivity`'s arguments).
#[derive(Debug, Clone, Copy)]
pub struct SessionActivity<'a> {
    pub app_name: &'a str,
    pub app_version: &'a str,
    pub device_id: &'a str,
    pub device_name: &'a str,
    /// The device's custom name (`DeviceOptions.CustomName`), used when a
    /// session starts.
    pub custom_device_name: Option<&'a str>,
    /// `None` when the caller passes no address (QuickConnect).
    pub remote_end_point: Option<&'a str>,
    /// `None` for an API key's session.
    pub user: Option<SessionUser<'a>>,
    pub server_id: &'a str,
    pub now: DateTime<Utc>,
}

/// Why a session operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionError {
    /// `ResourceNotFoundException` (404).
    #[error("Session {0} not found.")]
    NotFound(String),
    /// `ArgumentException` (400).
    #[error("The requested user is already the primary user of the session.")]
    PrimaryUser,
    /// The user to add does not exist (404; Jellyfin dereferences null: 500).
    #[error("User not found")]
    UnknownUser,
}

#[derive(Debug, Default)]
struct State {
    /// Keyed by client name + device id (`OrdinalIgnoreCase`).
    sessions: HashMap<String, SessionInfoDto>,
    /// Keyed by device id (ordinal).
    capabilities: HashMap<String, ClientCapabilitiesDto>,
    /// Sessions with a session controller (an open WebSocket), by id.
    controlled: HashSet<String>,
    /// When each user's last activity was last written to the database:
    /// it is written at most once a minute, not on every request.
    activity_written: HashMap<Uuid, DateTime<Utc>>,
}

/// What a change did to the sessions (Jellyfin's `SessionManager`
/// events the session listener follows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    /// `SessionStarted`.
    Started,
    /// `SessionActivity`: a request more than 10 seconds after the last.
    Activity,
    /// `SessionEnded`.
    Ended,
    /// `CapabilitiesChanged`.
    CapabilitiesChanged,
    /// `PlaybackStart`.
    PlaybackStarted,
    /// `PlaybackProgress` from a report (not an automatic one).
    PlaybackProgress,
    /// `PlaybackProgress` from automatic progress (`IsAutomated`).
    AutomatedProgress,
    /// `PlaybackStopped`.
    PlaybackStopped,
}

/// `log_activity`'s result: the session as shown, what happened, and the
/// session that ended to make room for it.
#[derive(Debug, Clone)]
pub struct LoggedActivity {
    pub session: SessionInfoDto,
    pub event: Option<SessionEvent>,
    pub ended: Option<SessionInfoDto>,
    /// The user's last activity is due to be written (more than 60
    /// seconds since this server last wrote it).
    pub write_user_activity: bool,
}

/// How many sessions one user may have: starting another ends the user's
/// least recently active session without an open socket. Jellyfin keeps
/// every session until it is logged out, so a client naming itself
/// differently on each request would grow the list without end.
pub const MAX_SESSIONS_PER_USER: usize = 32;

/// Whether a session has a session controller (`WebSocketController`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Controller {
    /// A WebSocket of the session is open.
    Connected,
    /// Its last WebSocket closed.
    Gone,
}

/// The active sessions.
#[derive(Debug, Default)]
pub struct SessionRegistry {
    state: Mutex<State>,
}

/// .NET `StringComparer.OrdinalIgnoreCase` key.
fn session_key(app_name: &str, device_id: &str) -> String {
    format!("{app_name}{device_id}").to_uppercase()
}

/// `new ClientCapabilities()`: unlike `ClientCapabilitiesDto`, it supports
/// a persistent identifier by default.
#[must_use]
pub fn default_capabilities() -> ClientCapabilitiesDto {
    ClientCapabilitiesDto {
        supports_persistent_identifier: true,
        ..ClientCapabilitiesDto::default()
    }
}

/// `SessionInfo.ContainsUser`: the primary or an additional user.
#[must_use]
pub fn contains_user(session: &SessionInfoDto, user_id: JfGuid) -> bool {
    session.user_id == user_id
        || session
            .additional_users
            .iter()
            .flatten()
            .any(|user| user.user_id == user_id)
}

impl SessionRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `LogSessionActivity`: finds or starts the session and records the
    /// request on it; returns the session as `ToSessionInfoDto` shows it.
    pub fn log_activity(&self, activity: &SessionActivity<'_>) -> LoggedActivity {
        let mut state = self.lock();
        let capabilities = state
            .capabilities
            .get(activity.device_id)
            .cloned()
            .unwrap_or_else(default_capabilities);
        let key = session_key(activity.app_name, activity.device_id);
        let event = match state.sessions.get(&key) {
            None => Some(SessionEvent::Started),
            Some(known) => {
                let last = known.last_activity_date.into_datetime();
                (activity.now - last > Duration::seconds(10)).then_some(SessionEvent::Activity)
            }
        };
        let ended = match activity.user {
            Some(user) if event == Some(SessionEvent::Started) => make_room(&mut state, user.id),
            _ => None,
        };
        let session = state
            .sessions
            .entry(key)
            .or_insert_with(|| new_session(activity, capabilities));
        session.user_id = JfGuid::from(activity.user.map_or_else(Uuid::nil, |user| user.id));
        session.user_name = activity.user.map(|user| user.name.to_owned());
        session.remote_end_point = activity.remote_end_point.map(str::to_owned);
        session.client = Some(activity.app_name.to_owned());
        if !session.has_custom_device_name
            || session.device_name.as_deref().is_none_or(str::is_empty)
        {
            session.device_name = Some(activity.device_name.to_owned());
        }
        session.application_version = Some(activity.app_version.to_owned());
        if activity.user.is_none() {
            session.additional_users = Some(Vec::new());
        }
        session.last_activity_date = activity.now.into();
        let session = session.clone();
        let write_user_activity = activity.user.is_some_and(|user| {
            let due = state
                .activity_written
                .get(&user.id)
                .is_none_or(|written| activity.now - *written > Duration::seconds(60));
            if due {
                state.activity_written.insert(user.id, activity.now);
            }
            due
        });
        LoggedActivity {
            session,
            event,
            ended,
            write_user_activity,
        }
    }

    /// Whether the client `app_name` on `device_id` has a session.
    #[must_use]
    pub fn has_session(&self, app_name: &str, device_id: &str) -> bool {
        self.lock()
            .sessions
            .contains_key(&session_key(app_name, device_id))
    }

    /// A copy of the session `session_id`.
    #[must_use]
    pub fn get(&self, session_id: &str) -> Option<SessionInfoDto> {
        let mut state = self.lock();
        find(&mut state, session_id).ok().cloned()
    }

    /// Whether the session `session_id` exists.
    #[must_use]
    pub fn contains(&self, session_id: &str) -> bool {
        let mut state = self.lock();
        find(&mut state, session_id).is_ok()
    }

    /// What `read` takes from the session `session_id`, without copying
    /// the whole session (its queue's items can be a megabyte).
    ///
    /// # Errors
    /// The session does not exist.
    pub fn with_session<T>(
        &self,
        session_id: &str,
        read: impl FnOnce(&SessionInfoDto) -> T,
    ) -> Result<T, SessionError> {
        let mut state = self.lock();
        Ok(read(find(&mut state, session_id)?))
    }

    /// Runs `change` on the session `session_id` (`GetSession`: 404 when
    /// it is gone).
    ///
    /// # Errors
    /// The session does not exist.
    pub fn update<T>(
        &self,
        session_id: &str,
        change: impl FnOnce(&mut SessionInfoDto) -> T,
    ) -> Result<T, SessionError> {
        let mut state = self.lock();
        Ok(change(find(&mut state, session_id)?))
    }

    /// Every session, in no particular order.
    #[must_use]
    pub fn all(&self) -> Vec<SessionInfoDto> {
        self.lock().sessions.values().cloned().collect()
    }

    /// The ids of the sessions the user is in, as primary or additional
    /// user (`SessionInfo.ContainsUser`).
    #[must_use]
    pub fn session_ids_of_user(&self, user_id: Uuid) -> Vec<String> {
        let user_id = JfGuid::from(user_id);
        let mut ids = Vec::new();
        for session in self.lock().sessions.values() {
            let additional = session
                .additional_users
                .iter()
                .flatten()
                .any(|user| user.user_id == user_id);
            if session.user_id == user_id || additional {
                ids.extend(session.id.clone());
            }
        }
        ids
    }

    /// Every session's id.
    #[must_use]
    pub fn session_ids(&self) -> Vec<String> {
        let state = self.lock();
        state
            .sessions
            .values()
            .filter_map(|session| session.id.clone())
            .collect()
    }

    /// The users in any session, primary or additional, each once.
    #[must_use]
    pub fn user_ids(&self) -> Vec<Uuid> {
        let mut users: Vec<Uuid> = Vec::new();
        for session in self.lock().sessions.values() {
            let additional = session.additional_users.iter().flatten();
            let ids = std::iter::once(session.user_id).chain(additional.map(|user| user.user_id));
            for id in ids {
                let id = id.into_uuid();
                if !id.is_nil() && !users.contains(&id) {
                    users.push(id);
                }
            }
        }
        users
    }

    /// The sessions' primary users, each once (none for API keys).
    #[must_use]
    pub fn primary_user_ids(&self) -> Vec<Uuid> {
        let mut users: Vec<Uuid> = Vec::new();
        for session in self.lock().sessions.values() {
            let user = session.user_id.into_uuid();
            if !user.is_nil() && !users.contains(&user) {
                users.push(user);
            }
        }
        users
    }

    /// How many sessions belong to the user.
    #[must_use]
    pub fn count_for_user(&self, user_id: Uuid) -> usize {
        let user_id = JfGuid::from(user_id);
        self.lock()
            .sessions
            .values()
            .filter(|session| session.user_id == user_id)
            .count()
    }

    /// Whether the device's reported capabilities (default: yes) allow
    /// a persistent identifier.
    #[must_use]
    pub fn supports_persistent_identifier(&self, device_id: &str) -> bool {
        self.lock()
            .capabilities
            .get(device_id)
            .is_none_or(|capabilities| capabilities.supports_persistent_identifier)
    }

    /// The device profile the device reported with its capabilities.
    #[must_use]
    pub fn device_profile(&self, device_id: &str) -> Option<DeviceProfile> {
        self.lock()
            .capabilities
            .get(device_id)
            .and_then(|capabilities| capabilities.device_profile.clone())
    }

    /// The icon URL the device reported with its capabilities.
    #[must_use]
    pub fn icon_url(&self, device_id: &str) -> Option<String> {
        self.lock()
            .capabilities
            .get(device_id)
            .and_then(|capabilities| capabilities.icon_url.clone())
    }

    /// `ReportCapabilities`: the session's capabilities, also kept for its
    /// device's future sessions.
    ///
    /// # Errors
    /// No session has this id.
    pub fn report_capabilities(
        &self,
        session_id: &str,
        capabilities: ClientCapabilitiesDto,
    ) -> Result<(), SessionError> {
        let mut state = self.lock();
        let session = find(&mut state, session_id)?;
        session.capabilities = Some(capabilities.clone());
        session.playable_media_types = capabilities.playable_media_types.clone();
        session.supported_commands = capabilities.supported_commands.clone();
        let device_id = session.device_id.clone().unwrap_or_default();
        let controlled = state.controlled.contains(session_id);
        if let Ok(session) = find(&mut state, session_id) {
            set_control_flags(session, controlled);
        }
        state.capabilities.insert(device_id, capabilities);
        Ok(())
    }

    /// `EnsureController` and a controller's last socket closing: while a
    /// WebSocket is open the session is active and supports media and
    /// remote control as its capabilities say; once the last one closes
    /// the session ends (`CloseIfNeededAsync`). False when the session no
    /// longer exists.
    pub fn set_controller(&self, session_id: &str, controller: Controller) -> bool {
        let mut state = self.lock();
        match controller {
            Controller::Connected => {
                let Ok(session) = find(&mut state, session_id) else {
                    return false;
                };
                set_control_flags(session, true);
                state.controlled.insert(session_id.to_owned());
                true
            }
            Controller::Gone => {
                state.controlled.remove(session_id);
                let before = state.sessions.len();
                state
                    .sessions
                    .retain(|_, session| session.id.as_deref() != Some(session_id));
                state.sessions.len() < before
            }
        }
    }

    /// `AddAdditionalUser`: `name` is `None` for a user that does not exist,
    /// which fails only once the session checks pass and the user is not
    /// already there.
    ///
    /// # Errors
    /// No such session, the user is its primary user, or it does not exist.
    pub fn add_user(
        &self,
        session_id: &str,
        user_id: Uuid,
        name: Option<&str>,
    ) -> Result<(), SessionError> {
        let mut state = self.lock();
        let session = find(&mut state, session_id)?;
        let user_id = JfGuid::from(user_id);
        if session.user_id == user_id {
            return Err(SessionError::PrimaryUser);
        }
        let users = session.additional_users.get_or_insert_with(Vec::new);
        if users.iter().all(|existing| existing.user_id != user_id) {
            let name = name.ok_or(SessionError::UnknownUser)?;
            users.push(SessionUserInfo {
                user_id,
                user_name: Some(name.to_owned()),
            });
        }
        Ok(())
    }

    /// `RemoveAdditionalUser`.
    ///
    /// # Errors
    /// No such session, or the user is its primary user.
    pub fn remove_user(&self, session_id: &str, user_id: Uuid) -> Result<(), SessionError> {
        let mut state = self.lock();
        let session = find(&mut state, session_id)?;
        let user_id = JfGuid::from(user_id);
        if session.user_id == user_id {
            return Err(SessionError::PrimaryUser);
        }
        if let Some(users) = &mut session.additional_users {
            users.retain(|user| user.user_id != user_id);
        }
        Ok(())
    }

    /// A device's custom name changed (`OnDeviceManagerDeviceOptionsUpdated`,
    /// device id ordinal): a name applies at once; clearing it only clears
    /// `HasCustomDeviceName`, so the next activity restores the client's name.
    pub fn apply_custom_name(&self, device_id: &str, custom_name: Option<&str>) {
        let custom_name = custom_name.filter(|name| !name.trim().is_empty());
        for session in self.lock().sessions.values_mut() {
            if session.device_id.as_deref() != Some(device_id) {
                continue;
            }
            session.has_custom_device_name = custom_name.is_some();
            if let Some(name) = custom_name {
                session.device_name = Some(name.to_owned());
            }
        }
    }

    /// Ends every session on this device, whatever its client or user
    /// (`Logout(Device)`: device ids compared ignoring case); the sessions
    /// that ended.
    pub fn end_device_sessions(&self, device_id: &str) -> Vec<SessionInfoDto> {
        let device_id = device_id.to_uppercase();
        let mut state = self.lock();
        let mut ended = Vec::new();
        state.sessions.retain(|_, session| {
            let keep = session
                .device_id
                .as_deref()
                .is_none_or(|id| id.to_uppercase() != device_id);
            if !keep {
                ended.push(session.clone());
            }
            keep
        });
        ended
    }
}

/// Ends `user`'s least recently active session without a socket when the
/// user has [`MAX_SESSIONS_PER_USER`]; the session that ended.
fn make_room(state: &mut State, user: Uuid) -> Option<SessionInfoDto> {
    let user = JfGuid::from(user);
    let mut count = 0;
    let mut oldest: Option<(&String, &SessionInfoDto)> = None;
    for (key, session) in &state.sessions {
        if session.user_id != user {
            continue;
        }
        count += 1;
        let controlled = session
            .id
            .as_ref()
            .is_some_and(|id| state.controlled.contains(id));
        let older = oldest.is_none_or(|(_, found)| {
            session.last_activity_date.into_datetime() < found.last_activity_date.into_datetime()
        });
        if !controlled && older {
            oldest = Some((key, session));
        }
    }
    if count < MAX_SESSIONS_PER_USER {
        return None;
    }
    let key = oldest?.0.clone();
    state.sessions.remove(&key)
}

/// `SessionInfo.IsActive`, `SupportsMediaControl` and
/// `SupportsRemoteControl` with or without an open controller.
fn set_control_flags(session: &mut SessionInfoDto, controlled: bool) {
    let media_control = controlled
        && session
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.supports_media_control);
    session.is_active = true;
    session.supports_media_control = media_control;
    session.supports_remote_control = media_control;
}

/// `GetSession(sessionId)`: by id, ordinal.
fn find<'state>(
    state: &'state mut State,
    session_id: &str,
) -> Result<&'state mut SessionInfoDto, SessionError> {
    state
        .sessions
        .values_mut()
        .find(|session| session.id.as_deref() == Some(session_id))
        .ok_or_else(|| SessionError::NotFound(session_id.to_owned()))
}

/// `SessionManager.GetSessions`' filters.
#[derive(Debug, Clone, Copy)]
pub struct SessionFilter<'a> {
    /// `deviceId`, ignoring case.
    pub device_id: Option<&'a str>,
    /// The caller: `None` for an API key (an administrator who may control
    /// others).
    pub caller: Option<SessionCaller>,
    /// `controllableByUserId`, already checked against the caller.
    pub controllable_by: Option<ControlledUser<'a>>,
    /// `activeWithinSeconds` (> 0), against `now`.
    pub active_within_seconds: Option<i32>,
    pub now: DateTime<Utc>,
}

/// The calling user's relevant permissions.
#[derive(Debug, Clone, Copy)]
pub struct SessionCaller {
    pub id: Uuid,
    pub is_admin: bool,
    pub can_control_others: bool,
}

/// The user a `controllableByUserId` query names.
#[derive(Clone, Copy)]
pub struct ControlledUser<'a> {
    pub enable_shared_device_control: bool,
    /// Whether the caller may use a device (`CanAccessDevice`); `None` for
    /// an API key.
    pub can_access_device: Option<&'a dyn Fn(&str) -> bool>,
}

impl std::fmt::Debug for ControlledUser<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControlledUser")
            .field(
                "enable_shared_device_control",
                &self.enable_shared_device_control,
            )
            .field("checks_devices", &self.can_access_device.is_some())
            .finish()
    }
}

/// `GetSessions` after the caller and the controlled user were found.
#[must_use]
pub fn filter_sessions(
    sessions: Vec<SessionInfoDto>,
    filter: &SessionFilter<'_>,
) -> Vec<SessionInfoDto> {
    let caller_id = JfGuid::from(filter.caller.map_or_else(Uuid::nil, |caller| caller.id));
    let is_admin = filter.caller.is_none_or(|caller| caller.is_admin);
    let can_control_others = filter.caller.is_none_or(|caller| caller.can_control_others);
    let own =
        |session: &SessionInfoDto| session.user_id.is_nil() || contains_user(session, caller_id);
    let minimum_activity = filter
        .active_within_seconds
        .filter(|seconds| *seconds > 0)
        .map(|seconds| filter.now - Duration::seconds(i64::from(seconds)));
    let mut kept = Vec::new();
    for session in sessions {
        if let Some(device_id) = filter.device_id.filter(|id| !id.is_empty())
            && session
                .device_id
                .as_deref()
                .is_none_or(|id| id.to_uppercase() != device_id.to_uppercase())
        {
            continue;
        }
        let visible = match &filter.controllable_by {
            Some(controlled) => {
                session.supports_remote_control
                    && (controlled.enable_shared_device_control || !session.user_id.is_nil())
                    && (can_control_others || own(&session))
                    && controlled.can_access_device.is_none_or(|can_access| {
                        session
                            .device_id
                            .as_deref()
                            .is_none_or(|id| id.trim().is_empty() || can_access(id))
                    })
            }
            None => is_admin || own(&session),
        };
        let recent = minimum_activity
            .is_none_or(|minimum| session.last_activity_date.into_datetime() >= minimum);
        if visible && recent {
            kept.push(session);
        }
    }
    kept
}

/// `CreateSessionInfo` + `OnSessionStarted`: id = MD5 of the key, the
/// device's reported (or default) capabilities, the custom device name if
/// any, and the `SessionInfo` constructor's empty lists and play state.
fn new_session(
    activity: &SessionActivity<'_>,
    capabilities: ClientCapabilitiesDto,
) -> SessionInfoDto {
    let custom_name = activity.custom_device_name.filter(|name| !name.is_empty());
    let device_name = match custom_name {
        Some(name) => name,
        None if activity.device_name.is_empty() => "Network Device",
        None => activity.device_name,
    };
    let key = format!("{}{}", activity.app_name, activity.device_id);
    SessionInfoDto {
        additional_users: Some(Vec::new()),
        playable_media_types: capabilities.playable_media_types.clone(),
        supported_commands: capabilities.supported_commands.clone(),
        capabilities: Some(capabilities),
        client: Some(activity.app_name.to_owned()),
        device_id: Some(activity.device_id.to_owned()),
        device_name: Some(device_name.to_owned()),
        has_custom_device_name: custom_name.is_some(),
        id: Some(foxden_core::md5_guid(&key).simple().to_string()),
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
            custom_device_name: None,
            remote_end_point: Some("192.168.1.5"),
            user: Some(SessionUser {
                id: user,
                name: "erin",
            }),
            server_id: "s",
            now: Utc::now(),
        }
    }

    #[test]
    fn a_users_activity_is_written_once_a_minute() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let start = Utc::now();
        let at = |seconds: i64, app: &'static str| {
            let mut request = activity(app, "dev", user);
            request.now = start + Duration::seconds(seconds);
            registry.log_activity(&request).write_user_activity
        };
        assert!(at(0, "Web"), "the first request writes");
        assert!(!at(5, "Web"));
        assert!(
            !at(30, "Phone"),
            "the minute is the user's, not a session's"
        );
        assert!(at(61, "Web"));
        assert!(!at(62, "Web"));
        assert!(!registry.has_session("Tablet", "dev"));
        assert!(registry.has_session("web", "DEV"), "named ignoring case");
    }

    #[test]
    fn a_user_has_a_bounded_number_of_sessions() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let start = Utc::now();
        let mut first = None;
        for index in 0..MAX_SESSIONS_PER_USER {
            let app = format!("App {index}");
            let mut request = activity(&app, "dev", user);
            request.now = start + Duration::seconds(i64::try_from(index).expect("small"));
            let logged = registry.log_activity(&request);
            assert!(logged.ended.is_none());
            first.get_or_insert(logged.session);
        }
        let first = first.expect("sessions");
        let first_id = first.id.as_deref().expect("id");
        assert!(registry.set_controller(first_id, Controller::Connected));
        let mut request = activity("One more", "dev", user);
        request.now = start + Duration::hours(1);
        let ended = registry.log_activity(&request).ended.expect("room made");
        assert_eq!(
            ended.client.as_deref(),
            Some("App 1"),
            "the oldest without a socket"
        );
        assert_eq!(registry.count_for_user(user), MAX_SESSIONS_PER_USER);
        assert!(registry.get(first_id).is_some(), "the connected one stays");
    }

    #[test]
    fn sessions_are_keyed_by_client_and_device_ignoring_case() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let first = registry.log_activity(&activity("Web", "dev", user)).session;
        let again = registry.log_activity(&activity("WEB", "DEV", user)).session;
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
        let session = registry
            .log_activity(&activity("Web", "dev", Uuid::nil()))
            .session;
        assert_eq!(
            session.id,
            Some(foxden_core::md5_guid("Webdev").simple().to_string())
        );
        let capabilities = session.capabilities.expect("capabilities");
        assert!(
            capabilities.supports_persistent_identifier,
            "ClientCapabilities default"
        );
        assert!(session.is_active, "no controllers: active");
    }

    #[test]
    fn capabilities_outlive_the_session() {
        let registry = SessionRegistry::new();
        let session = registry
            .log_activity(&activity("Web", "dev", Uuid::nil()))
            .session;
        let id = session.id.expect("id");
        registry
            .report_capabilities(&id, ClientCapabilitiesDto::default())
            .expect("reported");
        assert!(!registry.supports_persistent_identifier("dev"));
        assert!(
            registry.supports_persistent_identifier("DEV"),
            "device ids are ordinal here"
        );
        registry.end_device_sessions("dev");
        let next = registry
            .log_activity(&activity("Web", "dev", Uuid::nil()))
            .session;
        assert!(
            !next
                .capabilities
                .expect("capabilities")
                .supports_persistent_identifier
        );
        assert_eq!(
            registry.report_capabilities("nope", default_capabilities()),
            Err(SessionError::NotFound("nope".to_owned()))
        );
    }

    #[test]
    fn additional_users() {
        let registry = SessionRegistry::new();
        let owner = Uuid::new_v4();
        let id = registry
            .log_activity(&activity("Web", "dev", owner))
            .session
            .id
            .expect("id");
        let guest = Uuid::new_v4();
        registry.add_user(&id, guest, Some("guest")).expect("added");
        registry
            .add_user(&id, guest, None)
            .expect("added once; not looked up again");
        assert_eq!(
            registry.all()[0].additional_users.as_ref().map(Vec::len),
            Some(1)
        );
        assert_eq!(
            registry.add_user(&id, owner, Some("erin")),
            Err(SessionError::PrimaryUser)
        );
        assert_eq!(
            registry.add_user(&id, Uuid::new_v4(), None),
            Err(SessionError::UnknownUser)
        );
        registry.remove_user(&id, guest).expect("removed");
        assert_eq!(
            registry.all()[0].additional_users.as_ref().map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn activity_reports_starts_and_ten_second_gaps() {
        let registry = SessionRegistry::new();
        let mut request = activity("Web", "dev", Uuid::nil());
        let first = registry.log_activity(&request);
        assert_eq!(first.event, Some(SessionEvent::Started));
        request.now += Duration::seconds(10);
        assert_eq!(
            registry.log_activity(&request).event,
            None,
            "10 s is not more"
        );
        request.now += Duration::seconds(11);
        assert_eq!(
            registry.log_activity(&request).event,
            Some(SessionEvent::Activity)
        );
        assert_eq!(registry.end_device_sessions("DEV").len(), 1, "ended");
        assert!(
            registry.end_device_sessions("dev").is_empty(),
            "nothing left"
        );
    }
}
