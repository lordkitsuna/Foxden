//! `run_playback_checks`: Jellyfin's session check timers.
//! `CheckForIdlePlayback`: every 5 minutes, a session that plays but has
//! not reported for more than 5 minutes is stopped as by a stop report at
//! its last position. `CheckForInactiveSteams`: every minute, when
//! `InactiveSessionThreshold` (minutes) is above 0, a session paused for
//! longer is sent a `Stop` playstate command.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use foxden_model::JfDateTime;
use foxden_model::generated::enums::PlaystateCommand;
use foxden_model::generated::objects::PlaybackStopInfo;
use foxden_model::generated::objects::PlaystateRequest;
use foxden_model::generated::objects::SessionInfoDto;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::sessions::remote_control;
use crate::sessions::session_playback;

/// How often the check runs, and how long a playing session may go
/// without a report.
const IDLE_AFTER: Duration = Duration::from_secs(5 * 60);

/// How often inactive sessions are looked for.
const INACTIVE_CHECK: Duration = Duration::from_secs(60);

/// Runs both checks until `shutdown`.
pub async fn run_playback_checks(state: AppState, shutdown: CancellationToken) {
    tokio::join!(
        run_idle_check(state.clone(), shutdown.clone()),
        run_inactive_check(state, shutdown),
    );
}

/// Every minute until `shutdown`: stops sessions paused too long.
async fn run_inactive_check(state: AppState, shutdown: CancellationToken) {
    let mut checks = tokio::time::interval(INACTIVE_CHECK);
    checks.tick().await;
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            () = shutdown.cancelled() => return,
        }
        let threshold = state.config.server().inactive_session_threshold;
        if threshold <= 0 {
            continue;
        }
        let limit = chrono::Duration::minutes(i64::from(threshold));
        for session in inactive_sessions(&session_infos(&state), Utc::now(), limit) {
            stop_inactive(&state, &session);
        }
    }
}

/// Every session, without its capabilities and queue (the checks read
/// neither).
fn session_infos(state: &AppState) -> Vec<SessionInfoDto> {
    let mut infos = Vec::new();
    for session in state.sessions.all_shared() {
        infos.push(session.into_info());
    }
    infos
}

/// The sessions playing but paused for longer than `limit`.
fn inactive_sessions(
    sessions: &[SessionInfoDto],
    now: DateTime<Utc>,
    limit: chrono::Duration,
) -> Vec<SessionInfoDto> {
    let mut inactive = Vec::new();
    for session in sessions {
        let paused = session
            .play_state
            .as_ref()
            .is_some_and(|state| state.is_paused);
        let paused_since = session.last_paused_date.map(JfDateTime::into_datetime);
        if session.now_playing_item.is_some()
            && paused
            && paused_since.is_some_and(|since| now - since > limit)
        {
            inactive.push(session.clone());
        }
    }
    inactive
}

/// `SendPlaystateCommand(session, session, Stop)`: the session controls
/// itself, so its user (`N`) or, for an API key, the empty id in `D`
/// form is the controlling user.
fn stop_inactive(state: &AppState, session: &SessionInfoDto) {
    let session_id = session.id.as_deref().unwrap_or_default();
    tracing::debug!(
        session = session_id,
        "Session has been inactive. Stopping it."
    );
    let request = PlaystateRequest {
        command: PlaystateCommand::Stop,
        controlling_user_id: Some(session.user_id.into_uuid().hyphenated().to_string()),
        seek_position_ticks: session
            .play_state
            .as_ref()
            .and_then(|state| state.position_ticks),
    };
    if let Err(error) = remote_control::send_playstate(state, Some(session), session_id, request) {
        tracing::debug!(
            ?error,
            "Error calling SendPlaystateCommand for an inactive session"
        );
    }
}

/// Every 5 minutes until `shutdown`: stops idle playback.
async fn run_idle_check(state: AppState, shutdown: CancellationToken) {
    let mut checks = tokio::time::interval(IDLE_AFTER);
    checks.tick().await;
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            () = shutdown.cancelled() => return,
        }
        for session in idle_sessions(&session_infos(&state), Utc::now()) {
            tracing::debug!(session = ?session.id, "Session has gone idle while playing");
            if let Err(error) = stop_idle(&state, &session).await {
                tracing::debug!(?error, "Error calling OnPlaybackStopped");
            }
        }
    }
}

/// The sessions playing without a report for more than 5 minutes.
fn idle_sessions(sessions: &[SessionInfoDto], now: DateTime<Utc>) -> Vec<SessionInfoDto> {
    let limit = chrono::Duration::from_std(IDLE_AFTER).unwrap_or(chrono::Duration::MAX);
    let mut idle = Vec::new();
    for session in sessions {
        let check_in = session.last_playback_check_in.into_datetime();
        if session.now_playing_item.is_some() && now - check_in > limit {
            idle.push(session.clone());
        }
    }
    idle
}

/// A stop report for the item the session plays, at its position.
async fn stop_idle(state: &AppState, session: &SessionInfoDto) -> Result<(), crate::ApiError> {
    let play_state = session.play_state.as_ref();
    let info = PlaybackStopInfo {
        item: session.now_playing_item.clone(),
        item_id: session
            .now_playing_item
            .as_ref()
            .map(|item| item.id)
            .unwrap_or_default(),
        session_id: session.id.clone(),
        media_source_id: play_state.and_then(|state| state.media_source_id.clone()),
        position_ticks: play_state.and_then(|state| state.position_ticks),
        ..PlaybackStopInfo::default()
    };
    session_playback::end_playback(state, session, &info).await
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use chrono::Utc;
    use foxden_model::generated::objects::BaseItemDto;
    use foxden_model::generated::objects::PlayerStateInfo;
    use foxden_model::generated::objects::SessionInfoDto;

    use super::idle_sessions;
    use super::inactive_sessions;

    #[test]
    fn playing_sessions_without_a_report_for_five_minutes_are_idle() {
        let now = Utc::now();
        let session = |playing: bool, minutes: i64, id: &str| SessionInfoDto {
            id: Some(id.to_owned()),
            now_playing_item: playing.then(BaseItemDto::default),
            last_playback_check_in: (now - Duration::minutes(minutes)).into(),
            ..SessionInfoDto::default()
        };
        let sessions = [
            session(true, 6, "idle"),
            session(true, 4, "recent"),
            session(false, 60, "stopped"),
        ];
        let idle: Vec<Option<String>> = idle_sessions(&sessions, now)
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert_eq!(idle, [Some("idle".to_owned())]);
    }

    #[test]
    fn sessions_paused_past_the_threshold_are_inactive() {
        let now = Utc::now();
        let session = |paused_minutes: Option<i64>, id: &str| {
            let paused = paused_minutes.is_some();
            SessionInfoDto {
                id: Some(id.to_owned()),
                now_playing_item: Some(BaseItemDto::default()),
                play_state: Some(PlayerStateInfo {
                    is_paused: paused,
                    ..PlayerStateInfo::default()
                }),
                last_paused_date: paused_minutes
                    .map(|minutes| (now - Duration::minutes(minutes)).into()),
                ..SessionInfoDto::default()
            }
        };
        let sessions = [
            session(Some(11), "inactive"),
            session(Some(9), "recent"),
            session(None, "playing"),
        ];
        let inactive: Vec<Option<String>> =
            inactive_sessions(&sessions, now, Duration::minutes(10))
                .into_iter()
                .map(|session| session.id)
                .collect();
        assert_eq!(inactive, [Some("inactive".to_owned())]);
    }
}
