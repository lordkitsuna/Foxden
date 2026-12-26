//! `session_playback`: playback reports as they change the reporting
//! session (`SessionManager.UpdateNowPlayingItem`, `RemoveNowPlayingItem`):
//! the item playing, the player's state and the play queue.
//!
//! The item playing is the DTO `GetItemInfo` builds: every field but
//! those of user, counts, people, media sources and settings, no user
//! data, with the streams and run time of the media source being played
//! when it is one of the item's. It is built once per item; later reports
//! of the same item keep it.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::ItemLists;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::enums::ExtraType;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::enums::PlayMethod;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::PlaybackProgressInfo;
use foxden_model::generated::objects::PlaybackStopInfo;
use foxden_model::generated::objects::PlayerStateInfo;
use foxden_model::generated::objects::QueueItem;
use foxden_model::generated::objects::SessionInfoDto;
use std::time::Instant;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::DtoOptions;
use crate::MediaBatch;
use crate::dto::media_source_dto;
use crate::events::activity_entries;
use crate::events::activity_entries::Playback;
use crate::events::activity_log;
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::events::server_events::ReportedPlayback;
use crate::items::item_list;
use crate::playback::playback_user_data;
use crate::playback::playback_user_data::PlaybackReport;
use crate::sessions::session_events;
use crate::sessions::session_registry::SessionError;
use crate::sessions::session_registry::SessionEvent;

/// Whether a report is a check-in (`updateLastCheckInTime`): automatic
/// progress is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckIn {
    Yes,
    No,
}

/// How many of a queue's items `NowPlayingQueueFullItems` holds (the
/// queue itself is kept whole): each is a DTO with every field, built
/// when a report sends another queue.
pub const MAX_FULL_ITEMS: usize = 100;

/// The fields `GetItemInfo` leaves out of `new DtoOptions()`.
const LEFT_OUT: &[ItemFields] = &[
    ItemFields::CanDelete,
    ItemFields::CanDownload,
    ItemFields::ChildCount,
    ItemFields::CustomRating,
    ItemFields::DateLastMediaAdded,
    ItemFields::DateLastRefreshed,
    ItemFields::DateLastSaved,
    ItemFields::DisplayPreferencesId,
    ItemFields::Etag,
    ItemFields::ItemCounts,
    ItemFields::MediaSourceCount,
    ItemFields::MediaStreams,
    ItemFields::MediaSources,
    ItemFields::People,
    ItemFields::PlayAccess,
    ItemFields::ProductionLocations,
    ItemFields::RecursiveItemCount,
    ItemFields::RemoteTrailers,
    ItemFields::SeasonUserData,
    ItemFields::Settings,
    ItemFields::SortName,
    ItemFields::Tags,
    ItemFields::ExtraIds,
];

/// What a report keeps of the session before it.
struct Current {
    /// The item playing, when the report names it again and its DTO is
    /// built from the library item.
    playing: Option<BaseItemDto>,
    /// The report sends a queue other than the session's.
    queue_changed: bool,
}

/// `UpdateNowPlayingItem` for a start or progress report on `session_id`,
/// for `item` (the library item, if found); `user` is the session's user
/// as the report loaded it (`None` without one). The item now playing.
///
/// # Errors
/// The session is gone (404), or a query fails.
pub async fn update_now_playing(
    state: &AppState,
    session_id: &str,
    info: &PlaybackProgressInfo,
    item: Option<&Item>,
    user: Option<&UserDetails>,
) -> Result<Option<BaseItemDto>, ApiError> {
    let builds_item = item.is_some() && !info.item_id.is_nil() && info.item.is_none();
    let sent_queue = info
        .now_playing_queue
        .as_ref()
        .filter(|queue| !queue.is_empty());
    // Only what the report depends on is copied out of the session.
    let current = state.sessions.with_session(session_id, |session| Current {
        playing: session
            .info()
            .now_playing_item
            .as_ref()
            .filter(|playing| builds_item && playing.id == info.item_id)
            .cloned(),
        queue_changed: sent_queue.is_some_and(|queue| session.queue() != queue.as_slice()),
    });
    let current = current.map_err(|error| session_error(&error))?;
    let media_source_id = normalized_source_id(info.media_source_id.as_deref(), info.item_id);
    // `None`: the session keeps the item it shows (the same one, built
    // before).
    let (now_playing, playing) = match item {
        Some(item) if builds_item => match current.playing {
            Some(playing) => (None, Some(playing)),
            None => {
                let built = item_info(state, item, Some(&media_source_id)).await?;
                (Some(Some(built.clone())), Some(built))
            }
        },
        _ => (Some(info.item.clone()), info.item.clone()),
    };
    let queue = match sent_queue {
        Some(queue) if current.queue_changed => {
            Some((queue.clone(), queue_items(state, queue, user).await?))
        }
        _ => None,
    };
    let now = Utc::now();
    let updated = state.sessions.update(session_id, |session| {
        if let Some(now_playing) = now_playing {
            session.now_playing_item = now_playing;
        }
        apply_progress(session, info, media_source_id, now, CheckIn::Yes);
        if let Some((queue, full_items)) = queue {
            session.now_playing_queue = Some(queue);
            session.now_playing_queue_full_items = Some(full_items);
        }
    });
    updated.map_err(|error| session_error(&error))?;
    Ok(playing)
}

/// What a progress report (or an automatic one) changes besides the item
/// and the queue.
fn apply_progress(
    session: &mut SessionInfoDto,
    info: &PlaybackProgressInfo,
    media_source_id: String,
    now: DateTime<Utc>,
    check_in: CheckIn,
) {
    session.last_activity_date = now.into();
    if check_in == CheckIn::Yes {
        session.last_playback_check_in = now.into();
    }
    if !info.is_paused {
        session.last_paused_date = None;
    } else if session.last_paused_date.is_none() {
        session.last_paused_date = Some(now.into());
    }
    session.play_state = Some(player_state(info, media_source_id));
    session.playlist_item_id.clone_from(&info.playlist_item_id);
    if info.play_method != PlayMethod::Transcode {
        // `ClearTranscodingInfo`.
        session.transcoding_info = None;
    }
}

/// A stop report on `session_id`: the queue and playlist item it names,
/// then `RemoveNowPlayingItem`.
///
/// # Errors
/// The session is gone (404).
pub fn stop(state: &AppState, session_id: &str, info: &PlaybackStopInfo) -> Result<(), ApiError> {
    let updated = state.sessions.update(session_id, |session| {
        if let Some(queue) = &info.now_playing_queue {
            session.now_playing_queue = Some(queue.clone());
        }
        session.playlist_item_id.clone_from(&info.playlist_item_id);
        clear_now_playing(session);
    });
    updated.map_err(|error| session_error(&error))
}

/// `RemoveNowPlayingItem`.
pub fn clear_now_playing(session: &mut SessionInfoDto) {
    session.now_playing_item = None;
    session.play_state = Some(PlayerStateInfo::default());
    session.transcoding_info = None;
}

/// `MediaSourceId`, or the item id (`N`) when none was sent.
fn normalized_source_id(media_source_id: Option<&str>, item_id: JfGuid) -> String {
    match media_source_id.filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => item_id.into_uuid().simple().to_string(),
    }
}

/// The session's `PlayState` after the report.
fn player_state(info: &PlaybackProgressInfo, media_source_id: String) -> PlayerStateInfo {
    PlayerStateInfo {
        audio_stream_index: info.audio_stream_index,
        can_seek: info.can_seek,
        is_muted: info.is_muted,
        is_paused: info.is_paused,
        live_stream_id: info.live_stream_id.clone(),
        media_source_id: Some(media_source_id),
        play_method: Some(info.play_method),
        playback_order: info.playback_order,
        position_ticks: info.position_ticks,
        repeat_mode: info.repeat_mode,
        subtitle_stream_index: info.subtitle_stream_index,
        volume_level: info.volume_level,
    }
}

/// `GetItemInfo`: the item's DTO, with the played media source's streams
/// and run time.
///
/// # Errors
/// A query fails.
pub async fn item_info(
    state: &AppState,
    item: &Item,
    media_source_id: Option<&str>,
) -> Result<BaseItemDto, ApiError> {
    let mut options = DtoOptions::all_fields(None);
    options.fields.retain(|field| !LEFT_OUT.contains(field));
    options.enable_user_data = false;
    let items = std::slice::from_ref(item);
    let mut dto = item_list::item_dtos(state, items, &options, None)
        .await?
        .pop()
        .ok_or_else(|| ApiError::Internal("no DTO for the item playing".to_owned()))?;
    let Some(media_source_id) = media_source_id.and_then(|id| Uuid::parse_str(id).ok()) else {
        return Ok(dto);
    };
    // `GetMediaSource`: the item's own source or one of its versions'
    // (ADR 0080); another id finds none.
    let media = MediaBatch::load(state, items, None).await?;
    let played = media
        .media_sources(item, None)
        .into_iter()
        .find(|source| Uuid::parse_str(&source.id).is_ok_and(|id| id == media_source_id));
    if let Some(source) = played {
        dto.media_streams = Some(media_source_dto::media_streams(&source, media.ui_culture()));
        dto.run_time_ticks = source.run_time_ticks;
    }
    Ok(dto)
}

/// `NowPlayingQueueFullItems`: the queue's first [`MAX_FULL_ITEMS`]
/// items, each once, with every field and no user data. Only those the
/// session's user may see: none for a session without a user (Jellyfin
/// builds whatever ids the client sends, and `GET /Sessions` shows them).
async fn queue_items(
    state: &AppState,
    queue: &[QueueItem],
    user: Option<&UserDetails>,
) -> Result<Vec<BaseItemDto>, ApiError> {
    let Some(user) = user else {
        return Ok(Vec::new());
    };
    let mut ids: Vec<ItemId> = Vec::new();
    for entry in queue {
        let id = ItemId::from_uuid(entry.id.into_uuid());
        if !ids.contains(&id) {
            ids.push(id);
            if ids.len() == MAX_FULL_ITEMS {
                break;
            }
        }
    }
    let mut visible = item_list::visible_items(state, user, &ids, ItemLists::ALL).await?;
    let mut items = Vec::with_capacity(visible.len());
    for id in &ids {
        if let Some(item) = visible.remove(id) {
            items.push(item);
        }
    }
    let mut options = DtoOptions::all_fields(None);
    options.enable_user_data = false;
    item_list::item_dtos(state, &items, &options, None).await
}

/// `GetSession`'s `ResourceNotFoundException`.
fn session_error(error: &SessionError) -> ApiError {
    match error {
        SessionError::NotFound(_) => ApiError::Exception(axum::http::StatusCode::NOT_FOUND),
        _ => ApiError::Exception(axum::http::StatusCode::BAD_REQUEST),
    }
}

/// `OnPlaybackProgress(info, isAutomated: true)`: moves the session on
/// without a check-in or user data (its item and queue stay as the report
/// that started the clock left them); false when the session is gone.
pub fn report_automatic(state: &AppState, session_id: &str, info: &PlaybackProgressInfo) -> bool {
    let media_source_id = normalized_source_id(info.media_source_id.as_deref(), info.item_id);
    let now = Utc::now();
    let updated = state.sessions.update(session_id, |session| {
        apply_progress(session, info, media_source_id, now, CheckIn::No);
    });
    if updated.is_err() {
        return false;
    }
    // `TranscodeManager` hears of every progress event.
    if let Some(play_session_id) = info
        .play_session_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        state
            .media
            .transcodes
            .ping(play_session_id, Some(info.is_paused));
        state.media.hls_jobs.ping(play_session_id, Instant::now());
    }
    session_events::publish(state, SessionEvent::AutomatedProgress);
    true
}

/// `OnPlaybackStopped` once the session is known: automatic progress
/// ends, the session no longer plays, its users' data changes and the
/// listeners hear of it.
///
/// # Errors
/// The session is gone (404), or a query fails.
pub async fn end_playback(
    state: &AppState,
    session: &SessionInfoDto,
    info: &PlaybackStopInfo,
) -> Result<(), ApiError> {
    let session_id = session.id.as_deref().unwrap_or_default();
    state.automatic_progress.stop(session_id);
    let playing = session
        .now_playing_item
        .as_ref()
        .filter(|playing| playing.id == info.item_id);
    let media = info.item.as_ref().or(playing).cloned();
    stop(state, session_id, info)?;
    let report = PlaybackReport::Stopped {
        position: info.position_ticks,
        failed: info.failed,
    };
    let saved = playback_user_data::apply_to_users(
        state,
        session,
        info.item_id,
        report,
        info.media_source_id.as_deref(),
        None,
    )
    .await;
    let report = ReportedPlayback {
        item_id: info.item_id,
        item_name: media.as_ref().and_then(|media| media.name.as_deref()),
        play_session_id: info.play_session_id.as_deref(),
        position_ticks: info.position_ticks,
        is_paused: false,
    };
    let event = server_events::playback(session, report);
    server_events::publish(state, ServerEvent::PlaybackStop(event));
    saved?;
    session_events::publish(state, SessionEvent::PlaybackStopped);
    log_playback(state, session, media.as_ref(), info.item_id, false).await;
    Ok(())
}

/// `PlaybackStartLogger` / `PlaybackStopLogger`: an entry for the
/// session's user (none without one, or without the item playing, or for
/// theme media).
pub async fn log_playback(
    state: &AppState,
    session: &SessionInfoDto,
    media: Option<&BaseItemDto>,
    item_id: JfGuid,
    started: bool,
) {
    let Some(media) = media else {
        return;
    };
    let theme = matches!(
        media.extra_type,
        Some(ExtraType::ThemeSong | ExtraType::ThemeVideo)
    );
    let user_name = session.user_name.as_deref().unwrap_or_default();
    if theme || session.user_id.is_nil() || user_name.is_empty() {
        return;
    }
    let item = (!item_id.is_nil()).then(|| item_id.into_uuid().simple().to_string());
    let playback = Playback {
        user_id: session.user_id.into_uuid(),
        user_name,
        device_name: session.device_name.as_deref().unwrap_or_default(),
        media,
        item_id: item.as_deref(),
    };
    let culture = state.config.server().ui_culture.clone();
    if let Some(entry) = activity_entries::playback(&culture, playback, started) {
        activity_log::add_activity(state, entry).await;
    }
}
