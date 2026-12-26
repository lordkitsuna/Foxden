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
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::UserDetails;
use foxden_media::transcode_manager::JobFiles;
use foxden_model::JfGuid;
use foxden_model::generated::enums::PlayMethod;
use foxden_model::generated::enums::RepeatMode;
use foxden_model::generated::objects::PlaybackProgressInfo;
use foxden_model::generated::objects::PlaybackStartInfo;
use foxden_model::generated::objects::PlaybackStopInfo;
use foxden_model::generated::objects::SessionInfoDto;
use std::time::Instant;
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
use crate::events::server_event::ServerEvent;
use crate::events::server_events;
use crate::events::server_events::ReportedPlayback;
use crate::items::item_list;
use crate::playback::playback_user_data;
use crate::playback::playback_user_data::KnownUserItem;
use crate::playback::playback_user_data::PlaybackReport;
use crate::playback::safe_retry;
use crate::playback::safe_retry::StopReport;
use crate::sessions::session_activity;
use crate::sessions::session_events;
use crate::sessions::session_playback;
use crate::sessions::session_registry::SessionEvent;
use crate::sessions::session_registry::SharedSession;
use crate::users::user_checks;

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
    state.media.transcodes.ping(play_session_id, None);
    state.media.hls_jobs.ping(play_session_id, Instant::now());
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `TranscodeManager.OnPlaybackProgress` (raised by starts too).
fn ping_transcodes(state: &AppState, play_session_id: Option<&str>, paused: Option<bool>) {
    if let Some(play_session_id) = play_session_id.filter(|id| !id.trim().is_empty()) {
        state.media.transcodes.ping(play_session_id, paused);
        state.media.hls_jobs.ping(play_session_id, Instant::now());
    }
}

/// A stopped playback kills its play session's ffmpeg jobs and closes its
/// natively made HLS playbacks (so they stop counting against the user's
/// stream limit).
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
            .media
            .hls_jobs
            .stop(Some(device_id), Some(play_session_id));
        state
            .media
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
        let loaded = now_playing_item(state, session.info(), info.item_id).await?;
        let session_id = session.id();
        // The old clock stops first: a tick while this report awaits
        // would write its older position (and play state) over it.
        state.automatic_progress.stop(session_id);
        info.item = session_playback::update_now_playing(
            state,
            session_id,
            &info,
            loaded.item.as_ref(),
            loaded.user.as_ref(),
        )
        .await?;
        let item_id = info.item_id;
        let playing = info.item.clone();
        let event = server_events::playback(session.info(), progress_report(&info));
        state.automatic_progress.start(state, session_id, info);
        let saved = playback_user_data::apply_to_users(
            state,
            session.info(),
            item_id,
            PlaybackReport::Start,
            None,
            loaded.known(),
        )
        .await;
        server_events::publish(state, ServerEvent::PlaybackStart(event));
        saved?;
        session_events::publish(state, SessionEvent::PlaybackStarted);
        let session = session.info();
        session_playback::log_playback(state, session, playing.as_ref(), item_id, true).await;
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// `OnPlaybackProgress`; 204.
    async fn progressed(self, mut info: PlaybackProgressInfo) -> Result<Response, ApiError> {
        let state = self.state;
        info.play_method = self.checked_play_method(&info);
        let paused = Some(info.is_paused);
        ping_transcodes(state, info.play_session_id.as_deref(), paused);
        let session = self.session().await?;
        let loaded = now_playing_item(state, session.info(), info.item_id).await?;
        let session_id = session.id();
        // The old clock stops first: a tick while this report awaits
        // would write its older position (and play state) over it.
        state.automatic_progress.stop(session_id);
        info.item = session_playback::update_now_playing(
            state,
            session_id,
            &info,
            loaded.item.as_ref(),
            loaded.user.as_ref(),
        )
        .await?;
        let report = PlaybackReport::Progress {
            position: info.position_ticks,
            audio_stream_index: info.audio_stream_index,
            subtitle_stream_index: info.subtitle_stream_index,
        };
        let saved = playback_user_data::apply_to_users(
            state,
            session.info(),
            info.item_id,
            report,
            info.media_source_id.as_deref(),
            loaded.known(),
        )
        .await;
        let event = server_events::playback(session.info(), progress_report(&info));
        server_events::publish(state, ServerEvent::PlaybackProgress(event));
        saved?;
        session_events::publish(state, SessionEvent::PlaybackProgress);
        state.automatic_progress.start(state, session_id, info);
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
        session_playback::end_playback(state, session.info(), &info).await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    /// `RequestHelpers.GetSession`.
    async fn session(self) -> Result<SharedSession, ApiError> {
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
            self.state.media.transcodes.job_for_session(id).is_some()
                || self.state.media.hls_jobs.has_play_session(id)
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

/// What `GetNowPlayingItem` loaded: the session's user (none without
/// one) and the reported item, if that user may see it.
struct NowPlaying {
    user: Option<UserDetails>,
    item: Option<Item>,
}

impl NowPlaying {
    /// The user and item, for the user data not to load them again.
    fn known(&self) -> Option<KnownUserItem<'_>> {
        let user = self.user.as_ref()?;
        Some(KnownUserItem {
            user,
            item: self.item.as_ref(),
        })
    }
}

/// `GetNowPlayingItem`: the reported item, if the session's user may see
/// it (any item for an API key's session).
async fn now_playing_item(
    state: &AppState,
    session: &SessionInfoDto,
    item_id: JfGuid,
) -> Result<NowPlaying, ApiError> {
    let user_id = session.user_id.into_uuid();
    // The queue's items are shown as this user may see them.
    let user = if user_id.is_nil() {
        None
    } else {
        user_checks::find_user(state, user_id).await?
    };
    let item = if item_id.is_nil() {
        None
    } else {
        let id = ItemId::from_uuid(item_id.into_uuid());
        match &user {
            Some(user) => item_list::visible_item(state, user, id).await?,
            None if user_id.is_nil() => item_list::item(state, id).await?,
            None => None,
        }
    };
    Ok(NowPlaying { user, item })
}

/// A start or progress report as events show it.
fn progress_report(info: &PlaybackProgressInfo) -> ReportedPlayback<'_> {
    ReportedPlayback {
        item_id: info.item_id,
        item_name: info.item.as_ref().and_then(|item| item.name.as_deref()),
        play_session_id: info.play_session_id.as_deref(),
        position_ticks: info.position_ticks,
        is_paused: info.is_paused,
    }
}
