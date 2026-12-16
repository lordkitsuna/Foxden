//! `JobPacing`: whether a job's ffmpeg is throttled and its old segments
//! deleted (`TranscodeManager.EnableThrottling`, `EnableSegmentCleaning`),
//! and `PacingSettings`, the `EncodingOptions` both read on every tick.

use std::sync::Arc;

use crate::transcoding_job::TranscodingJobKind;

/// Ten million ticks a second.
const TICKS_PER_SECOND: i64 = 10_000_000;
/// Shorter sources are neither throttled nor cleaned.
const MIN_RUNTIME_TICKS: i64 = 5 * 60 * TICKS_PER_SECOND;

/// The settings, read when a timer ticks (Jellyfin's `GetOptions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacingSettings {
    pub enable_throttling: bool,
    /// At least 60 s are used.
    pub throttle_delay_seconds: i32,
    pub enable_segment_deletion: bool,
    /// At least 20 s are used.
    pub segment_keep_seconds: i32,
}

impl Default for PacingSettings {
    /// `EncodingOptions`' defaults.
    fn default() -> Self {
        Self {
            enable_throttling: false,
            throttle_delay_seconds: 180,
            enable_segment_deletion: false,
            segment_keep_seconds: 720,
        }
    }
}

/// Where the manager reads the current settings.
pub type PacingSource = Arc<dyn Fn() -> PacingSettings + Send + Sync>;

/// `MediaProtocol` of the input, as far as pacing asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputProtocol {
    File,
    Http,
    Other,
}

/// What is read (`IsInputVideo`, `VideoType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamInput {
    /// `VideoType.VideoFile`.
    VideoFile,
    /// A disc image or folder.
    OtherVideo,
    Audio,
}

/// The stream facts the conditions look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacedStream {
    pub protocol: InputProtocol,
    pub input: StreamInput,
    pub runtime_ticks: Option<i64>,
    pub kind: TranscodingJobKind,
    /// `SegmentLength`.
    pub segment_length_seconds: i64,
}

/// What a job gets once its output is ready.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JobPacing {
    /// A throttler (when ffmpeg has pause keys).
    pub throttle: bool,
    /// A segment cleaner, for segments of this length.
    pub segment_length_seconds: Option<i64>,
}

impl JobPacing {
    /// Jellyfin's conditions: throttling for video files read from disk,
    /// segment cleaning for HLS of video read from disk or HTTP; both for
    /// sources of five minutes or more.
    #[must_use]
    pub fn for_stream(stream: &PacedStream) -> Self {
        let long = stream
            .runtime_ticks
            .is_some_and(|ticks| ticks >= MIN_RUNTIME_TICKS);
        let throttle = long
            && stream.protocol == InputProtocol::File
            && stream.input == StreamInput::VideoFile;
        let clean = long
            && matches!(stream.protocol, InputProtocol::File | InputProtocol::Http)
            && stream.input != StreamInput::Audio
            && stream.kind == TranscodingJobKind::Hls;
        Self {
            throttle,
            segment_length_seconds: clean.then_some(stream.segment_length_seconds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::InputProtocol;
    use super::JobPacing;
    use super::PacedStream;
    use super::StreamInput;
    use crate::transcoding_job::TranscodingJobKind;

    #[test]
    fn conditions() {
        let stream = PacedStream {
            protocol: InputProtocol::File,
            input: StreamInput::VideoFile,
            runtime_ticks: Some(3_000_000_000),
            kind: TranscodingJobKind::Hls,
            segment_length_seconds: 6,
        };
        let both = JobPacing {
            throttle: true,
            segment_length_seconds: Some(6),
        };
        assert_eq!(JobPacing::for_stream(&stream), both);
        let short = PacedStream {
            runtime_ticks: Some(2_999_999_999),
            ..stream
        };
        assert_eq!(JobPacing::for_stream(&short), JobPacing::default());
        let http = PacedStream {
            protocol: InputProtocol::Http,
            ..stream
        };
        let cleaned = JobPacing {
            throttle: false,
            segment_length_seconds: Some(6),
        };
        assert_eq!(
            JobPacing::for_stream(&http),
            cleaned,
            "HTTP is cleaned, not throttled"
        );
        let disc = PacedStream {
            input: StreamInput::OtherVideo,
            ..stream
        };
        assert_eq!(JobPacing::for_stream(&disc), cleaned);
        let progressive = PacedStream {
            kind: TranscodingJobKind::Progressive,
            ..stream
        };
        let throttled = JobPacing {
            throttle: true,
            segment_length_seconds: None,
        };
        assert_eq!(JobPacing::for_stream(&progressive), throttled);
        let audio = PacedStream {
            input: StreamInput::Audio,
            ..stream
        };
        assert_eq!(JobPacing::for_stream(&audio), JobPacing::default());
    }
}
