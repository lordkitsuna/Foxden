//! `EncodingQuery`: a streaming request's query string read into a
//! `foxden_media::EncodingRequest`, as the `DynamicHlsController` actions bind
//! it, then `StreamingHelpers.ParseParams` (the legacy `Params` value)
//! and `ParseStreamOptions` (every lower-case key) amend it.

use core::str::FromStr;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use foxden_core::ItemId;
use foxden_media::EncodingRequest;
use foxden_media::device_profile::EncodingContext;
use foxden_media::device_profile::SubtitleDeliveryMethod;
use foxden_media::encoding_request;

use crate::ApiError;
use crate::QueryParams;
use crate::playback::legacy_params;
use crate::playback::legacy_params::RequestKind;
use crate::playback::stream_request;

/// Reads parameters, collecting every validation error as MVC does.
struct EncodingQuery<'query> {
    params: &'query QueryParams,
    errors: Vec<(String, Vec<String>)>,
}

/// Which `DynamicHlsController` action binds the query: the parameters
/// differ a little between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HlsAction {
    /// `GetMaster*Playlist`.
    Master,
    /// `GetVariant*Playlist` (`main.m3u8`).
    Variant,
    /// `GetHls*Segment`.
    Segment,
    /// `GetLiveHlsStream`.
    Live,
    /// A progressive `GetVideoStream`/`GetAudioStream` that transcodes.
    Progressive,
}

impl HlsAction {
    /// The query parameters the action marks `[Required]`.
    fn required(self) -> &'static [&'static str] {
        match self {
            Self::Master => &["mediaSourceId"],
            Self::Segment => &["runtimeTicks", "actualSegmentLengthTicks"],
            Self::Variant | Self::Live | Self::Progressive => &[],
        }
    }
}

/// The query of an HLS request of `kind` to `action`.
///
/// # Errors
/// A value that does not parse or match its pattern, or a required one
/// missing (400); a legacy `Params` number that does not parse (Jellyfin's
/// `FormatException`, 500).
pub fn read(
    item_id: ItemId,
    params: &QueryParams,
    kind: RequestKind,
    action: HlsAction,
) -> Result<EncodingRequest, ApiError> {
    let mut query = EncodingQuery {
        params,
        errors: Vec::new(),
    };
    let mut request = EncodingRequest::new(item_id);
    query.read_strings(&mut request);
    query.read_numbers(&mut request);
    query.read_switches(&mut request);
    query.read_action(&mut request, kind, action);
    for name in action.required() {
        if let Err(ApiError::Validation(mut errors)) = params.required(name) {
            query.errors.append(&mut errors);
        }
    }
    if !query.errors.is_empty() {
        return Err(ApiError::Validation(query.errors));
    }
    if let Some(legacy) = request
        .params
        .clone()
        .filter(|value| !value.trim().is_empty())
    {
        legacy_params::apply(&mut request, &legacy, kind)?;
    }
    request.stream_options = stream_options(params);
    Ok(request)
}

impl EncodingQuery<'_> {
    fn text(&self, name: &str) -> Option<String> {
        self.params.get(name).map(str::to_owned)
    }

    /// A string parameter under `[RegularExpression]`.
    fn checked(
        &mut self,
        name: &str,
        check: fn(&str, Option<&str>) -> Result<(), ApiError>,
    ) -> Option<String> {
        let value = self.params.get(name);
        if let Err(ApiError::Validation(mut errors)) = check(name, value) {
            self.errors.append(&mut errors);
            return None;
        }
        value.map(str::to_owned)
    }

    fn number<T: FromStr>(&mut self, name: &str) -> Option<T> {
        match self.params.optional::<T>(name) {
            Ok(value) => value,
            Err(error) => {
                let message = error.to_string();
                self.errors.push((error.name, vec![message]));
                None
            }
        }
    }

    fn switch(&mut self, name: &str, default: bool) -> bool {
        match self.params.optional_bool(name) {
            Ok(value) => value.unwrap_or(default),
            Err(error) => {
                let message = error.to_string();
                self.errors.push((error.name, vec![message]));
                default
            }
        }
    }

    fn read_strings(&mut self, request: &mut EncodingRequest) {
        request.params = self.text("params");
        request.tag = self.text("tag");
        request.play_session_id = self.text("playSessionId");
        request.segment_container =
            self.checked("segmentContainer", stream_request::check_container);
        request.media_source_id = self.text("mediaSourceId");
        request.device_id = self.text("deviceId");
        request.audio_codec = self.checked("audioCodec", stream_request::check_container);
        request.profile = self.text("profile");
        request.level = self.checked("level", check_level);
        request.live_stream_id = self.text("liveStreamId");
        request.video_codec = self.checked("videoCodec", stream_request::check_container);
        request.subtitle_codec = self.checked("subtitleCodec", stream_request::check_container);
        request.transcode_reasons = self.text("transcodeReasons");
        // Nullable enums: a value that is not a name is no value.
        let named = |name: &str| self.params.get(name).map(str::trim);
        request.subtitle_method = named("subtitleMethod")
            .and_then(SubtitleDeliveryMethod::from_name)
            .unwrap_or(SubtitleDeliveryMethod::External);
        request.context = named("context")
            .and_then(EncodingContext::from_name)
            .unwrap_or(EncodingContext::Streaming);
    }

    fn read_numbers(&mut self, request: &mut EncodingRequest) {
        request.segment_length = self.number("segmentLength");
        request.min_segments = self.number("minSegments");
        request.audio_sample_rate = self.number("audioSampleRate");
        request.max_audio_bit_depth = self.number("maxAudioBitDepth");
        request.audio_bit_rate = self.number("audioBitRate");
        request.audio_channels = self.number("audioChannels");
        request.max_audio_channels = self.number("maxAudioChannels");
        request.framerate = self.number("framerate");
        request.max_framerate = self.number("maxFramerate");
        request.start_time_ticks = self
            .number("startTimeTicks")
            .map(encoding_request::query_ticks);
        request.width = self.number("width");
        request.height = self.number("height");
        request.video_bit_rate = self.number("videoBitRate");
        request.subtitle_stream_index = self.number("subtitleStreamIndex");
        request.max_ref_frames = self.number("maxRefFrames");
        request.max_video_bit_depth = self.number("maxVideoBitDepth");
        request.transcoding_max_audio_channels = self.number("transcodingMaxAudioChannels");
        request.cpu_core_limit = self.number("cpuCoreLimit");
        request.audio_stream_index = self.number("audioStreamIndex");
        request.video_stream_index = self.number("videoStreamIndex");
    }

    /// The parameters only some actions bind.
    fn read_action(&mut self, request: &mut EncodingRequest, kind: RequestKind, action: HlsAction) {
        let is_video = kind == RequestKind::Video;
        if is_video {
            request.max_width = self.number("maxWidth");
            request.max_height = self.number("maxHeight");
            // Every `DynamicHlsController` video action binds it (`live.m3u8`
            // too); `VideosController.GetVideoStream` does not, and its
            // progressive transcodes take it anyway (a client asking for it
            // wants the subtitles burnt in).
            request.always_burn_in_subtitle_when_transcoding =
                self.switch("alwaysBurnInSubtitleWhenTranscoding", false);
        } else if action == HlsAction::Progressive {
            // `AudioController.GetAudioStream` binds no `maxStreamingBitrate`
            // and defaults to the static context.
            if self
                .params
                .get("context")
                .is_none_or(|value| EncodingContext::from_name(value.trim()).is_none())
            {
                request.context = EncodingContext::Static;
            }
        } else if let Some(bitrate) = self.number("maxStreamingBitrate") {
            // The audio HLS actions: `AudioBitRate = audioBitRate ??
            // maxStreamingBitrate`.
            request.audio_bit_rate = request.audio_bit_rate.or(Some(bitrate));
        }
        match action {
            HlsAction::Master => {
                request.enable_adaptive_bitrate_streaming =
                    self.switch("enableAdaptiveBitrateStreaming", false);
                if is_video {
                    request.enable_trickplay = self.switch("enableTrickplay", true);
                }
            }
            HlsAction::Segment => {
                request.current_runtime_ticks =
                    encoding_request::query_ticks(self.number("runtimeTicks").unwrap_or(0));
                request.actual_segment_length_ticks = encoding_request::query_ticks(
                    self.number("actualSegmentLengthTicks").unwrap_or(0),
                );
            }
            HlsAction::Progressive => {
                request.container = self.checked("container", stream_request::check_container);
            }
            HlsAction::Live => {
                request.container = self.checked("container", stream_request::check_container);
                request.enable_subtitles_in_manifest =
                    self.switch("enableSubtitlesInManifest", true);
            }
            HlsAction::Variant => {}
        }
    }

    fn read_switches(&mut self, request: &mut EncodingRequest) {
        request.is_static = self.switch("static", false);
        request.enable_auto_stream_copy = self.switch("enableAutoStreamCopy", true);
        request.allow_video_stream_copy = self.switch("allowVideoStreamCopy", true);
        request.allow_audio_stream_copy = self.switch("allowAudioStreamCopy", true);
        request.break_on_non_key_frames = self.switch("breakOnNonKeyFrames", false);
        request.copy_timestamps = self.switch("copyTimestamps", false);
        request.require_avc = self.switch("requireAvc", false);
        request.deinterlace = self.switch("deInterlace", false);
        request.require_non_anamorphic = self.switch("requireNonAnamorphic", false);
        request.enable_mpegts_m2ts_mode = self.switch("enableMpegtsM2TsMode", false);
        request.enable_audio_vbr_encoding = self.switch("enableAudioVbrEncoding", true);
    }
}

/// `[RegularExpression(EncodingHelper.LevelValidationRegexStr)]`: the
/// whole value matches `-?[0-9]+(?:\.[0-9]+)?`.
fn check_level(name: &str, value: Option<&str>) -> Result<(), ApiError> {
    if value.is_none_or(is_level) {
        return Ok(());
    }
    let message =
        format!(r"The field {name} must match the regular expression '-?[0-9]+(?:\.[0-9]+)?'.");
    Err(ApiError::Validation(vec![(name.to_owned(), vec![message])]))
}

/// `-?[0-9]+(?:\.[0-9]+)?` over all of `value`.
fn is_level(value: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    match unsigned.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(unsigned),
    }
}

/// `ParseStreamOptions`: every key starting with a lower-case letter,
/// its values joined with commas.
fn stream_options(params: &QueryParams) -> BTreeMap<String, String> {
    // The query collection merges keys that differ in case under the
    // first spelling, which decides.
    let mut seen = BTreeSet::new();
    let mut options = BTreeMap::new();
    for key in params.keys() {
        let lower = key.to_lowercase();
        if !seen.insert(lower.clone()) || !key.chars().next().is_some_and(char::is_lowercase) {
            continue;
        }
        if let Some(value) = params.joined(key) {
            options.insert(lower, value);
        }
    }
    options
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_media::EncodingRequest;
    use foxden_media::device_profile::EncodingContext;
    use foxden_media::device_profile::SubtitleDeliveryMethod;
    use uuid::Uuid;

    use super::HlsAction;
    use crate::ApiError;
    use crate::QueryParams;
    use crate::playback::legacy_params::RequestKind;

    fn read_as(
        kind: RequestKind,
        action: HlsAction,
        query: &str,
    ) -> Result<EncodingRequest, ApiError> {
        let id = ItemId::from_uuid(Uuid::from_u128(7));
        super::read(id, &QueryParams::from_query(query), kind, action)
    }

    #[test]
    fn times_stay_within_a_century() {
        let request = read_as(
            RequestKind::Video,
            HlsAction::Segment,
            "startTimeTicks=9223372036854775807&runtimeTicks=-5&actualSegmentLengthTicks=60000000",
        )
        .expect("read");
        assert_eq!(
            request.start_time_ticks,
            Some(100 * 365 * 24 * 3600 * 10_000_000),
            "no sum with it overflows"
        );
        assert_eq!(request.current_runtime_ticks, 0, "below zero is the start");
        assert_eq!(request.actual_segment_length_ticks, 60_000_000);
    }

    fn read(query: &str) -> Result<EncodingRequest, ApiError> {
        let id = ItemId::from_uuid(Uuid::from_u128(7));
        super::read(
            id,
            &QueryParams::from_query(query),
            RequestKind::Video,
            HlsAction::Master,
        )
    }

    #[test]
    fn values_and_defaults() {
        let request = read(
            "MediaSourceId=a&VideoCodec=hevc,h264&maxWidth=1920&framerate=23.976\
             &SubtitleMethod=hls&enableTrickplay=false&context=Static",
        )
        .expect("valid");
        assert_eq!(request.media_source_id.as_deref(), Some("a"));
        assert_eq!(request.video_codec.as_deref(), Some("hevc,h264"));
        assert_eq!(request.max_width, Some(1920));
        assert_eq!(request.framerate, Some(23.976));
        assert_eq!(request.subtitle_method, SubtitleDeliveryMethod::Hls);
        assert!(
            !request.enable_trickplay && request.enable_audio_vbr_encoding,
            "given and default switches: {request:?}"
        );
        assert!(
            request.allow_video_stream_copy && request.enable_auto_stream_copy,
            "copies allowed by default: {request:?}"
        );
        let request = read("MediaSourceId=a&SubtitleMethod=burn").expect("valid");
        assert_eq!(request.subtitle_method, SubtitleDeliveryMethod::External);
    }

    #[test]
    fn errors_are_collected() {
        let Err(ApiError::Validation(errors)) = read("width=x&level=4.&audioCodec=a b") else {
            panic!("invalid");
        };
        let names: Vec<&str> = errors.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["audioCodec", "level", "width", "mediaSourceId"]);
        for (level, valid) in [("-4.1", true), ("51", true), ("4.", false), ("", false)] {
            assert_eq!(super::is_level(level), valid, "{level:?}");
        }
    }

    #[test]
    fn stream_options_take_lower_case_keys() {
        let request =
            read("mediaSourceId=a&MediaSourceId=b&h264-profile=high&H264-level=40&Foo=1&foo=2")
                .expect("valid");
        assert_eq!(request.option("h264-profile"), Some("high"));
        assert_eq!(request.option("mediasourceid"), Some("a,b"));
        assert_eq!(request.option("h264-level"), None, "upper case");
        assert_eq!(request.option("foo"), None, "first spelling decides");
    }

    #[test]
    fn legacy_params_override() {
        let request = read("MediaSourceId=a&Params=;dev;src;true;h264;aac;1;2;3000;128;6;24;1280;720;10;4.1;4;10;high;;ps;;live;;true;Hls;2;true;t;true;srt;true;true;r")
            .expect("valid");
        assert_eq!(request.media_source_id.as_deref(), Some("src"));
        assert_eq!(request.device_id.as_deref(), Some("dev"));
        assert!(request.is_static, "position 3: {request:?}");
        assert_eq!(
            (request.audio_stream_index, request.subtitle_stream_index),
            (Some(1), Some(2))
        );
        assert_eq!(
            (request.max_width, request.max_height),
            (Some(1280), Some(720))
        );
        assert_eq!(request.level.as_deref(), Some("4.1"));
        assert_eq!(request.profile.as_deref(), Some("high"));
        assert_eq!(request.live_stream_id.as_deref(), Some("live"));
        assert_eq!(request.subtitle_method, SubtitleDeliveryMethod::Hls);
        assert!(
            request.enable_subtitles_in_manifest && request.require_avc,
            "positions 27 and 29: {request:?}"
        );
        assert!(
            request.require_non_anamorphic && request.deinterlace,
            "positions 31 and 32: {request:?}"
        );
        assert_eq!(request.subtitle_codec.as_deref(), Some("srt"));
        assert_eq!(request.transcode_reasons.as_deref(), Some("r"));
        let error = read("MediaSourceId=a&Params=;;;;;;x").expect_err("not a number");
        assert!(matches!(error, ApiError::Exception(_)), "{error:?}");
    }

    #[test]
    fn actions_bind_their_own_parameters() {
        let audio = read_as(
            RequestKind::Audio,
            HlsAction::Variant,
            "maxStreamingBitrate=320000&maxWidth=1&Params=;;;;h264;mp3",
        )
        .expect("valid");
        assert_eq!(audio.audio_bit_rate, Some(320_000), "the streaming limit");
        assert_eq!(audio.max_width, None, "audio requests have no size");
        assert_eq!(
            (audio.video_codec.as_deref(), audio.audio_codec.as_deref()),
            (None, Some("mp3")),
            "legacy video values skipped"
        );
        let given = read_as(
            RequestKind::Audio,
            HlsAction::Variant,
            "audioBitRate=128000&maxStreamingBitrate=320000",
        )
        .expect("valid");
        assert_eq!(given.audio_bit_rate, Some(128_000), "the asked rate wins");
        let progressive = read_as(
            RequestKind::Audio,
            HlsAction::Progressive,
            "maxStreamingBitrate=320000&audioCodec=mp3",
        )
        .expect("valid");
        assert_eq!(
            (progressive.audio_bit_rate, progressive.context),
            (None, EncodingContext::Static),
            "GetAudioStream binds no streaming limit and streams statically"
        );
        let streaming = read_as(
            RequestKind::Audio,
            HlsAction::Progressive,
            "context=Streaming",
        )
        .expect("valid");
        assert_eq!(streaming.context, EncodingContext::Streaming, "as asked");
        let video = read_as(RequestKind::Video, HlsAction::Progressive, "").expect("valid");
        assert_eq!(
            video.context,
            EncodingContext::Streaming,
            "GetVideoStream's"
        );
        let live = read_as(RequestKind::Video, HlsAction::Live, "container=ts").expect("valid");
        assert!(live.enable_subtitles_in_manifest, "live defaults to true");
        let burnt = read_as(
            RequestKind::Video,
            HlsAction::Live,
            "alwaysBurnInSubtitleWhenTranscoding=true",
        )
        .expect("valid");
        assert!(
            burnt.always_burn_in_subtitle_when_transcoding,
            "GetLiveHlsStream binds it: {burnt:?}"
        );
        assert_eq!(live.container.as_deref(), Some("ts"));
        let error = read_as(RequestKind::Video, HlsAction::Live, "container=a/b");
        assert!(matches!(error, Err(ApiError::Validation(_))), "{error:?}");
        let segment = read_as(RequestKind::Video, HlsAction::Segment, "runtimeTicks=5");
        assert!(
            matches!(segment, Err(ApiError::Validation(_))),
            "actualSegmentLengthTicks is required: {segment:?}"
        );
        let variant = read_as(
            RequestKind::Video,
            HlsAction::Variant,
            "enableTrickplay=maybe",
        )
        .expect("not bound by main.m3u8");
        assert!(variant.enable_trickplay, "{variant:?}");
    }
}
