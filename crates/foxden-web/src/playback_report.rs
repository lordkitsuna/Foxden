//! `PlaybackReport`: the fields of Jellyfin's `PlaybackStartInfo`,
//! `PlaybackProgressInfo` and `PlaybackStopInfo` the player sends (the
//! same JSON names; the server ignores fields an endpoint does not have).
//! The islands send these instead of `foxden-model`'s full DTOs, whose
//! serializers (with nested `BaseItemDto`s) added about 60 KB to the
//! WASM package (ADR 0032).

use serde::Serialize;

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
