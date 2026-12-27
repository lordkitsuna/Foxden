//! `PlaybackReport`: the fields of Jellyfin's `PlaybackStartInfo`,
//! `PlaybackProgressInfo` and `PlaybackStopInfo` the player sends (the
//! same JSON names; the server ignores fields an endpoint does not have).
//! The islands send these instead of `foxden-model`'s full DTOs, whose
//! serializers (with nested `BaseItemDto`s) added about 60 KB to the
//! WASM package (ADR 0032).

use std::time::Duration;

use serde::Serialize;

use crate::browser_api::BrowserApi;
use crate::browser_api::Delivery;
use crate::playback_info::PlaybackPlan;
use crate::ticks;
use crate::utc_time::UtcTime;

/// Time between progress reports, as jellyfin-web sends them: on the
/// clock, not the media's (a seek back must not silence them), and while
/// paused too. The server's HLS job dies a minute after the last report,
/// and a playback without one for five minutes is stopped.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// What a timer may fire early by, on a coarse clock.
const TIMER_SLACK_MS: f64 = 500.0;

/// Whether a progress report is due at `now`, the last sent at `last`.
pub fn is_due(last: UtcTime, now: UtcTime) -> bool {
    now - last >= REPORT_INTERVAL.as_secs_f64() * 1000.0 - TIMER_SLACK_MS
}

/// Which report a playback sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackEvent {
    Start,
    Progress { paused: bool },
    Stop,
}

/// One playback report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackReport {
    pub item_id: String,
    pub media_source_id: String,
    pub play_session_id: String,
    pub position_ticks: i64,
    pub is_paused: bool,
    pub can_seek: bool,
    /// `PlayMethod`: `DirectPlay`, `DirectStream` or `Transcode`.
    pub play_method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_stream_index: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_stream_index: Option<i32>,
}

impl PlaybackReport {
    /// `event`'s report of `item_id` played by `plan`, at `position`
    /// seconds.
    #[must_use]
    pub fn new(item_id: String, plan: &PlaybackPlan, position: f64, event: PlaybackEvent) -> Self {
        Self {
            item_id,
            media_source_id: plan.media_source_id.clone(),
            play_session_id: plan.play_session_id.clone(),
            position_ticks: ticks::from_seconds(position),
            is_paused: matches!(event, PlaybackEvent::Progress { paused: true }),
            can_seek: true,
            play_method: plan.play_method.as_str(),
            audio_stream_index: plan.audio_stream_index,
            subtitle_stream_index: plan.subtitle_stream_index,
        }
    }

    /// Sends the report as `event` (the stop kept alive, so it survives
    /// leaving the page). A lost report is not worth an error: the next
    /// one carries on.
    pub fn send(self, api: &BrowserApi, event: PlaybackEvent) {
        let api = api.clone();
        leptos::task::spawn_local(async move {
            let (path, delivery) = match event {
                PlaybackEvent::Start => ("Sessions/Playing", Delivery::Normal),
                PlaybackEvent::Progress { .. } => ("Sessions/Playing/Progress", Delivery::Normal),
                PlaybackEvent::Stop => ("Sessions/Playing/Stopped", Delivery::KeepAlive),
            };
            drop(api.post_and_forget(path, &self, delivery).await);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_due_every_ten_seconds_of_the_clock() {
        let last = UtcTime(1_000_000.0);
        assert!(!is_due(last, last + 5_000.0));
        assert!(
            is_due(last, last + 9_800.0),
            "a timer firing a little early"
        );
        assert!(is_due(last, last + 60_000.0));
        assert!(is_due(UtcTime(f64::NEG_INFINITY), last), "nothing sent yet");
    }
}
