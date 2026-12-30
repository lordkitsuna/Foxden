//! `SessionRegistry`: the active sessions and the capabilities devices
//! reported, in memory (Jellyfin `SessionManager._activeConnections` and
//! `DeviceManager._capabilitiesMap`). Nothing survives a restart, as in
//! Jellyfin.
//!
//! A session is keyed by client, device and user (Jellyfin: client and
//! device only, so signing in with another user's device id took their
//! session over). The parts of a session that can be large (its
//! capabilities with the device profile, its play queue and the queue's
//! items) are shared ([`SharedSession`]): copying a session out of the
//! lock copies only the rest.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::HashSet;
use std::io;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use foxden_model::JfGuid;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::ClientCapabilitiesDto;
use foxden_model::generated::objects::DeviceProfile;
use foxden_model::generated::objects::PlayerStateInfo;
use foxden_model::generated::objects::QueueItem;
use foxden_model::generated::objects::SessionInfoDto;
use foxden_model::generated::objects::SessionUserInfo;
use foxden_model::generated::objects::TranscodingInfo;
use serde::Serialize;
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
    /// `None` for an API key's or a guest's session.
    pub user: Option<SessionUser<'a>>,
    /// For a guest's session, the creator of its link: the session shows
    /// no user, but only this user, the guest's group and administrators
    /// see and control it.
    pub guest_owner: Option<Uuid>,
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

/// A session as the registry keeps it: its DTO without `Capabilities`,
/// `NowPlayingQueue` and `NowPlayingQueueFullItems`, which are shared, and
/// the owner of a guest's session. It serializes as the whole
/// `SessionInfoDto`.
#[derive(Debug, Clone)]
pub struct SharedSession {
    /// The session; the three shared fields are `None` here.
    info: SessionInfoDto,
    capabilities: Arc<ClientCapabilitiesDto>,
    queue: Arc<Vec<QueueItem>>,
    full_items: Arc<Vec<BaseItemDto>>,
    guest_owner: Option<Uuid>,
}

impl SharedSession {
    /// The session without `Capabilities`, `NowPlayingQueue` and
    /// `NowPlayingQueueFullItems` (all `None`; see the accessors).
    #[must_use]
    pub fn info(&self) -> &SessionInfoDto {
        &self.info
    }

    /// As [`info`](Self::info), owned.
    #[must_use]
    pub fn into_info(self) -> SessionInfoDto {
        self.info
    }

    /// The session's id.
    #[must_use]
    pub fn id(&self) -> &str {
        self.info.id.as_deref().unwrap_or_default()
    }

    #[must_use]
    pub fn capabilities(&self) -> &ClientCapabilitiesDto {
        &self.capabilities
    }

    /// `NowPlayingQueue`.
    #[must_use]
    pub fn queue(&self) -> &[QueueItem] {
        &self.queue
    }

    /// For a guest's session, the creator of its link.
    #[must_use]
    pub fn guest_owner(&self) -> Option<Uuid> {
        self.guest_owner
    }

    /// `TranscodingInfo` on this copy (`GET /Sessions` fills it in).
    pub fn set_transcoding_info(&mut self, info: Option<TranscodingInfo>) {
        self.info.transcoding_info = info;
    }

    /// The whole DTO (a deep copy of the shared parts).
    #[must_use]
    pub fn to_dto(&self) -> SessionInfoDto {
        let mut dto = self.info.clone();
        dto.capabilities = Some((*self.capabilities).clone());
        dto.now_playing_queue = Some((*self.queue).clone());
        dto.now_playing_queue_full_items = Some((*self.full_items).clone());
        dto
    }

    /// Moves the shared fields a change wrote into `info` to the shared
    /// parts, so that `info` keeps them `None`.
    fn absorb(&mut self) {
        if let Some(capabilities) = self.info.capabilities.take() {
            self.capabilities = Arc::new(capabilities);
        }
        if let Some(queue) = self.info.now_playing_queue.take() {
            self.queue = Arc::new(queue);
        }
        if let Some(full_items) = self.info.now_playing_queue_full_items.take() {
            self.full_items = Arc::new(full_items);
        }
    }
}

impl Serialize for SharedSession {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SessionJson {
            info: &self.info,
            capabilities: &self.capabilities,
            queue: &self.queue,
            full_items: &self.full_items,
        }
        .serialize(serializer)
    }
}

/// `SessionInfoDto` as JSON, from a shared session without copying it.
#[derive(Serialize)]
struct SessionJson<'a> {
    #[serde(flatten)]
    info: &'a SessionInfoDto,
    #[serde(rename = "Capabilities")]
    capabilities: &'a ClientCapabilitiesDto,
    #[serde(rename = "NowPlayingQueue")]
    queue: &'a [QueueItem],
    #[serde(rename = "NowPlayingQueueFullItems")]
    full_items: &'a [BaseItemDto],
}

/// The capabilities a device reported, kept for its next sessions.
#[derive(Debug)]
struct KeptCapabilities {
    capabilities: Arc<ClientCapabilitiesDto>,
    /// What it counts against [`MAX_KEPT_BYTES`].
    bytes: usize,
    /// When it was last reported or used (`State::clock`).
    used: u64,
}

#[derive(Debug, Default)]
struct State {
    /// Keyed by [`session_key`].
    sessions: HashMap<String, SharedSession>,
    /// Keyed by device id (ordinal); the least recently used go first when
    /// there are too many.
    capabilities: HashMap<String, KeptCapabilities>,
    /// The bytes `capabilities` counts.
    kept_bytes: usize,
    /// Counts reports and uses of kept capabilities.
    clock: u64,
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
    pub session: SharedSession,
    pub event: Option<SessionEvent>,
    pub ended: Option<SharedSession>,
    /// The user's last activity is due to be written (more than 60
    /// seconds since this server last wrote it).
    pub write_user_activity: bool,
}

/// How many sessions one user may have: starting another ends the user's
/// least recently active session without an open socket. Jellyfin keeps
/// every session until it is logged out, so a client naming itself
/// differently on each request would grow the list without end.
pub const MAX_SESSIONS_PER_USER: usize = 32;

/// The largest device profile kept, serialized: a larger one is dropped
/// from the reported capabilities (the rest is kept; clients send their
/// profile with `PlaybackInfo` too). Real profiles are a few kilobytes.
pub const MAX_PROFILE_BYTES: usize = 256 * 1024;

/// How many devices' capabilities are kept between sessions (Jellyfin
/// keeps every device's until a restart).
const MAX_KEPT_DEVICES: usize = 1024;

/// How many bytes of device profiles are kept between sessions.
const MAX_KEPT_BYTES: usize = 32 * 1024 * 1024;

/// What capabilities count besides their profile.
const CAPABILITIES_BYTES: usize = 1024;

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

/// Client name + device id (.NET `StringComparer.OrdinalIgnoreCase`),
/// then the user's id (32 digits; the nil id for none).
fn session_key(app_name: &str, device_id: &str, user: Option<Uuid>) -> String {
    let client = format!("{app_name}{device_id}").to_uppercase();
    let user = user.unwrap_or_else(Uuid::nil).simple();
    format!("{client}{user}")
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
        let user_id = activity.user.map(|user| user.id);
        let key = session_key(activity.app_name, activity.device_id, user_id);
        let mut guard = self.lock();
        let state = &mut *guard;
        let event = match state.sessions.get(&key) {
            None => Some(SessionEvent::Started),
            Some(known) => {
                let last = known.info.last_activity_date.into_datetime();
                (activity.now - last > Duration::seconds(10)).then_some(SessionEvent::Activity)
            }
        };
        let ended = match activity.user {
            Some(user) if event == Some(SessionEvent::Started) => make_room(state, user.id),
            _ => None,
        };
        // Only a new session takes the device's kept capabilities.
        let capabilities = match event {
            Some(SessionEvent::Started) => Some(kept_capabilities(state, activity.device_id)),
            _ => None,
        };
        let session = state.sessions.entry(key).or_insert_with(|| {
            let capabilities = capabilities.unwrap_or_else(|| Arc::new(default_capabilities()));
            new_session(activity, capabilities)
        });
        session.guest_owner = activity.guest_owner;
        let info = &mut session.info;
        info.user_id = JfGuid::from(user_id.unwrap_or_else(Uuid::nil));
        info.user_name = activity.user.map(|user| user.name.to_owned());
        info.remote_end_point = activity.remote_end_point.map(str::to_owned);
        info.client = Some(activity.app_name.to_owned());
        if !info.has_custom_device_name || info.device_name.as_deref().is_none_or(str::is_empty) {
            info.device_name = Some(activity.device_name.to_owned());
        }
        info.application_version = Some(activity.app_version.to_owned());
        if activity.user.is_none() {
            info.additional_users = Some(Vec::new());
        }
        info.last_activity_date = activity.now.into();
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

    /// Whether the client `app_name` on `device_id` has a session for
    /// `user` (`None`: without a user).
    #[must_use]
    pub fn has_session(&self, app_name: &str, device_id: &str, user: Option<Uuid>) -> bool {
        self.lock()
            .sessions
            .contains_key(&session_key(app_name, device_id, user))
    }

    /// The session `session_id` (its large parts shared, not copied).
    #[must_use]
    pub fn get(&self, session_id: &str) -> Option<SharedSession> {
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
    /// the session.
    ///
    /// # Errors
    /// The session does not exist.
    pub fn with_session<T>(
        &self,
        session_id: &str,
        read: impl FnOnce(&SharedSession) -> T,
    ) -> Result<T, SessionError> {
        let mut state = self.lock();
        Ok(read(find(&mut state, session_id)?))
    }

    /// Runs `change` on the session `session_id` (`GetSession`: 404 when
    /// it is gone). `Capabilities`, `NowPlayingQueue` and
    /// `NowPlayingQueueFullItems` read as `None` there; one that `change`
    /// sets replaces the session's.
    ///
    /// # Errors
    /// The session does not exist.
    pub fn update<T>(
        &self,
        session_id: &str,
        change: impl FnOnce(&mut SessionInfoDto) -> T,
    ) -> Result<T, SessionError> {
        let mut state = self.lock();
        let session = find(&mut state, session_id)?;
        let changed = change(&mut session.info);
        session.absorb();
        Ok(changed)
    }

    /// Every session, most recently active first, as whole DTOs (copied
    /// after the lock is released).
    #[must_use]
    pub fn all(&self) -> Vec<SessionInfoDto> {
        let shared = self.all_shared();
        let mut sessions = Vec::with_capacity(shared.len());
        for session in &shared {
            sessions.push(session.to_dto());
        }
        sessions
    }

    /// Every session, their large parts shared, most recently active
    /// first (Jellyfin's `SessionManager.Sessions`, which `GET /Sessions`
    /// and the `Sessions` messages list: clients take the first of a
    /// device's sessions as theirs).
    #[must_use]
    pub fn all_shared(&self) -> Vec<SharedSession> {
        let mut sessions: Vec<SharedSession> = self.lock().sessions.values().cloned().collect();
        sessions.sort_by_key(|session| Reverse(session.info.last_activity_date.into_datetime()));
        sessions
    }

    /// The ids of the sessions the user is in, as primary or additional
    /// user (`SessionInfo.ContainsUser`).
    #[must_use]
    pub fn session_ids_of_user(&self, user_id: Uuid) -> Vec<String> {
        let user_id = JfGuid::from(user_id);
        let mut ids = Vec::new();
        for session in self.lock().sessions.values() {
            if contains_user(&session.info, user_id) {
                ids.extend(session.info.id.clone());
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
            .filter_map(|session| session.info.id.clone())
            .collect()
    }

    /// The users in any session, primary or additional, each once.
    #[must_use]
    pub fn user_ids(&self) -> Vec<Uuid> {
        let mut users: Vec<Uuid> = Vec::new();
        for session in self.lock().sessions.values() {
            let session = &session.info;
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
            let user = session.info.user_id.into_uuid();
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
            .filter(|session| session.info.user_id == user_id)
            .count()
    }

    /// Whether the device's reported capabilities (default: yes) allow
    /// a persistent identifier.
    #[must_use]
    pub fn supports_persistent_identifier(&self, device_id: &str) -> bool {
        self.lock()
            .capabilities
            .get(device_id)
            .is_none_or(|kept| kept.capabilities.supports_persistent_identifier)
    }

    /// The device profile the device reported with its capabilities.
    #[must_use]
    pub fn device_profile(&self, device_id: &str) -> Option<DeviceProfile> {
        self.lock()
            .capabilities
            .get(device_id)
            .and_then(|kept| kept.capabilities.device_profile.clone())
    }

    /// The icon URL the device reported with its capabilities.
    #[must_use]
    pub fn icon_url(&self, device_id: &str) -> Option<String> {
        self.lock()
            .capabilities
            .get(device_id)
            .and_then(|kept| kept.capabilities.icon_url.clone())
    }

    /// `ReportCapabilities`: the session's capabilities, also kept for its
    /// device's future sessions. A device profile past
    /// [`MAX_PROFILE_BYTES`] is dropped from them.
    ///
    /// # Errors
    /// No session has this id.
    pub fn report_capabilities(
        &self,
        session_id: &str,
        mut capabilities: ClientCapabilitiesDto,
    ) -> Result<(), SessionError> {
        let bytes = bounded_profile(&mut capabilities) + CAPABILITIES_BYTES;
        let capabilities = Arc::new(capabilities);
        let mut guard = self.lock();
        let state = &mut *guard;
        let controller = if state.controlled.contains(session_id) {
            Controller::Connected
        } else {
            Controller::Gone
        };
        let session = find(state, session_id)?;
        session
            .info
            .playable_media_types
            .clone_from(&capabilities.playable_media_types);
        session
            .info
            .supported_commands
            .clone_from(&capabilities.supported_commands);
        session.capabilities = Arc::clone(&capabilities);
        set_control_flags(session, controller);
        let device_id = session.info.device_id.clone().unwrap_or_default();
        keep_capabilities(state, device_id, capabilities, bytes);
        Ok(())
    }

    /// `EnsureController` and a controller's last socket closing: while a
    /// WebSocket is open the session is active and supports media and
    /// remote control as its capabilities say; once the last one closes
    /// the session ends (`CloseIfNeededAsync`; its device's capabilities
    /// stay for when it comes back). False when the session no longer
    /// exists.
    pub fn set_controller(&self, session_id: &str, controller: Controller) -> bool {
        let mut state = self.lock();
        match controller {
            Controller::Connected => {
                let Ok(session) = find(&mut state, session_id) else {
                    return false;
                };
                set_control_flags(session, Controller::Connected);
                state.controlled.insert(session_id.to_owned());
                true
            }
            Controller::Gone => {
                state.controlled.remove(session_id);
                let before = state.sessions.len();
                state
                    .sessions
                    .retain(|_, session| session.info.id.as_deref() != Some(session_id));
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
        let session = &mut find(&mut state, session_id)?.info;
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
        let session = &mut find(&mut state, session_id)?.info;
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
            let session = &mut session.info;
            if session.device_id.as_deref() != Some(device_id) {
                continue;
            }
            session.has_custom_device_name = custom_name.is_some();
            if let Some(name) = custom_name {
                session.device_name = Some(name.to_owned());
            }
        }
    }

    /// Ends the sessions on this device, whatever their client
    /// (`Logout(Device)`: device ids compared ignoring case): `user`'s
    /// only, or every user's for `None`; the sessions that ended. A device
    /// left without sessions loses its kept capabilities.
    #[must_use = "the ended sessions are to be announced"]
    pub fn end_device_sessions(&self, device_id: &str, user: Option<Uuid>) -> Vec<SharedSession> {
        let device_id = device_id.to_uppercase();
        let user = user.map(JfGuid::from);
        let mut guard = self.lock();
        let state = &mut *guard;
        let mut ended = Vec::new();
        state.sessions.retain(|_, session| {
            let on_device = session
                .info
                .device_id
                .as_deref()
                .is_some_and(|id| id.to_uppercase() == device_id);
            let of_user = user.is_none_or(|user| session.info.user_id == user);
            let keep = !(on_device && of_user);
            if !keep {
                ended.push(session.clone());
            }
            keep
        });
        for session in &ended {
            let Some(device) = session.info.device_id.as_deref() else {
                continue;
            };
            let in_use = state
                .sessions
                .values()
                .any(|other| other.info.device_id.as_deref() == Some(device));
            if !in_use && let Some(kept) = state.capabilities.remove(device) {
                state.kept_bytes = state.kept_bytes.saturating_sub(kept.bytes);
            }
        }
        ended
    }
}

/// The capabilities kept for `device_id` (marked used), or the default.
fn kept_capabilities(state: &mut State, device_id: &str) -> Arc<ClientCapabilitiesDto> {
    state.clock += 1;
    match state.capabilities.get_mut(device_id) {
        Some(kept) => {
            kept.used = state.clock;
            Arc::clone(&kept.capabilities)
        }
        None => Arc::new(default_capabilities()),
    }
}

/// Keeps `capabilities` for `device_id`, making room by dropping the
/// least recently used devices' first.
fn keep_capabilities(
    state: &mut State,
    device_id: String,
    capabilities: Arc<ClientCapabilitiesDto>,
    bytes: usize,
) {
    if let Some(old) = state.capabilities.remove(&device_id) {
        state.kept_bytes = state.kept_bytes.saturating_sub(old.bytes);
    }
    while state.capabilities.len() >= MAX_KEPT_DEVICES
        || (!state.capabilities.is_empty() && state.kept_bytes + bytes > MAX_KEPT_BYTES)
    {
        let oldest = state
            .capabilities
            .iter()
            .min_by_key(|(_, kept)| kept.used)
            .map(|(device, _)| device.clone());
        let Some(kept) = oldest.and_then(|device| state.capabilities.remove(&device)) else {
            break;
        };
        state.kept_bytes = state.kept_bytes.saturating_sub(kept.bytes);
    }
    state.clock += 1;
    state.kept_bytes += bytes;
    state.capabilities.insert(
        device_id,
        KeptCapabilities {
            capabilities,
            bytes,
            used: state.clock,
        },
    );
}

/// Drops a device profile past [`MAX_PROFILE_BYTES`]; the bytes of the
/// profile kept.
fn bounded_profile(capabilities: &mut ClientCapabilitiesDto) -> usize {
    let Some(profile) = &capabilities.device_profile else {
        return 0;
    };
    let bytes = serialized_bytes(profile);
    if bytes <= MAX_PROFILE_BYTES {
        return bytes;
    }
    tracing::warn!(bytes, "a reported device profile is too large to keep");
    capabilities.device_profile = None;
    0
}

/// The length of `value` as JSON, without writing it out.
fn serialized_bytes(value: &impl Serialize) -> usize {
    let mut counter = ByteCounter(0);
    match serde_json::to_writer(&mut counter, value) {
        Ok(()) => counter.0,
        // It cannot be written: too large to keep.
        Err(_) => usize::MAX,
    }
}

/// An `io::Write` that only counts.
struct ByteCounter(usize);

impl io::Write for ByteCounter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Ends `user`'s least recently active session without a socket when the
/// user has [`MAX_SESSIONS_PER_USER`]; the session that ended.
fn make_room(state: &mut State, user: Uuid) -> Option<SharedSession> {
    let user = JfGuid::from(user);
    let mut count = 0;
    let mut oldest: Option<(&String, &SessionInfoDto)> = None;
    for (key, session) in &state.sessions {
        let session = &session.info;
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
fn set_control_flags(session: &mut SharedSession, controller: Controller) {
    let media_control =
        controller == Controller::Connected && session.capabilities.supports_media_control;
    let info = &mut session.info;
    info.is_active = true;
    info.supports_media_control = media_control;
    info.supports_remote_control = media_control;
}

/// `GetSession(sessionId)`: by id, ordinal.
fn find<'state>(
    state: &'state mut State,
    session_id: &str,
) -> Result<&'state mut SharedSession, SessionError> {
    state
        .sessions
        .values_mut()
        .find(|session| session.info.id.as_deref() == Some(session_id))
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
    /// The guests' sessions in a SyncPlay group with the caller, by id:
    /// besides these, a guest's session is shown only to its link's
    /// creator and to administrators.
    pub guests_in_callers_groups: &'a HashSet<String>,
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
    sessions: Vec<SharedSession>,
    filter: &SessionFilter<'_>,
) -> Vec<SharedSession> {
    let caller_uuid = filter.caller.map_or_else(Uuid::nil, |caller| caller.id);
    let caller_id = JfGuid::from(caller_uuid);
    let is_admin = filter.caller.is_none_or(|caller| caller.is_admin);
    let can_control_others = filter.caller.is_none_or(|caller| caller.can_control_others);
    let own =
        |session: &SessionInfoDto| session.user_id.is_nil() || contains_user(session, caller_id);
    // A guest's session has no user, but is not everyone's.
    let guest_allowed = |session: &SharedSession| {
        session.guest_owner.is_none_or(|owner| {
            is_admin
                || (!caller_uuid.is_nil() && owner == caller_uuid)
                || filter.guests_in_callers_groups.contains(session.id())
        })
    };
    let minimum_activity = filter
        .active_within_seconds
        .filter(|seconds| *seconds > 0)
        .map(|seconds| filter.now - Duration::seconds(i64::from(seconds)));
    let mut kept = Vec::new();
    for session in sessions {
        let info = &session.info;
        if let Some(device_id) = filter.device_id.filter(|id| !id.is_empty())
            && info
                .device_id
                .as_deref()
                .is_none_or(|id| id.to_uppercase() != device_id.to_uppercase())
        {
            continue;
        }
        let visible = match &filter.controllable_by {
            Some(controlled) => {
                info.supports_remote_control
                    && (controlled.enable_shared_device_control || !info.user_id.is_nil())
                    && (can_control_others || own(info))
                    && controlled.can_access_device.is_none_or(|can_access| {
                        info.device_id
                            .as_deref()
                            .is_none_or(|id| id.trim().is_empty() || can_access(id))
                    })
            }
            None => is_admin || own(info),
        };
        let recent = minimum_activity
            .is_none_or(|minimum| info.last_activity_date.into_datetime() >= minimum);
        if visible && recent && guest_allowed(&session) {
            kept.push(session);
        }
    }
    kept
}

/// `CreateSessionInfo` + `OnSessionStarted`: id = MD5 of client and
/// device (and the user's id, for a user's session), the device's
/// reported (or default) capabilities, the custom device name if any, and
/// the `SessionInfo` constructor's empty lists and play state.
fn new_session(
    activity: &SessionActivity<'_>,
    capabilities: Arc<ClientCapabilitiesDto>,
) -> SharedSession {
    let custom_name = activity.custom_device_name.filter(|name| !name.is_empty());
    let device_name = match custom_name {
        Some(name) => name,
        None if activity.device_name.is_empty() => "Network Device",
        None => activity.device_name,
    };
    let key = match activity.user.filter(|user| !user.id.is_nil()) {
        Some(user) => format!(
            "{}{}{}",
            activity.app_name,
            activity.device_id,
            user.id.simple()
        ),
        None => format!("{}{}", activity.app_name, activity.device_id),
    };
    let info = SessionInfoDto {
        additional_users: Some(Vec::new()),
        playable_media_types: capabilities.playable_media_types.clone(),
        supported_commands: capabilities.supported_commands.clone(),
        client: Some(activity.app_name.to_owned()),
        device_id: Some(activity.device_id.to_owned()),
        device_name: Some(device_name.to_owned()),
        has_custom_device_name: custom_name.is_some(),
        id: Some(foxden_core::md5_guid(&key).simple().to_string()),
        is_active: true,
        play_state: Some(PlayerStateInfo::default()),
        server_id: Some(activity.server_id.to_owned()),
        ..SessionInfoDto::default()
    };
    SharedSession {
        info,
        capabilities,
        queue: Arc::new(Vec::new()),
        full_items: Arc::new(Vec::new()),
        guest_owner: activity.guest_owner,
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
            guest_owner: None,
            server_id: "s",
            now: Utc::now(),
        }
    }

    /// An API key's (or a guest's) activity: no user.
    fn without_user<'a>(app: &'a str, device: &'a str) -> SessionActivity<'a> {
        SessionActivity {
            user: None,
            ..activity(app, device, Uuid::nil())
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
        assert!(!registry.has_session("Tablet", "dev", Some(user)));
        assert!(
            registry.has_session("web", "DEV", Some(user)),
            "named ignoring case"
        );
        assert!(!registry.has_session("Web", "dev", None), "a user's only");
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
        let first_id = first.id();
        assert!(registry.set_controller(first_id, Controller::Connected));
        let mut request = activity("One more", "dev", user);
        request.now = start + Duration::hours(1);
        let ended = registry.log_activity(&request).ended.expect("room made");
        assert_eq!(
            ended.info().client.as_deref(),
            Some("App 1"),
            "the oldest without a socket"
        );
        assert_eq!(registry.count_for_user(user), MAX_SESSIONS_PER_USER);
        assert!(registry.get(first_id).is_some(), "the connected one stays");
    }

    #[test]
    fn sessions_are_listed_most_recently_active_first() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let start = Utc::now();
        for (app, seconds) in [("Web", 0), ("Phone", 20), ("Tablet", 10)] {
            let mut request = activity(app, "dev", user);
            request.now = start + Duration::seconds(seconds);
            registry.log_activity(&request);
        }
        let clients: Vec<Option<String>> = registry
            .all_shared()
            .into_iter()
            .map(|session| session.into_info().client)
            .collect();
        let expected = ["Phone", "Tablet", "Web"].map(|client| Some(client.to_owned()));
        assert_eq!(clients, expected);
    }

    #[test]
    fn sessions_are_keyed_by_client_and_device_ignoring_case() {
        let registry = SessionRegistry::new();
        let user = Uuid::new_v4();
        let first = registry.log_activity(&activity("Web", "dev", user)).session;
        let again = registry.log_activity(&activity("WEB", "DEV", user)).session;
        assert_eq!(first.id(), again.id(), "same session");
        assert_eq!(again.info().client.as_deref(), Some("WEB"));
        registry.log_activity(&activity("Android", "dev", user));
        assert_eq!(registry.count_for_user(user), 2);
        drop(registry.end_device_sessions("Dev", None));
        assert_eq!(registry.count_for_user(user), 0);
    }

    #[test]
    fn another_users_device_id_starts_another_session() {
        let registry = SessionRegistry::new();
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let owners = registry.log_activity(&activity("Web", "dev", owner));
        let others = registry.log_activity(&activity("Web", "dev", other));
        assert_eq!(others.event, Some(SessionEvent::Started), "a new session");
        assert_ne!(owners.session.id(), others.session.id());
        let kept = registry.get(owners.session.id()).expect("still there");
        assert_eq!(
            kept.info().user_id,
            JfGuid::from(owner),
            "not taken over by the other user"
        );
        let ended = registry.end_device_sessions("DEV", Some(other));
        assert_eq!(ended.len(), 1, "the other user's only");
        assert_eq!(ended[0].id(), others.session.id());
        assert_eq!(registry.count_for_user(owner), 1);
        assert_eq!(registry.count_for_user(other), 0);
    }

    #[test]
    fn session_id_is_the_md5_of_the_key() {
        let registry = SessionRegistry::new();
        let session = registry.log_activity(&without_user("Web", "dev")).session;
        assert_eq!(
            session.id(),
            foxden_core::md5_guid("Webdev").simple().to_string()
        );
        assert!(
            session.capabilities().supports_persistent_identifier,
            "ClientCapabilities default"
        );
        assert!(session.info().is_active, "no controllers: active");
        let user = Uuid::new_v4();
        let users = registry.log_activity(&activity("Web", "dev", user)).session;
        let key = format!("Webdev{}", user.simple());
        assert_eq!(
            users.id(),
            foxden_core::md5_guid(&key).simple().to_string(),
            "a user's session names its user too"
        );
    }

    #[test]
    fn capabilities_outlive_a_closed_socket_not_a_logout() {
        let registry = SessionRegistry::new();
        let session = registry.log_activity(&without_user("Web", "dev")).session;
        let id = session.id().to_owned();
        registry
            .report_capabilities(&id, ClientCapabilitiesDto::default())
            .expect("reported");
        assert!(!registry.supports_persistent_identifier("dev"));
        assert!(
            registry.supports_persistent_identifier("DEV"),
            "device ids are ordinal here"
        );
        assert!(registry.set_controller(&id, Controller::Connected));
        assert!(registry.set_controller(&id, Controller::Gone), "ended");
        let next = registry.log_activity(&without_user("Web", "dev")).session;
        assert!(
            !next.capabilities().supports_persistent_identifier,
            "kept for the device's next session"
        );
        drop(registry.end_device_sessions("dev", None));
        assert!(
            registry.supports_persistent_identifier("dev"),
            "a logged out device's are dropped"
        );
        assert_eq!(
            registry.report_capabilities("nope", default_capabilities()),
            Err(SessionError::NotFound("nope".to_owned()))
        );
    }

    #[test]
    fn a_huge_device_profile_is_not_kept() {
        let registry = SessionRegistry::new();
        let id = registry
            .log_activity(&without_user("Web", "dev"))
            .session
            .id()
            .to_owned();
        let profile = DeviceProfile {
            name: Some("x".repeat(MAX_PROFILE_BYTES)),
            ..DeviceProfile::default()
        };
        let capabilities = ClientCapabilitiesDto {
            device_profile: Some(profile),
            icon_url: Some("icon".to_owned()),
            ..ClientCapabilitiesDto::default()
        };
        registry
            .report_capabilities(&id, capabilities)
            .expect("reported");
        assert!(registry.device_profile("dev").is_none(), "dropped");
        assert_eq!(
            registry.icon_url("dev").as_deref(),
            Some("icon"),
            "the rest is kept"
        );
        let small = ClientCapabilitiesDto {
            device_profile: Some(DeviceProfile {
                name: Some("small".to_owned()),
                ..DeviceProfile::default()
            }),
            ..ClientCapabilitiesDto::default()
        };
        registry.report_capabilities(&id, small).expect("reported");
        assert!(registry.device_profile("dev").is_some(), "kept");
    }

    #[test]
    fn kept_capabilities_are_bounded() {
        let registry = SessionRegistry::new();
        for index in 0..=MAX_KEPT_DEVICES {
            let device = format!("dev {index}");
            let id = registry
                .log_activity(&without_user("Web", &device))
                .session
                .id()
                .to_owned();
            registry
                .report_capabilities(&id, ClientCapabilitiesDto::default())
                .expect("reported");
            assert!(registry.set_controller(&id, Controller::Gone), "ended");
        }
        let state = registry.lock();
        assert_eq!(state.capabilities.len(), MAX_KEPT_DEVICES);
        assert!(
            !state.capabilities.contains_key("dev 0"),
            "the least recently used went"
        );
        assert!(
            state
                .capabilities
                .contains_key(&format!("dev {MAX_KEPT_DEVICES}"))
        );
    }

    #[test]
    fn large_parts_are_shared_and_serialize_in_place() {
        let registry = SessionRegistry::new();
        let id = registry
            .log_activity(&without_user("Web", "dev"))
            .session
            .id()
            .to_owned();
        let queue = vec![QueueItem {
            id: JfGuid::from(Uuid::from_u128(7)),
            playlist_item_id: Some("p0".to_owned()),
        }];
        let item = BaseItemDto {
            name: Some("Ran".to_owned()),
            ..BaseItemDto::default()
        };
        registry
            .update(&id, |session| {
                session.now_playing_queue = Some(queue.clone());
                session.now_playing_queue_full_items = Some(vec![item]);
            })
            .expect("updated");
        let shared = registry.get(&id).expect("session");
        assert!(shared.info().now_playing_queue.is_none(), "kept aside");
        assert_eq!(shared.queue(), queue.as_slice());
        let written = serde_json::to_value(&shared).expect("JSON");
        let whole = serde_json::to_value(shared.to_dto()).expect("JSON");
        assert_eq!(written, whole, "the same JSON as the whole DTO");
        assert_eq!(written["NowPlayingQueueFullItems"][0]["Name"], "Ran");
        registry
            .update(&id, |session| session.is_active = false)
            .expect("updated");
        assert_eq!(
            registry.get(&id).expect("session").queue(),
            queue.as_slice(),
            "a change leaving the queue alone keeps it"
        );
    }

    #[test]
    fn guest_sessions_are_shown_to_their_owner_group_and_administrators() {
        let registry = SessionRegistry::new();
        let owner = Uuid::new_v4();
        let mut guest = without_user("Foxden Web (guest)", "guest-1");
        guest.guest_owner = Some(owner);
        let guest_id = registry.log_activity(&guest).session.id().to_owned();
        let shown = |caller: Uuid, is_admin: bool, groups: &HashSet<String>| {
            let filter = SessionFilter {
                device_id: None,
                caller: Some(SessionCaller {
                    id: caller,
                    is_admin,
                    can_control_others: false,
                }),
                controllable_by: None,
                active_within_seconds: None,
                now: Utc::now(),
                guests_in_callers_groups: groups,
            };
            !filter_sessions(registry.all_shared(), &filter).is_empty()
        };
        let none = HashSet::new();
        assert!(shown(owner, false, &none), "the link's creator");
        assert!(shown(Uuid::new_v4(), true, &none), "an administrator");
        assert!(!shown(Uuid::new_v4(), false, &none), "someone else");
        let grouped = HashSet::from([guest_id]);
        assert!(shown(Uuid::new_v4(), false, &grouped), "a group member");
    }

    #[test]
    fn additional_users() {
        let registry = SessionRegistry::new();
        let owner = Uuid::new_v4();
        let id = registry
            .log_activity(&activity("Web", "dev", owner))
            .session
            .id()
            .to_owned();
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
        let mut request = without_user("Web", "dev");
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
        assert_eq!(registry.end_device_sessions("DEV", None).len(), 1, "ended");
        assert!(
            registry.end_device_sessions("dev", None).is_empty(),
            "nothing left"
        );
    }
}
