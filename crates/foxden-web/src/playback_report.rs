//! `PlaybackReport`: the fields of Jellyfin's `PlaybackStartInfo`,
//! `PlaybackProgressInfo` and `PlaybackStopInfo` the player sends (the
//! same JSON names; the server ignores fields an endpoint does not have).
//! The islands send these instead of `foxden-model`'s full DTOs, whose
//! serializers (with nested `BaseItemDto`s) added about 60 KB to the
//! WASM package (ADR 0032).

use serde::Serialize;

use crate::browser_api::BrowserApi;
use crate::browser_api::Delivery;
use crate::playback_info::PlaybackPlan;
use crate::ticks;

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
