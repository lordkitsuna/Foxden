//! `ProbeResult`: what a probe found, in the shape of ffprobe's JSON
//! (`-show_streams -show_chapters -show_format`), which is what Jellyfin's
//! `ProbeResultNormalizer` reads (`InternalMediaInfoResult`). Native probes
//! fill it; the ffprobe fallback deserializes into it; the normalizer
//! (P5.5) reads only this type.
//!
//! Values ffprobe prints as strings stay strings here (durations with six
//! decimals, bit rates, sample rates), so both sources compare exactly.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde::Serialize;

/// The whole probe.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbeResult {
    #[serde(default)]
    pub streams: Vec<StreamInfo>,
    #[serde(default)]
    pub chapters: Vec<ChapterInfo>,
    #[serde(default)]
    pub format: FormatInfo,
}

/// ffprobe's `format` object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FormatInfo {
    #[serde(default)]
    pub nb_streams: usize,
    #[serde(default)]
    pub nb_programs: usize,
    /// ffmpeg 7.1 and later.
    #[serde(default)]
    pub nb_stream_groups: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_long_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, String>,
}

/// One entry of ffprobe's stream `side_data_list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideData {
    pub side_data_type: String,
    /// "Display Matrix": the matrix as ffprobe prints it, and the rotation
    /// in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displaymatrix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<i64>,
    /// "Frame Cropping": pixels cropped from each edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_top: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_bottom: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_left: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_right: Option<u32>,
}

/// ffprobe's per-stream object (the fields Jellyfin reads, and the ones
/// that identify a stream).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_long_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// `video`, `audio`, `subtitle`, `data` or `attachment`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_tag_string: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_range: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_space: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_transfer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_primaries: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<u32>,
    /// H.264 decoder options (strings in ffprobe's output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_avc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nal_length_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_layout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r_frame_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_frame_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_pts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits_per_raw_sample: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nb_frames: Option<String>,
    #[serde(default)]
    pub disposition: Disposition,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_data_list: Vec<SideData>,
}

/// ffprobe's `disposition` flags (0 or 1), all that ffmpeg 7.1 prints.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disposition {
    #[serde(default)]
    pub default: u8,
    #[serde(default)]
    pub dub: u8,
    #[serde(default)]
    pub original: u8,
    #[serde(default)]
    pub comment: u8,
    #[serde(default)]
    pub lyrics: u8,
    #[serde(default)]
    pub karaoke: u8,
    #[serde(default)]
    pub forced: u8,
    #[serde(default)]
    pub hearing_impaired: u8,
    #[serde(default)]
    pub visual_impaired: u8,
    #[serde(default)]
    pub clean_effects: u8,
    #[serde(default)]
    pub attached_pic: u8,
    #[serde(default)]
    pub timed_thumbnails: u8,
    #[serde(default)]
    pub non_diegetic: u8,
    #[serde(default)]
    pub captions: u8,
    #[serde(default)]
    pub descriptions: u8,
    #[serde(default)]
    pub metadata: u8,
    #[serde(default)]
    pub dependent: u8,
    #[serde(default)]
    pub still_image: u8,
    #[serde(default)]
    pub multilayer: u8,
}

/// ffprobe's chapter object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChapterInfo {
    pub id: i64,
    pub time_base: String,
    pub start: i64,
    pub start_time: String,
    pub end: i64,
    pub end_time: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, String>,
}

/// ffprobe's `%f` for a time: six decimals.
#[must_use]
pub fn seconds_text(ticks: i64, numerator: i64, denominator: i64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "ffprobe prints a double too")]
    let seconds = ticks as f64 * numerator as f64 / denominator as f64;
    format!("{seconds:.6}")
}

/// A UTC time from microseconds since 1970 as ffmpeg's
/// `avpriv_dict_set_timestamp` writes it (`2026-11-20T13:57:00.000000Z`).
#[must_use]
pub fn timestamp_text(unix_micros: i64) -> String {
    let seconds = unix_micros.div_euclid(1_000_000);
    let micros = unix_micros.rem_euclid(1_000_000);
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// Sets a stream's start and duration as ffprobe prints them.
pub fn set_timing(info: &mut StreamInfo, timing: &crate::format_timing::StreamTiming) {
    let (num, den) = (timing.time_base.num, timing.time_base.den);
    info.start_pts = timing.start;
    info.start_time = timing.start.map(|start| seconds_text(start, num, den));
    info.duration_ts = timing.duration;
    info.duration = timing
        .duration
        .map(|duration| seconds_text(duration, num, den));
}
