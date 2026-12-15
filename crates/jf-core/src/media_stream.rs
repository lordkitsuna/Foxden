//! `MediaStream`: one audio, video, subtitle or other stream of a media
//! file, as probing describes it (Jellyfin `MediaStream` without the
//! values computed for clients: display titles, localized labels, video
//! range).

use crate::media_stream_type::MediaStreamType;

/// One stream of a media file. Integer fields are `i32` like Jellyfin's;
/// fields Jellyfin always fills from a default (an audio stream's level of
/// 0, `is_avc` false) are `Some` here too.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaStream {
    /// Position in the file (ffprobe's stream index).
    pub index: i32,
    pub kind: MediaStreamType,
    pub codec: Option<String>,
    pub codec_tag: Option<String>,
    pub profile: Option<String>,
    pub level: Option<f64>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub comment: Option<String>,
    pub time_base: Option<String>,
    pub codec_time_base: Option<String>,
    pub bit_rate: Option<i32>,
    pub bit_depth: Option<i32>,
    /// A stream from a file of its own (a sidecar subtitle or audio file).
    pub is_external: bool,
    /// The external file.
    pub path: Option<String>,
    pub flags: StreamFlags,
    pub audio: AudioFields,
    pub video: VideoFields,
}

/// The disposition flags clients see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamFlags {
    pub is_default: bool,
    pub is_forced: bool,
    pub is_hearing_impaired: bool,
}

/// Audio properties (empty for other streams).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioFields {
    pub channels: Option<i32>,
    pub sample_rate: Option<i32>,
    /// ffprobe's layout name up to the first `(`: "5.1", not "5.1(side)".
    pub channel_layout: Option<String>,
}

/// Video and picture properties; width and height also for graphical
/// subtitles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoFields {
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub aspect_ratio: Option<String>,
    pub is_anamorphic: Option<bool>,
    pub is_interlaced: bool,
    pub average_frame_rate: Option<f32>,
    pub real_frame_rate: Option<f32>,
    pub pixel_format: Option<String>,
    pub ref_frames: Option<i32>,
    pub is_avc: Option<bool>,
    pub nal_length_size: Option<String>,
    pub color_range: Option<String>,
    pub color_space: Option<String>,
    pub color_transfer: Option<String>,
    pub color_primaries: Option<String>,
    pub rotation: Option<i32>,
    pub dolby_vision: Option<DolbyVisionConfig>,
    pub hdr10_plus_present: Option<bool>,
}

/// A Dolby Vision configuration record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DolbyVisionConfig {
    pub version_major: i32,
    pub version_minor: i32,
    pub profile: i32,
    pub level: i32,
    pub rpu_present: i32,
    pub el_present: i32,
    pub bl_present: i32,
    pub bl_signal_compatibility_id: i32,
}

impl MediaStream {
    /// `IsTextFormat`: everything but PGS, DVD and DVB pictures (`sup`,
    /// `sub`). No format counts as text. (Jellyfin also lets any name
    /// with `microdvd` through; none of the picture names contains it.)
    #[must_use]
    pub fn is_text_format(format: Option<&str>) -> bool {
        let codec = format.unwrap_or_default().to_ascii_lowercase();
        !(codec.contains("pgs")
            || codec.contains("dvdsub")
            || codec.contains("dvbsub")
            || codec == "sup"
            || codec == "sub")
    }

    /// `IsTextSubtitleStream`: a subtitle stream of a known (or
    /// external) text format.
    #[must_use]
    pub fn is_text_subtitle(&self) -> bool {
        let known =
            self.is_external || self.codec.as_deref().is_some_and(|codec| !codec.is_empty());
        self.kind == MediaStreamType::Subtitle
            && known
            && Self::is_text_format(self.codec.as_deref())
    }

    /// A stream of `kind` at `index` with every other field empty.
    #[must_use]
    pub fn new(index: i32, kind: MediaStreamType) -> Self {
        Self {
            index,
            kind,
            codec: None,
            codec_tag: None,
            profile: None,
            level: None,
            language: None,
            title: None,
            comment: None,
            time_base: None,
            codec_time_base: None,
            bit_rate: None,
            bit_depth: None,
            is_external: false,
            path: None,
            flags: StreamFlags::default(),
            audio: AudioFields::default(),
            video: VideoFields::default(),
        }
    }
}
