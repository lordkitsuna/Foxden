//! `PlaystateController`'s playback reports, as far as they change the
//! user's data (`SessionManager.OnPlaybackStart`, `OnPlaybackProgress`,
//! `OnPlaybackStopped`), and as they keep ffmpeg jobs alive or stop them
//! (`TranscodeManager.OnPlaybackProgress`, `KillTranscodingJobs`). Now
//! playing and automatic progress belong to sessions (P14.2).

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
use jf_model::generated::objects::PlaybackProgressInfo;
use jf_model::generated::objects::PlaybackStartInfo;
use jf_model::generated::objects::PlaybackStopInfo;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::QueryParams;
use crate::UserItemTarget;
use crate::item_list;
use crate::safe_retry;
use crate::safe_retry::StopReport;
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
    body: Result<JsonBody<PlaybackStartInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(info) = body.map_err(|rejection| rejection.for_parameter("playbackStartInfo"))?;
    ping_transcodes(&state, info.play_session_id.as_deref(), Some(false));
    apply(&state, &authorized, info.item_id.into_uuid(), Report::Start).await
}

/// `POST /Sessions/Playing/Progress` (`ReportPlaybackProgress`).
async fn report_progress(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    body: Result<JsonBody<PlaybackProgressInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(info) =
        body.map_err(|rejection| rejection.for_parameter("playbackProgressInfo"))?;
    ping_transcodes(
        &state,
        info.play_session_id.as_deref(),
        Some(info.is_paused),
    );
    let report = Report::Progress {
        position: info.position_ticks,
        audio_stream_index: info.audio_stream_index,
        subtitle_stream_index: info.subtitle_stream_index,
    };
    apply(&state, &authorized, info.item_id.into_uuid(), report).await
}

/// `POST /Sessions/Playing/Stopped` (`ReportPlaybackStopped`).
async fn report_stopped(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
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
    kill_transcodes(&state, &authorized, info.play_session_id.as_deref()).await;
    let report = Report::Stopped {
        position: info.position_ticks,
        failed: info.failed,
    };
    apply(&state, &authorized, info.item_id.into_uuid(), report).await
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
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    params.optional::<i32>("audioStreamIndex")?;
    params.optional::<i32>("subtitleStreamIndex")?;
    params.optional_bool("canSeek")?;
    ping_transcodes(&state, params.get("playSessionId"), Some(false));
    apply(&state, &authorized, legacy_item(target), Report::Start).await
}

/// `POST /PlayingItems/{itemId}/Progress` (obsolete `OnPlaybackProgress`).
async fn legacy_progress(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let report = Report::Progress {
        position: params.optional("positionTicks")?,
        audio_stream_index: params.optional("audioStreamIndex")?,
        subtitle_stream_index: params.optional("subtitleStreamIndex")?,
    };
    params.optional::<i32>("volumeLevel")?;
    let paused = params.optional_bool("isPaused")?.unwrap_or(false);
    params.optional_bool("isMuted")?;
    ping_transcodes(&state, params.get("playSessionId"), Some(paused));
    apply(&state, &authorized, legacy_item(target), report).await
}

/// `DELETE /PlayingItems/{itemId}` (obsolete `OnPlaybackStopped`).
async fn legacy_stopped(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let report = Report::Stopped {
        position: params.optional("positionTicks")?,
        failed: false,
    };
    kill_transcodes(&state, &authorized, params.get("playSessionId")).await;
    apply(&state, &authorized, legacy_item(target), report).await
}

fn legacy_item(target: UserItemTarget) -> Uuid {
    target.item_id.unwrap_or_else(Uuid::nil)
}

/// Applies the report to the caller's data for the item (no user for an
/// API key) and answers 204. Jellyfin takes any item by id; we take only
/// items the user may see.
async fn apply(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    item_id: Uuid,
    report: Report,
) -> Result<Response, ApiError> {
    if let Report::Stopped {
        position: Some(position),
        ..
    } = report
        && position < 0
    {
        // `ArgumentOutOfRangeException`.
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let user_id = user_checks::principal_user_id(&authorized.auth.info);
    if user_id.is_nil() || item_id.is_nil() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let Some(user) = user_checks::find_user(state, user_id).await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let item = item_list::visible_item(state, &user, ItemId::from_uuid(item_id)).await?;
    if let Some(item) = item {
        let mut data = user_data_batch::stored_user_data(state, &user, &item).await?;
        let settings = resume_settings(state);
        // `UserDataSaveReason.PlaybackProgress` is not announced.
        let announced = !matches!(report, Report::Progress { .. });
        if update(&mut data, &item, &user, report, settings) {
            state.database.user_data().save(user.id, &data).await?;
            if announced {
                state
                    .user_data_notifier
                    .saved(user.id, std::slice::from_ref(&item));
            }
        }
    }
    Ok(StatusCode::NO_CONTENT.into_response())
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
