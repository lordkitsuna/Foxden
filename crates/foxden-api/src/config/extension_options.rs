//! `ExtensionOptions`: the switches for our extensions to Jellyfin's API
//! (ADR 0005), kept in `extensions.toml`. Each defaults to on; a switched
//! off extension's `/foxden/` routes answer 404 and plain Jellyfin requests
//! never see a difference either way.

use serde::Deserialize;
use serde::Serialize;

/// Which extensions are on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
#[expect(clippy::struct_excessive_bools, reason = "one switch per extension")]
pub struct ExtensionOptions {
    /// ADR 0011: users may have audio mixed to stereo on the server, per
    /// device (`/foxden/Playback/StereoDownmix`).
    pub stereo_downmix: bool,
    /// ADR 0019: playback decisions are stored for the dashboard
    /// (`/foxden/Playback/Decisions`). Off, the route answers 404 and only
    /// the decisions the safe retry learns from are stored (a device's,
    /// while `safe_retry` is on).
    pub decision_records: bool,
    /// ADR 0019 layer 1: a same-language audio track that plays directly
    /// instead of transcoding the default one.
    pub compatible_audio_track: bool,
    /// ADR 0019: a device that fails with a bolder decision gets the
    /// faithful one for media like it from then on
    /// (`/foxden/Playback/LearnedLimits`). It learns from a device's stored
    /// decisions, which are stored while it is on even when
    /// `decision_records` is off.
    pub safe_retry: bool,
    /// ADR 0019 layer 3: a transcode only for the audio keeps the video
    /// for copying.
    pub video_copy: bool,
    /// ADR 0019 layer 4: bitrate limits are checked against the peak
    /// bitrate measured at scan time when it is above the average.
    pub peak_bitrate: bool,
    /// ADR 0019 item 8: administrators' per-device settings over the
    /// profile (`/foxden/Playback/DeviceOverrides`).
    pub device_overrides: bool,
    /// Movies and series no provider id identifies, for the dashboard
    /// (`/foxden/Library/Unmatched`).
    pub unmatched_report: bool,
    /// ADR 0026: users may drop a series or video from Continue Watching
    /// and Next Up until they play it again
    /// (`/foxden/Users/{userId}/Items/{itemId}/Hidden`).
    pub hidden_resume_items: bool,
    /// P23.8n: users' audio and subtitle defaults per library, before
    /// their own settings (`/foxden/Users/{userId}/LibraryTrackDefaults`).
    pub library_track_defaults: bool,
    /// P23.8p: users' parametric equalizer profiles
    /// (`/foxden/Users/{userId}/EqualizerProfiles`).
    pub equalizer: bool,
    /// ADR 0027: a video stopped during its end credits (an ending
    /// chapter after the middle) counts as played.
    pub played_by_end_credits: bool,
    /// Log files past `LogFileRetentionDays` are compressed into
    /// `<log>/archive.log.zst` instead of deleted, and still listed by
    /// `/System/Logs`.
    pub log_archive: bool,
    /// The most the log archive may hold, in MiB; the oldest logs go
    /// first. 0: no limit.
    pub log_archive_max_megabytes: u64,
    /// ADR 0031: intro, credits, recap and preview segments read from
    /// chapter names (`GET /MediaSegments/{itemId}`).
    pub chapter_segments: bool,
    /// ADR 0031: intros and credits found by comparing the audio of a
    /// season's episodes (the Media Segment Scan task).
    pub audio_segments: bool,
}

impl Default for ExtensionOptions {
    fn default() -> Self {
        Self {
            stereo_downmix: true,
            decision_records: true,
            compatible_audio_track: true,
            safe_retry: true,
            video_copy: true,
            peak_bitrate: true,
            device_overrides: true,
            unmatched_report: true,
            hidden_resume_items: true,
            library_track_defaults: true,
            equalizer: true,
            played_by_end_credits: true,
            log_archive: true,
            log_archive_max_megabytes: 0,
            chapter_segments: true,
            audio_segments: true,
        }
    }
}
