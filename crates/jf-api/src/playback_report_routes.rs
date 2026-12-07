//! `PlaystateController`'s playback reports: each finds the caller's
//! session (`GetSession`) and changes what it shows as playing
//! (`session_playback`), the data of its users
//! (`SessionManager.OnPlaybackStart`, `OnPlaybackProgress`,
//! `OnPlaybackStopped`) and the ffmpeg jobs it keeps alive or stops
//! (`TranscodeManager.OnPlaybackProgress`, `KillTranscodingJobs`); the
//! session list listener hears of it.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ResumeSettings;
use jf_core::UserItemData;
use jf_db::UserDetails;
use jf_media::transcode_manager::JobFiles;
use jf_model::JfGuid;
use jf_model::generated::enums::PlayMethod;
use jf_model::generated::enums::RepeatMode;
use jf_model::generated::objects::PlaybackProgressInfo;
use jf_model::generated::objects::PlaybackStartInfo;
use jf_model::generated::objects::PlaybackStopInfo;
use jf_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::item_list;
use crate::safe_retry;
use crate::safe_retry::StopReport;
use crate::session_activity;
use crate::session_events;
use crate::session_playback;
use crate::session_registry::SessionEvent;
use crate::user_checks;
use crate::user_data_batch;

/// The playback report routes.
pub const PLAYBACK_REPORT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Playing",
        endpoint: |filter| routing::on(filter, report_start),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Playing/Progress",
        endpoint: |filter| routing::on(filter, report_progress),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Playing/Stopped",
        endpoint: |filter| routing::on(filter, report_stopped),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Playing/Ping",
        endpoint: |filter| routing::on(filter, ping),
    },
    ApiRoute {
        method: Method::POST,
        path: "/PlayingItems/{itemId}",
        endpoint: |filter| routing::on(filter, legacy_start),
    },
    ApiRoute {
        method: Method::POST,
        path: "/PlayingItems/{itemId}/Progress",
        endpoint: |filter| routing::on(filter, legacy_progress),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/PlayingItems/{itemId}",
        endpoint: |filter| routing::on(filter, legacy_stopped),
    },
];

/// The obsolete `/Users/{userId}/PlayingItems/...` forms, left out of the
/// spec and still served (the route's user is ignored, as in Jellyfin).
pub const HIDDEN_PLAYBACK_REPORT_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/PlayingItems/{itemId}",
        endpoint: |filter| routing::on(filter, legacy_start),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Users/{userId}/PlayingItems/{itemId}/Progress",
        endpoint: |filter| routing::on(filter, legacy_progress),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Users/{userId}/PlayingItems/{itemId}",
        endpoint: |filter| routing::on(filter, legacy_stopped),
    },
];

/// What a report says about the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    Start,
    Progress {
        position: Option<i64>,
        audio_stream_index: Option<i32>,
        subtitle_stream_index: Option<i32>,
    },
    Stopped {
        position: Option<i64>,
        failed: bool,
    },
}

/// `POST /Sessions/Playing` (`ReportPlaybackStart`).
async fn report_start(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<PlaybackStartInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(info) = body.map_err(|rejection| rejection.for_parameter("playbackStartInfo"))?;
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.started(progress_of_start(info))).await
}

/// `POST /Sessions/Playing/Progress` (`ReportPlaybackProgress`).
async fn report_progress(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<PlaybackProgressInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(info) =
        body.map_err(|rejection| rejection.for_parameter("playbackProgressInfo"))?;
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.progressed(info)).await
}

/// `POST /Sessions/Playing/Stopped` (`ReportPlaybackStopped`).
async fn report_stopped(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<PlaybackStopInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(info) = body.map_err(|rejection| rejection.for_parameter("playbackStopInfo"))?;
    let stop = StopReport {
        device_id: authorized.auth.info.device_id.as_deref(),
        item_id: info.item_id.into_uuid(),
        play_session_id: info.play_session_id.as_deref(),
        position_ticks: info.position_ticks,
        failed: info.failed,
    };
    safe_retry::learn_from_stop(&state, &stop).await?;
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.stopped(info)).await
}

/// `POST /Sessions/Playing/Ping?playSessionId=` (`PingPlaybackSession`):
/// keeps the play session's ffmpeg jobs alive.
async fn ping(
    _authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let play_session_id = params.required("playSessionId")?;
    state.transcodes.ping(play_session_id, None);
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `TranscodeManager.OnPlaybackProgress` (raised by starts too).
fn ping_transcodes(state: &AppState, play_session_id: Option<&str>, paused: Option<bool>) {
    if let Some(play_session_id) = play_session_id.filter(|id| !id.trim().is_empty()) {
        state.transcodes.ping(play_session_id, paused);
    }
}

/// A stopped playback kills its play session's ffmpeg jobs.
async fn kill_transcodes(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    play_session_id: Option<&str>,
) {
    if let Some(play_session_id) = play_session_id.filter(|id| !id.trim().is_empty()) {
        let device_id = authorized
            .auth
            .info
            .device_id
            .as_deref()
            .unwrap_or_default();
        state
            .transcodes
            .kill_jobs(device_id, Some(play_session_id), JobFiles::Delete)
            .await;
    }
}

/// `POST /PlayingItems/{itemId}` (obsolete `OnPlaybackStart`).
async fn legacy_start(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let info = PlaybackProgressInfo {
        can_seek: params.optional_bool("canSeek")?.unwrap_or(false),
        item_id: legacy_item(target),
        media_source_id: params.get("mediaSourceId").map(str::to_owned),
        audio_stream_index: params.optional("audioStreamIndex")?,
        subtitle_stream_index: params.optional("subtitleStreamIndex")?,
        play_method: params
            .optional_enum("playMethod")
            .unwrap_or(PlayMethod::Transcode),
        play_session_id: params.get("playSessionId").map(str::to_owned),
        live_stream_id: params.get("liveStreamId").map(str::to_owned),
        ..PlaybackProgressInfo::default()
    };
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.started(info)).await
}

/// `POST /PlayingItems/{itemId}/Progress` (obsolete `OnPlaybackProgress`).
async fn legacy_progress(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let info = PlaybackProgressInfo {
        item_id: legacy_item(target),
        position_ticks: params.optional("positionTicks")?,
        is_muted: params.optional_bool("isMuted")?.unwrap_or(false),
        is_paused: params.optional_bool("isPaused")?.unwrap_or(false),
        media_source_id: params.get("mediaSourceId").map(str::to_owned),
        audio_stream_index: params.optional("audioStreamIndex")?,
        subtitle_stream_index: params.optional("subtitleStreamIndex")?,
        volume_level: params.optional("volumeLevel")?,
        play_method: params
            .optional_enum("playMethod")
            .unwrap_or(PlayMethod::Transcode),
        play_session_id: params.get("playSessionId").map(str::to_owned),
        live_stream_id: params.get("liveStreamId").map(str::to_owned),
        repeat_mode: params
            .optional_enum("repeatMode")
            .unwrap_or(RepeatMode::RepeatNone),
        ..PlaybackProgressInfo::default()
    };
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.progressed(info)).await
}

/// `DELETE /PlayingItems/{itemId}` (obsolete `OnPlaybackStopped`).
async fn legacy_stopped(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let info = PlaybackStopInfo {
        item_id: legacy_item(target),
        position_ticks: params.optional("positionTicks")?,
        media_source_id: params.get("mediaSourceId").map(str::to_owned),
        play_session_id: params.get("playSessionId").map(str::to_owned),
        live_stream_id: params.get("liveStreamId").map(str::to_owned),
        next_media_type: params.get("nextMediaType").map(str::to_owned),
        ..PlaybackStopInfo::default()
    };
    let reporter = Reporter {
        state: &state,
        authorized: &authorized,
        origin: &origin,
    };
    Box::pin(reporter.stopped(info)).await
}

fn legacy_item(target: UserItemTarget) -> JfGuid {
    JfGuid::from(target.item_id.unwrap_or_else(Uuid::nil))
}

/// A report's caller.
#[derive(Clone, Copy)]
struct Reporter<'a> {
    state: &'a AppState,
    authorized: &'a Authorized<DefaultPolicy>,
    origin: &'a ClientOrigin,
}

impl Reporter<'_> {
    /// `OnPlaybackStart`; 204.
    async fn started(self, mut info: PlaybackProgressInfo) -> Result<Response, ApiError> {
        let state = self.state;
        info.play_method = self.checked_play_method(&info);
        ping_transcodes(state, info.play_session_id.as_deref(), Some(false));
        let session = self.session().await?;
        let item = now_playing_item(state, &session, info.item_id).await?;
        let session_id = session.id.as_deref().unwrap_or_default();
        session_playback::update_now_playing(state, session_id, &info, item.as_ref()).await?;
        apply_to_users(state, &session, info.item_id, Report::Start).await?;
        session_events::publish(state, SessionEvent::PlaybackStarted);
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// `OnPlaybackProgress`; 204.
    async fn progressed(self, mut info: PlaybackProgressInfo) -> Result<Response, ApiError> {
        let state = self.state;
        info.play_method = self.checked_play_method(&info);
        let paused = Some(info.is_paused);
        ping_transcodes(state, info.play_session_id.as_deref(), paused);
        let session = self.session().await?;
        let item = now_playing_item(state, &session, info.item_id).await?;
        let session_id = session.id.as_deref().unwrap_or_default();
        session_playback::update_now_playing(state, session_id, &info, item.as_ref()).await?;
        let report = Report::Progress {
            position: info.position_ticks,
            audio_stream_index: info.audio_stream_index,
            subtitle_stream_index: info.subtitle_stream_index,
        };
        apply_to_users(state, &session, info.item_id, report).await?;
        session_events::publish(state, SessionEvent::PlaybackProgress);
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// `KillTranscodingJobs`, then `OnPlaybackStopped`; 204.
    async fn stopped(self, info: PlaybackStopInfo) -> Result<Response, ApiError> {
        let state = self.state;
        kill_transcodes(state, self.authorized, info.play_session_id.as_deref()).await;
        let session = self.session().await?;
        if info.position_ticks.is_some_and(|position| position < 0) {
            // `ArgumentOutOfRangeException`.
            return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
        }
        let session_id = session.id.as_deref().unwrap_or_default();
        session_playback::stop(state, session_id, &info)?;
        let report = Report::Stopped {
            position: info.position_ticks,
            failed: info.failed,
        };
        apply_to_users(state, &session, info.item_id, report).await?;
        session_events::publish(state, SessionEvent::PlaybackStopped);
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// `RequestHelpers.GetSession`.
    async fn session(self) -> Result<SessionInfoDto, ApiError> {
        let info = &self.authorized.auth.info;
        session_activity::current_session(self.state, info, self.origin.remote_ip).await
    }

    /// `ValidatePlayMethod`: a transcode without a job of its play
    /// session is a direct play.
    fn checked_play_method(self, info: &PlaybackProgressInfo) -> PlayMethod {
        if info.play_method != PlayMethod::Transcode {
            return info.play_method;
        }
        let play_session_id = info
            .play_session_id
            .as_deref()
            .filter(|id| !id.trim().is_empty());
        let has_job = play_session_id.is_some_and(|id| {
            self.state.transcodes.job_for_session(id).is_some()
                || self.state.hls_jobs.has_play_session(id)
        });
        if has_job {
            PlayMethod::Transcode
        } else {
            PlayMethod::DirectPlay
        }
    }
}

/// `PlaybackStartInfo` is `PlaybackProgressInfo` by another name.
fn progress_of_start(info: PlaybackStartInfo) -> PlaybackProgressInfo {
    PlaybackProgressInfo {
        aspect_ratio: info.aspect_ratio,
        audio_stream_index: info.audio_stream_index,
        brightness: info.brightness,
        can_seek: info.can_seek,
        is_muted: info.is_muted,
        is_paused: info.is_paused,
        item: info.item,
        item_id: info.item_id,
        live_stream_id: info.live_stream_id,
        media_source_id: info.media_source_id,
        now_playing_queue: info.now_playing_queue,
        play_method: info.play_method,
        play_session_id: info.play_session_id,
        playback_order: info.playback_order,
        playback_start_time_ticks: info.playback_start_time_ticks,
        playlist_item_id: info.playlist_item_id,
        position_ticks: info.position_ticks,
        repeat_mode: info.repeat_mode,
        session_id: info.session_id,
        subtitle_stream_index: info.subtitle_stream_index,
        volume_level: info.volume_level,
    }
}

/// `GetNowPlayingItem`: the reported item, if the session's user may see
/// it (any item for an API key's session).
async fn now_playing_item(
    state: &AppState,
    session: &SessionInfoDto,
    item_id: JfGuid,
) -> Result<Option<Item>, ApiError> {
    if item_id.is_nil() {
        return Ok(None);
    }
    let id = ItemId::from_uuid(item_id.into_uuid());
    let user_id = session.user_id.into_uuid();
    if user_id.is_nil() {
        return item_list::item(state, id).await;
    }
    match user_checks::find_user(state, user_id).await? {
        Some(user) => item_list::visible_item(state, &user, id).await,
        None => Ok(None),
    }
}

/// `GetUsers(session)`: the report changes the data of the session's
/// user and its additional users, for items each may see. Jellyfin takes
/// any item by id; we take only items the user may see.
async fn apply_to_users(
    state: &AppState,
    session: &SessionInfoDto,
    item_id: JfGuid,
    report: Report,
) -> Result<(), ApiError> {
    if item_id.is_nil() {
        return Ok(());
    }
    let mut users = vec![session.user_id.into_uuid()];
    for additional in session.additional_users.iter().flatten() {
        users.push(additional.user_id.into_uuid());
    }
    let id = ItemId::from_uuid(item_id.into_uuid());
    let settings = resume_settings(state);
    for user_id in users.into_iter().filter(|id| !id.is_nil()) {
        let Some(user) = user_checks::find_user(state, user_id).await? else {
            continue;
        };
        let Some(item) = item_list::visible_item(state, &user, id).await? else {
            continue;
        };
        let mut data = user_data_batch::stored_user_data(state, &user, &item).await?;
        if update(&mut data, &item, &user, report, settings) {
            state.database.user_data().save(user.id, &data).await?;
            // `UserDataSaveReason.PlaybackProgress` is not announced.
            if !matches!(report, Report::Progress { .. }) {
                state
                    .user_data_notifier
                    .saved(user.id, std::slice::from_ref(&item));
            }
        }
    }
    Ok(())
}

/// The resume thresholds from the server configuration.
fn resume_settings(state: &AppState) -> ResumeSettings {
    let config = state.config.server();
    ResumeSettings {
        min_resume_pct: config.min_resume_pct,
        max_resume_pct: config.max_resume_pct,
        min_resume_duration_seconds: config.min_resume_duration_seconds,
        min_audiobook_resume: config.min_audiobook_resume,
        max_audiobook_resume: config.max_audiobook_resume,
    }
}

/// Changes `data` as the session manager does for `user`; `false` when
/// there is nothing to save (a failed playback).
fn update(
    data: &mut UserItemData,
    item: &Item,
    user: &UserDetails,
    report: Report,
    settings: ResumeSettings,
) -> bool {
    match report {
        Report::Start => {
            data.play_count += 1;
            data.last_played_date = Some(Utc::now());
            data.played = item.supports_played_status() && !item.supports_position_resume();
        }
        Report::Progress {
            position,
            audio_stream_index,
            subtitle_stream_index,
        } => {
            if let Some(position) = position {
                let _completed = settings.update_play_state(item, data, position);
            }
            data.audio_stream_index = audio_stream_index.filter(|_| user.remember_audio_selections);
            data.subtitle_stream_index =
                subtitle_stream_index.filter(|_| user.remember_subtitle_selections);
        }
        Report::Stopped { failed: true, .. } => return false,
        Report::Stopped {
            position: Some(position),
            ..
        } => {
            let _completed = settings.update_play_state(item, data, position);
        }
        Report::Stopped { position: None, .. } => {
            // No position: assume it was played to the end.
            data.play_count += 1;
            data.played = item.supports_played_status();
            data.playback_position_ticks = 0;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use jf_core::ItemKind;

    use super::*;

    const SETTINGS: ResumeSettings = ResumeSettings {
        min_resume_pct: 5,
        max_resume_pct: 90,
        min_resume_duration_seconds: 300,
        min_audiobook_resume: 5,
        max_audiobook_resume: 5,
    };

    fn item(kind: ItemKind) -> Item {
        let mut item = Item::new(ItemId::from_uuid(Uuid::nil()), kind, "x");
        item.run_time_ticks = Some(60_000_000_000);
        item
    }

    #[test]
    fn a_start_counts_a_play_and_marks_only_unresumable_items() {
        let user = UserDetails::default();
        let mut data = UserItemData::new("key".to_owned());
        data.played = true;
        assert!(update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            Report::Start,
            SETTINGS
        ));
        assert_eq!(
            (data.play_count, data.played),
            (1, false),
            "a video starts unplayed"
        );
        assert!(data.last_played_date.is_some());
        update(
            &mut data,
            &item(ItemKind::Audio),
            &user,
            Report::Start,
            SETTINGS,
        );
        assert_eq!(
            (data.play_count, data.played),
            (2, true),
            "a song is played on start"
        );
        update(
            &mut data,
            &item(ItemKind::Photo),
            &user,
            Report::Start,
            SETTINGS,
        );
        assert!(!data.played, "no played state");
    }

    #[test]
    fn progress_keeps_streams_the_user_remembers() {
        let mut user = UserDetails {
            remember_audio_selections: true,
            ..UserDetails::default()
        };
        let mut data = UserItemData::new("key".to_owned());
        data.subtitle_stream_index = Some(4);
        let report = Report::Progress {
            position: Some(30_000_000_000),
            audio_stream_index: Some(2),
            subtitle_stream_index: Some(3),
        };
        update(&mut data, &item(ItemKind::Movie), &user, report, SETTINGS);
        assert_eq!(data.playback_position_ticks, 30_000_000_000);
        assert_eq!(data.audio_stream_index, Some(2));
        assert_eq!(data.subtitle_stream_index, None, "forgotten");
        user.remember_subtitle_selections = true;
        user.remember_audio_selections = false;
        let report = Report::Progress {
            position: None,
            audio_stream_index: Some(1),
            subtitle_stream_index: Some(3),
        };
        update(&mut data, &item(ItemKind::Movie), &user, report, SETTINGS);
        assert_eq!(
            data.playback_position_ticks, 30_000_000_000,
            "no position, kept"
        );
        assert_eq!(
            (data.audio_stream_index, data.subtitle_stream_index),
            (None, Some(3))
        );
    }

    #[test]
    fn a_stop_without_a_position_is_a_full_play() {
        let user = UserDetails::default();
        let mut data = UserItemData::new("key".to_owned());
        data.playback_position_ticks = 9;
        let stopped = Report::Stopped {
            position: None,
            failed: false,
        };
        assert!(update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            stopped,
            SETTINGS
        ));
        assert_eq!(
            (data.play_count, data.played, data.playback_position_ticks),
            (1, true, 0)
        );
        let failed = Report::Stopped {
            position: Some(5),
            failed: true,
        };
        assert!(!update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            failed,
            SETTINGS
        ));
        let near_end = Report::Stopped {
            position: Some(59_000_000_000),
            failed: false,
        };
        data.played = false;
        update(&mut data, &item(ItemKind::Movie), &user, near_end, SETTINGS);
        assert_eq!((data.play_count, data.played), (1, true), "no extra play");
    }
}
