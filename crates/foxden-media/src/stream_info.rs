//! `StreamInfo`: a playback decision, what [`crate::stream_builder`]
//! returns (Jellyfin's `StreamInfo` without its URL building).

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::VideoType;
use foxden_core::dotnet_text;

use crate::device_profile::EncodingContext;
use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::device_profile::TranscodeSeekInfo;
use crate::media_source::MediaSource;
use crate::play_method::PlayMethod;
use crate::transcode_reasons::TranscodeReasons;

/// How the server delivers a source it does not play directly: Jellyfin
/// writes these onto the media source (`TranscodingContainer`,
/// `TranscodingSubProtocol`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceTranscoding {
    pub container: Option<String>,
    pub sub_protocol: StreamProtocol,
}

/// The decision for one media source.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's stream info has these switches"
)]
pub struct StreamInfo<'source> {
    pub item_id: Option<ItemId>,
    pub play_method: PlayMethod,
    pub context: EncodingContext,
    pub media_type: ProfileType,
    pub container: Option<String>,
    pub sub_protocol: StreamProtocol,
    pub start_position_ticks: i64,
    pub segment_length: Option<i32>,
    pub min_segments: Option<i32>,
    pub break_on_non_key_frames: bool,
    pub require_avc: bool,
    pub require_non_anamorphic: bool,
    pub copy_timestamps: bool,
    pub enable_mpegts_m2ts_mode: bool,
    pub enable_subtitles_in_manifest: bool,
    pub audio_codecs: Vec<String>,
    pub video_codecs: Vec<String>,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
    pub transcoding_max_audio_channels: Option<i32>,
    pub global_max_audio_channels: Option<i32>,
    pub audio_bitrate: Option<i32>,
    pub audio_sample_rate: Option<i32>,
    pub video_bitrate: Option<i32>,
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
    pub max_framerate: Option<f32>,
    pub device_profile_id: Option<String>,
    pub device_id: Option<String>,
    pub run_time_ticks: Option<i64>,
    pub transcode_seek_info: TranscodeSeekInfo,
    pub estimate_content_length: bool,
    pub media_source: &'source MediaSource,
    /// What Jellyfin would have written onto the source; `None` when the
    /// decision left it alone.
    pub source_transcoding: Option<SourceTranscoding>,
    /// The source's container as one name, which Jellyfin writes back
    /// onto video sources.
    pub source_container: Option<String>,
    /// The channel count Jellyfin writes onto the target audio stream
    /// when it is above the transcoding limit.
    pub capped_source_channels: Option<i32>,
    pub subtitle_codecs: Vec<String>,
    pub subtitle_delivery_method: SubtitleDeliveryMethod,
    pub subtitle_format: Option<String>,
    pub play_session_id: Option<String>,
    pub transcode_reasons: TranscodeReasons,
    pub enable_audio_vbr_encoding: bool,
    pub always_burn_in_subtitle_when_transcoding: bool,
    /// Codec options (`h264-level`, `audiochannels`), in the order they
    /// were first set; names compare ignoring ASCII case.
    stream_options: Vec<(String, String)>,
}

impl<'source> StreamInfo<'source> {
    /// A transcode decision for `media_source` with nothing else set.
    #[must_use]
    pub fn new(media_source: &'source MediaSource, media_type: ProfileType) -> Self {
        Self {
            item_id: None,
            play_method: PlayMethod::Transcode,
            context: EncodingContext::Streaming,
            media_type,
            container: None,
            sub_protocol: StreamProtocol::Http,
            start_position_ticks: 0,
            segment_length: None,
            min_segments: None,
            break_on_non_key_frames: false,
            require_avc: false,
            require_non_anamorphic: false,
            copy_timestamps: false,
            enable_mpegts_m2ts_mode: false,
            enable_subtitles_in_manifest: false,
            audio_codecs: Vec::new(),
            video_codecs: Vec::new(),
            audio_stream_index: None,
            subtitle_stream_index: None,
            transcoding_max_audio_channels: None,
            global_max_audio_channels: None,
            audio_bitrate: None,
            audio_sample_rate: None,
            video_bitrate: None,
            max_width: None,
            max_height: None,
            max_framerate: None,
            device_profile_id: None,
            device_id: None,
            run_time_ticks: media_source.run_time_ticks,
            transcode_seek_info: TranscodeSeekInfo::Auto,
            estimate_content_length: false,
            media_source,
            source_transcoding: None,
            source_container: None,
            capped_source_channels: None,
            subtitle_codecs: Vec::new(),
            subtitle_delivery_method: SubtitleDeliveryMethod::Encode,
            subtitle_format: None,
            play_session_id: None,
            transcode_reasons: TranscodeReasons::NONE,
            enable_audio_vbr_encoding: false,
            always_burn_in_subtitle_when_transcoding: false,
            stream_options: Vec::new(),
        }
    }

    /// `IsDirectStream`: played or streamed as it is (never for DVD and
    /// Blu-ray folders).
    #[must_use]
    pub fn is_direct_stream(&self) -> bool {
        !matches!(
            self.media_source.video_type,
            Some(VideoType::Dvd | VideoType::BluRay)
        ) && matches!(
            self.play_method,
            PlayMethod::DirectStream | PlayMethod::DirectPlay
        )
    }

    /// `TargetAudioStream`: the selected (or default) audio stream.
    #[must_use]
    pub fn target_audio_stream(&self) -> Option<&'source MediaStream> {
        self.media_source
            .default_audio_stream(self.audio_stream_index)
    }

    /// `TargetVideoStream`: the source's video stream.
    #[must_use]
    pub fn target_video_stream(&self) -> Option<&'source MediaStream> {
        self.media_source.video_stream()
    }

    /// `TargetVideoCodec`: as [`Self::target_audio_codec`] for video.
    #[must_use]
    pub fn target_video_codec(&self) -> Vec<String> {
        let input = self
            .target_video_stream()
            .and_then(|stream| stream.codec.as_deref());
        self.target_codec(input, &self.video_codecs)
    }

    /// `TargetAudioCodec`: the input codec when it is copied (or among
    /// the allowed codecs), else the allowed codecs.
    #[must_use]
    pub fn target_audio_codec(&self) -> Vec<String> {
        let input = self
            .target_audio_stream()
            .and_then(|stream| stream.codec.as_deref());
        self.target_codec(input, &self.audio_codecs)
    }

    fn target_codec(&self, input: Option<&str>, allowed: &[String]) -> Vec<String> {
        let single = |codec: &str| {
            if codec.is_empty() {
                Vec::new()
            } else {
                vec![codec.to_owned()]
            }
        };
        if self.is_direct_stream() {
            return single(input.unwrap_or_default());
        }
        let listed = allowed
            .iter()
            .find(|codec| input.is_some_and(|input| codec.eq_ignore_ascii_case(input)));
        match listed {
            Some(codec) => single(codec),
            None => allowed.to_vec(),
        }
    }

    /// The codec options in the order they were first set.
    #[must_use]
    pub fn stream_options(&self) -> &[(String, String)] {
        &self.stream_options
    }

    /// `SetOption(qualifier, name, value)`: `qualifier-name`, or `name`
    /// without a qualifier.
    pub fn set_option(&mut self, qualifier: Option<&str>, name: &str, value: String) {
        let key = match qualifier.filter(|qualifier| !qualifier.is_empty()) {
            Some(qualifier) => format!("{qualifier}-{name}"),
            None => name.to_owned(),
        };
        let existing = self
            .stream_options
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(&key));
        match existing {
            Some((_, existing_value)) => *existing_value = value,
            None => self.stream_options.push((key, value)),
        }
    }

    /// `GetOption(qualifier, name)`: `qualifier-name` when set and not
    /// empty, else `name`. A missing qualifier looks up `-name` first, as
    /// Jellyfin does.
    #[must_use]
    pub fn option(&self, qualifier: Option<&str>, name: &str) -> Option<&str> {
        let qualified = format!("{}-{name}", qualifier.unwrap_or_default());
        self.lookup(&qualified)
            .filter(|value| !value.is_empty())
            .or_else(|| self.lookup(name))
    }

    fn lookup(&self, key: &str) -> Option<&str> {
        self.stream_options
            .iter()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
    }

    /// `GetTargetVideoBitDepth`.
    #[must_use]
    pub fn target_video_bit_depth(&self, codec: Option<&str>) -> Option<i32> {
        self.option(codec, "videobitdepth")
            .and_then(dotnet_text::parse_int)
    }

    /// `GetTargetAudioBitDepth`.
    #[must_use]
    pub fn target_audio_bit_depth(&self, codec: Option<&str>) -> Option<i32> {
        self.option(codec, "audiobitdepth")
            .and_then(dotnet_text::parse_int)
    }

    /// `GetTargetVideoLevel`.
    #[must_use]
    pub fn target_video_level(&self, codec: Option<&str>) -> Option<f64> {
        self.option(codec, "level")
            .and_then(dotnet_text::parse_double)
    }

    /// `GetTargetRefFrames`.
    #[must_use]
    pub fn target_ref_frames(&self, codec: Option<&str>) -> Option<i32> {
        self.option(codec, "maxrefframes")
            .and_then(dotnet_text::parse_int)
    }

    /// `GetTargetAudioChannels`: the codec's channel option capped by the
    /// global or transcoding limit, or that limit.
    #[must_use]
    pub fn target_audio_channels(&self, codec: Option<&str>) -> Option<i32> {
        let limit = self
            .global_max_audio_channels
            .or(self.transcoding_max_audio_channels);
        match self
            .option(codec, "audiochannels")
            .filter(|value| !value.is_empty())
            .map(dotnet_text::parse_int)
        {
            Some(Some(channels)) => Some(limit.map_or(channels, |limit| channels.min(limit))),
            _ => limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StreamInfo;
    use crate::device_profile::ProfileType;
    use crate::media_source::MediaSource;

    #[test]
    fn options() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        info.set_option(Some("h264"), "level", "41".to_owned());
        info.set_option(None, "level", "51".to_owned());
        info.set_option(Some("H264"), "Level", "40".to_owned());
        assert_eq!(info.stream_options().len(), 2, "names ignore case");
        assert_eq!(info.option(Some("h264"), "level"), Some("40"));
        assert_eq!(info.option(Some("hevc"), "level"), Some("51"));
        assert_eq!(info.target_video_level(Some("hevc")), Some(51.0));
        info.set_option(Some("vp9"), "level", String::new());
        assert_eq!(
            info.option(Some("vp9"), "level"),
            Some("51"),
            "empty falls back"
        );
        info.set_option(Some(""), "maxrefframes", "4".to_owned());
        assert_eq!(info.target_ref_frames(None), Some(4));
        assert_eq!(info.target_video_bit_depth(None), None);
    }

    #[test]
    fn audio_channels() {
        let source = MediaSource::new("a".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Audio);
        assert_eq!(info.target_audio_channels(Some("aac")), None);
        info.transcoding_max_audio_channels = Some(6);
        assert_eq!(info.target_audio_channels(Some("aac")), Some(6));
        info.set_option(Some("aac"), "audiochannels", "8".to_owned());
        assert_eq!(info.target_audio_channels(Some("aac")), Some(6));
        info.global_max_audio_channels = Some(2);
        assert_eq!(info.target_audio_channels(Some("aac")), Some(2));
        info.set_option(Some("aac"), "audiochannels", "x".to_owned());
        assert_eq!(info.target_audio_channels(Some("aac")), Some(2));
        info.global_max_audio_channels = None;
        info.transcoding_max_audio_channels = None;
        info.set_option(Some("aac"), "audiochannels", "1".to_owned());
        assert_eq!(info.target_audio_channels(Some("aac")), Some(1));
    }
}
