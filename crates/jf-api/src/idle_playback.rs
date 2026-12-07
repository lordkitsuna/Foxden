//! `run_idle_playback_check`: Jellyfin's `CheckForIdlePlayback`. Every 5
//! minutes, a session that plays but has not reported for more than 5
//! minutes is stopped as by a stop report at its last position.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use jf_model::generated::objects::PlaybackStopInfo;
use jf_model::generated::objects::SessionInfoDto;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::session_playback;

/// How often the check runs, and how long a playing session may go
/// without a report.
const IDLE_AFTER: Duration = Duration::from_secs(5 * 60);

/// Checks every 5 minutes until `shutdown`.
pub async fn run_idle_playback_check(state: AppState, shutdown: CancellationToken) {
    let mut checks = tokio::time::interval(IDLE_AFTER);
    checks.tick().await;
    loop {
        tokio::select! {
            _ = checks.tick() => {}
            () = shutdown.cancelled() => return,
        }
        for session in idle_sessions(&state.sessions.all(), Utc::now()) {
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
    use jf_model::generated::objects::BaseItemDto;
    use jf_model::generated::objects::SessionInfoDto;

    use super::idle_sessions;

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
}
