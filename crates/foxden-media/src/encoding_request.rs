//! `EncodingRequest`: what a streaming request asks of an encoding job
//! (`BaseEncodingJobOptions`, `StreamingRequestDto`, `VideoRequestDto`,
//! `HlsVideoRequestDto`), and the per-codec values it carries in its
//! stream options (`h264-profile=high`, `audiochannels=2`; the
//! `EncodingJobInfo.GetRequested*` getters).

use std::collections::BTreeMap;

use foxden_core::ItemId;
use uuid::Uuid;

use crate::device_profile::EncodingContext;
use crate::device_profile::SubtitleDeliveryMethod;

/// List separators in requested values (`EncodingJobInfo._separators`).
const SEPARATORS: [char; 2] = ['|', ','];

/// A streaming request's encoding options, as the controllers fill
/// them (defaults applied).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's request has these switches"
)]
pub struct EncodingRequest {
    pub item_id: ItemId,
    pub media_source_id: Option<String>,
    pub device_id: Option<String>,
    /// The user the stream is for (`None` for API keys): their concurrent
    /// streams are capped.
    pub user_id: Option<Uuid>,
    pub container: Option<String>,
    /// The requested audio codecs, comma separated.
    pub audio_codec: Option<String>,
    pub enable_auto_stream_copy: bool,
    pub allow_video_stream_copy: bool,
    pub allow_audio_stream_copy: bool,
    pub break_on_non_key_frames: bool,
    pub audio_sample_rate: Option<i32>,
    pub max_audio_bit_depth: Option<i32>,
    pub audio_bit_rate: Option<i32>,
    pub audio_channels: Option<i32>,
    pub max_audio_channels: Option<i32>,
    pub is_static: bool,
    pub profile: Option<String>,
    pub video_range_type: Option<String>,
    pub level: Option<String>,
    pub codec_tag: Option<String>,
    pub framerate: Option<f32>,
    pub max_framerate: Option<f32>,
    pub copy_timestamps: bool,
    pub start_time_ticks: Option<i64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
    pub video_bit_rate: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
    pub subtitle_method: SubtitleDeliveryMethod,
    pub max_ref_frames: Option<i32>,
    pub max_video_bit_depth: Option<i32>,
    pub require_avc: bool,
    pub deinterlace: bool,
    pub require_non_anamorphic: bool,
    pub transcoding_max_audio_channels: Option<i32>,
    pub cpu_core_limit: Option<i32>,
    pub live_stream_id: Option<String>,
    pub enable_mpegts_m2ts_mode: bool,
    /// The requested video codecs, comma separated.
    pub video_codec: Option<String>,
    pub subtitle_codec: Option<String>,
    pub transcode_reasons: Option<String>,
    pub audio_stream_index: Option<i32>,
    pub video_stream_index: Option<i32>,
    pub context: EncodingContext,
    /// Stream options by lower-cased name (lookups ignore case).
    pub stream_options: BTreeMap<String, String>,
    pub enable_audio_vbr_encoding: bool,
    pub always_burn_in_subtitle_when_transcoding: bool,
    /// `StreamingRequestDto`.
    pub params: Option<String>,
    pub play_session_id: Option<String>,
    pub tag: Option<String>,
    pub segment_container: Option<String>,
    pub segment_length: Option<i32>,
    pub min_segments: Option<i32>,
    pub current_runtime_ticks: i64,
    pub actual_segment_length_ticks: i64,
    /// `VideoRequestDto`.
    pub enable_subtitles_in_manifest: bool,
    pub enable_trickplay: bool,
    /// `HlsVideoRequestDto`.
    pub enable_adaptive_bitrate_streaming: bool,
}

impl EncodingRequest {
    /// A request for `item_id` with the controllers' defaults.
    #[must_use]
    pub fn new(item_id: ItemId) -> Self {
        Self {
            item_id,
            media_source_id: None,
            device_id: None,
            user_id: None,
            container: None,
            audio_codec: None,
            enable_auto_stream_copy: true,
            allow_video_stream_copy: true,
            allow_audio_stream_copy: true,
            break_on_non_key_frames: false,
            audio_sample_rate: None,
            max_audio_bit_depth: None,
            audio_bit_rate: None,
            audio_channels: None,
            max_audio_channels: None,
            is_static: false,
            profile: None,
            video_range_type: None,
            level: None,
            codec_tag: None,
            framerate: None,
            max_framerate: None,
            copy_timestamps: false,
            start_time_ticks: None,
            width: None,
            height: None,
            max_width: None,
            max_height: None,
            video_bit_rate: None,
            subtitle_stream_index: None,
            subtitle_method: SubtitleDeliveryMethod::External,
            max_ref_frames: None,
            max_video_bit_depth: None,
            require_avc: false,
            deinterlace: false,
            require_non_anamorphic: false,
            transcoding_max_audio_channels: None,
            cpu_core_limit: None,
            live_stream_id: None,
            enable_mpegts_m2ts_mode: false,
            video_codec: None,
            subtitle_codec: None,
            transcode_reasons: None,
            audio_stream_index: None,
            video_stream_index: None,
            context: EncodingContext::Streaming,
            stream_options: BTreeMap::new(),
            enable_audio_vbr_encoding: true,
            always_burn_in_subtitle_when_transcoding: false,
            params: None,
            play_session_id: None,
            tag: None,
            segment_container: None,
            segment_length: None,
            min_segments: None,
            current_runtime_ticks: 0,
            actual_segment_length_ticks: 0,
            enable_subtitles_in_manifest: false,
            enable_trickplay: true,
            enable_adaptive_bitrate_streaming: false,
        }
    }

    /// `GetOption(name)`.
    #[must_use]
    pub fn option(&self, name: &str) -> Option<&str> {
        self.stream_options
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// `GetOption(qualifier, name)`: `{qualifier}-{name}`, else `name`.
    #[must_use]
    pub fn codec_option(&self, codec: &str, name: &str) -> Option<&str> {
        self.option(&format!("{codec}-{name}"))
            .filter(|value| !value.is_empty())
            .or_else(|| self.option(name))
            .filter(|value| !value.is_empty())
    }

    /// `GetRequestedProfiles`.
    #[must_use]
    pub fn requested_profiles(&self, codec: &str) -> Vec<String> {
        self.requested_list(self.profile.as_deref(), codec, "profile")
    }

    /// `GetRequestedRangeTypes`.
    #[must_use]
    pub fn requested_range_types(&self, codec: &str) -> Vec<String> {
        self.requested_list(self.video_range_type.as_deref(), codec, "rangetype")
    }

    /// `GetRequestedLevel`.
    #[must_use]
    pub fn requested_level(&self, codec: &str) -> Option<String> {
        if let Some(level) = self.level.as_deref().filter(|level| !level.is_empty()) {
            return Some(level.to_owned());
        }
        if codec.is_empty() {
            return None;
        }
        self.codec_option(codec, "level").map(str::to_owned)
    }

    /// `GetRequestedMaxRefFrames`.
    #[must_use]
    pub fn requested_max_ref_frames(&self, codec: &str) -> Option<i32> {
        self.max_ref_frames
            .or_else(|| self.codec_number(codec, "maxrefframes"))
    }

    /// `GetRequestedVideoBitDepth`.
    #[must_use]
    pub fn requested_video_bit_depth(&self, codec: &str) -> Option<i32> {
        self.max_video_bit_depth
            .or_else(|| self.codec_number(codec, "videobitdepth"))
    }

    /// `GetRequestedAudioBitDepth`.
    #[must_use]
    pub fn requested_audio_bit_depth(&self, codec: &str) -> Option<i32> {
        self.max_audio_bit_depth
            .or_else(|| self.codec_number(codec, "audiobitdepth"))
    }

    /// `GetRequestedAudioChannels`: the codec option first, then the
    /// request's limits.
    #[must_use]
    pub fn requested_audio_channels(&self, codec: &str) -> Option<i32> {
        self.codec_number(codec, "audiochannels")
            .or(self.max_audio_channels)
            .or(self.audio_channels)
            .or(self.transcoding_max_audio_channels)
    }

    /// `DeInterlace` for an interlaced source: the request's switch or
    /// the codec's `deinterlace` option.
    #[must_use]
    pub fn wants_deinterlace(&self, codec: &str) -> bool {
        self.deinterlace
            || (!codec.is_empty()
                && self
                    .codec_option(codec, "deinterlace")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true")))
    }

    fn requested_list(&self, direct: Option<&str>, codec: &str, name: &str) -> Vec<String> {
        let value = match direct.filter(|value| !value.is_empty()) {
            Some(value) => Some(value),
            None if !codec.is_empty() => self.codec_option(codec, name),
            None => None,
        };
        value.map_or_else(Vec::new, split_list)
    }

    fn codec_number(&self, codec: &str, name: &str) -> Option<i32> {
        if codec.is_empty() {
            return None;
        }
        self.codec_option(codec, name)?.trim().parse().ok()
    }
}

/// The most ticks a query's time may name: 100 years, far past any
/// media, so sums of a few never overflow.
const MAX_QUERY_TICKS: i64 = 100 * 365 * 24 * 3600 * 10_000_000;

/// A time in ticks from a client's query, within 0 and 100 years: below
/// zero means the start, as Jellyfin reads it.
#[must_use]
pub fn query_ticks(value: i64) -> i64 {
    value.clamp(0, MAX_QUERY_TICKS)
}

/// The codec list `value` with `codec` moved to the front.
#[must_use]
pub fn with_first(value: &str, codec: &str) -> String {
    let mut codecs = split_list(value);
    codecs.retain(|entry| !entry.eq_ignore_ascii_case(codec));
    codecs.insert(0, codec.to_owned());
    codecs.join(",")
}

/// A `|`- or `,`-separated list without empty entries.
#[must_use]
pub fn split_list(value: &str) -> Vec<String> {
    value
        .split(SEPARATORS)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;

    use super::EncodingRequest;

    fn request() -> EncodingRequest {
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        for (name, value) in [
            ("h264-profile", "high|main"),
            ("level", "41"),
            ("hevc-audiochannels", "6"),
        ] {
            request
                .stream_options
                .insert(name.to_owned(), value.to_owned());
        }
        request
    }

    #[test]
    fn codec_options_then_general_ones() {
        let request = request();
        assert_eq!(request.requested_profiles("h264"), ["high", "main"]);
        assert!(
            request.requested_profiles("hevc").is_empty(),
            "no hevc profile option"
        );
        assert_eq!(
            request.requested_level("hevc").as_deref(),
            Some("41"),
            "the general option"
        );
        assert_eq!(request.requested_audio_channels("hevc"), Some(6));
        assert_eq!(
            request.option("H264-PROFILE"),
            Some("high|main"),
            "names ignore case"
        );
    }

    #[test]
    fn request_values_win_over_options() {
        let mut request = request();
        request.profile = Some("main10".to_owned());
        request.max_audio_channels = Some(2);
        assert_eq!(request.requested_profiles("h264"), ["main10"]);
        assert_eq!(request.requested_audio_channels("h264"), Some(2));
        assert_eq!(
            request.requested_audio_channels("hevc"),
            Some(6),
            "the codec option first"
        );
    }
}
