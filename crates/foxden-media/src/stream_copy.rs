//! Whether a request's video or audio stream can be copied as it is
//! (`EncodingHelper.CanStreamCopyVideo` and `CanStreamCopyAudio`).

use foxden_core::MediaStream;

use crate::bitstream_options::BitstreamOptions;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::device_profile::VideoRangeType;
use crate::encoding_request::EncodingRequest;
use crate::hdr_metadata_removal::HdrMetadataRemoval;
use crate::video_range;

/// H.264 profiles in `GetVideoProfileScore` order.
const H264_PROFILES: [&str; 8] = [
    "ConstrainedBaseline",
    "Baseline",
    "Extended",
    "Main",
    "High",
    "ProgressiveHigh",
    "ConstrainedHigh",
    "High10",
];
/// HEVC profiles in score order.
const HEVC_PROFILES: [&str; 2] = ["Main", "Main10"];
/// AV1 profiles in score order.
const AV1_PROFILES: [&str; 3] = ["Main", "High", "Professional"];

/// What the video check needs besides the request and the stream.
#[derive(Debug, Clone, Copy)]
pub struct VideoCopyContext<'job> {
    /// The requested video codecs (`SupportedVideoCodecs`).
    pub supported_codecs: &'job [String],
    pub subtitle_method: SubtitleDeliveryMethod,
    /// The media source's container.
    pub input_container: Option<&'job str>,
    /// What the ffmpeg found can remove from a copy.
    pub bitstream_options: BitstreamOptions,
}

/// `GetVideoProfileScore`: the profile's rank, -1 when unknown.
#[must_use]
pub fn video_profile_score(codec: &str, profile: &str) -> i32 {
    let profile = profile.replace(' ', "");
    let table: &[&str] = match codec.to_ascii_lowercase().as_str() {
        "h264" => &H264_PROFILES,
        "hevc" => &HEVC_PROFILES,
        "av1" => &AV1_PROFILES,
        _ => return -1,
    };
    table
        .iter()
        .position(|known| known.eq_ignore_ascii_case(&profile))
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

/// `CanStreamCopyVideo`.
#[must_use]
pub fn can_copy_video(
    request: &EncodingRequest,
    stream: &MediaStream,
    context: VideoCopyContext<'_>,
) -> bool {
    let codec = stream.codec.as_deref().unwrap_or_default();
    let video = &stream.video;
    let burning_subtitles = request
        .subtitle_stream_index
        .is_some_and(|index| index >= 0)
        && context.subtitle_method == SubtitleDeliveryMethod::Encode;
    let refused = !request.allow_video_stream_copy
        || (video.is_interlaced && request.wants_deinterlace(codec))
        || (video.is_anamorphic == Some(true) && request.require_non_anamorphic)
        || burning_subtitles
        || (codec.eq_ignore_ascii_case("h264")
            && video.is_avc == Some(false)
            && request.require_avc)
        || codec.is_empty()
        || (!context.supported_codecs.is_empty()
            && !context
                .supported_codecs
                .iter()
                .any(|known| known.eq_ignore_ascii_case(codec)));
    if refused
        || !profile_fits(request, stream, codec)
        || !range_fits(request, stream, codec, context.bitstream_options)
    {
        return false;
    }
    limits_fit(request, stream, codec)
        && !(context
            .input_container
            .is_some_and(|container| container.eq_ignore_ascii_case("avi"))
            && codec.eq_ignore_ascii_case("h264")
            && video.is_avc != Some(true))
}

/// A requested profile must list the source's, or rank it no higher.
fn profile_fits(request: &EncodingRequest, stream: &MediaStream, codec: &str) -> bool {
    let requested = request.requested_profiles(codec);
    let Some(first) = requested.first() else {
        return true;
    };
    let Some(profile) = stream
        .profile
        .as_deref()
        .filter(|profile| !profile.is_empty())
    else {
        return true;
    };
    let stripped = profile.replace(' ', "");
    if requested
        .iter()
        .any(|known| known.eq_ignore_ascii_case(&stripped))
    {
        return true;
    }
    let current = video_profile_score(codec, profile);
    current != -1 && current <= video_profile_score(codec, first)
}

/// The requested range types must take the source's.
fn range_fits(
    request: &EncodingRequest,
    stream: &MediaStream,
    codec: &str,
    bitstream_options: BitstreamOptions,
) -> bool {
    let requested = request.requested_range_types(codec);
    if requested.is_empty() {
        return true;
    }
    let (_, range_type) = video_range::video_color_range(stream);
    if range_type == VideoRangeType::Unknown {
        return false;
    }
    let has = |kind: VideoRangeType| {
        requested
            .iter()
            .any(|known| known.eq_ignore_ascii_case(kind.as_str()))
    };
    let (hdr10, hlg, sdr, dovi) = (
        has(VideoRangeType::Hdr10),
        has(VideoRangeType::Hlg),
        has(VideoRangeType::Sdr),
        has(VideoRangeType::Dovi),
    );
    if (requested.len() == 1 && sdr && range_type != VideoRangeType::Sdr)
        || (!dovi && range_type == VideoRangeType::Dovi)
    {
        return false;
    }
    let compatible = (hdr10 && range_type == VideoRangeType::DoviWithHdr10)
        || (hlg && range_type == VideoRangeType::DoviWithHlg)
        || (sdr && range_type == VideoRangeType::DoviWithSdr)
        || (hdr10 && range_type == VideoRangeType::Hdr10Plus);
    if has(range_type) || compatible {
        return true;
    }
    if matches!(
        range_type,
        VideoRangeType::Hdr10Plus | VideoRangeType::Hdr10 | VideoRangeType::Hlg
    ) {
        return false;
    }
    // The rest may need dynamic metadata removed, which only ffmpeg does
    // (and the native remuxer declines).
    HdrMetadataRemoval::plan(request, stream).possible(stream, bitstream_options)
}

/// Size, frame rate, bit rate, bit depth, reference frames and level
/// within the request's limits.
fn limits_fit(request: &EncodingRequest, stream: &MediaStream, codec: &str) -> bool {
    let video = &stream.video;
    let within = |limit: Option<i32>, value: Option<i32>| {
        limit.is_none_or(|limit| value.is_some_and(|value| value <= limit))
    };
    if !within(request.max_width, video.width) || !within(request.max_height, video.height) {
        return false;
    }
    if let Some(requested) = request.max_framerate.or(request.framerate) {
        let rate = video_range::reference_frame_rate(stream);
        if rate.is_none_or(|rate| rate > requested + 0.05) {
            return false;
        }
    }
    if let Some(limit) = request.video_bit_rate
        && stream.bit_rate.is_none_or(|rate| rate > limit)
        && (request
            .live_stream_id
            .as_deref()
            .is_none_or(|id| id.trim().is_empty())
            || stream.bit_rate.is_some())
    {
        return false;
    }
    let above = |limit: Option<i32>, value: Option<i32>| matches!((limit, value), (Some(limit), Some(value)) if value > limit);
    if above(request.requested_video_bit_depth(codec), stream.bit_depth)
        || above(request.requested_max_ref_frames(codec), video.ref_frames)
    {
        return false;
    }
    let level = request
        .requested_level(codec)
        .and_then(|level| level.trim().parse::<f64>().ok());
    !matches!((level, stream.level), (Some(requested), Some(level)) if level > requested)
}

/// `CanStreamCopyAudio`.
#[must_use]
pub fn can_copy_audio(
    request: &EncodingRequest,
    stream: &MediaStream,
    supported_codecs: &[String],
) -> bool {
    let codec = stream.codec.as_deref().unwrap_or_default();
    let audio = &stream.audio;
    if !request.allow_audio_stream_copy {
        return false;
    }
    if let (Some(limit), Some(depth)) = (request.requested_audio_bit_depth(codec), stream.bit_depth)
        && depth > limit
    {
        return false;
    }
    if codec.is_empty()
        || !supported_codecs
            .iter()
            .any(|known| known.eq_ignore_ascii_case(codec))
    {
        return false;
    }
    let positive_within = |limit: Option<i32>, value: Option<i32>| {
        limit.is_none_or(|limit| value.is_some_and(|value| value > 0 && value <= limit))
    };
    if !positive_within(request.requested_audio_channels(codec), audio.channels)
        || !positive_within(request.audio_sample_rate, audio.sample_rate)
    {
        return false;
    }
    if let (Some(limit), Some(rate)) = (request.audio_bit_rate, stream.bit_rate)
        && rate > limit
    {
        return false;
    }
    request.enable_auto_stream_copy
}

#[cfg(test)]
mod tests {
    use crate::bitstream_options::BitstreamOptions;
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::VideoCopyContext;
    use crate::device_profile::SubtitleDeliveryMethod;
    use crate::encoding_request::EncodingRequest;

    fn request() -> EncodingRequest {
        EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)))
    }

    fn h264() -> MediaStream {
        let mut stream = MediaStream::new(0, MediaStreamType::Video);
        stream.codec = Some("h264".to_owned());
        stream.profile = Some("High".to_owned());
        stream.level = Some(41.0);
        stream.bit_rate = Some(8_000_000);
        stream.video.width = Some(1920);
        stream.video.height = Some(1080);
        stream.video.average_frame_rate = Some(23.976);
        stream
    }

    fn context(codecs: &[String]) -> VideoCopyContext<'_> {
        VideoCopyContext {
            supported_codecs: codecs,
            subtitle_method: SubtitleDeliveryMethod::External,
            input_container: Some("mkv"),
            bitstream_options: BitstreamOptions::default(),
        }
    }

    #[test]
    fn video_copies_within_the_request() {
        let codecs = vec!["h264".to_owned(), "hevc".to_owned()];
        let mut request = request();
        assert!(
            super::can_copy_video(&request, &h264(), context(&codecs)),
            "nothing limits it"
        );
        request
            .stream_options
            .insert("h264-profile".to_owned(), "main".to_owned());
        assert!(
            !super::can_copy_video(&request, &h264(), context(&codecs)),
            "High ranks above Main"
        );
        request
            .stream_options
            .insert("h264-profile".to_owned(), "high,main".to_owned());
        request
            .stream_options
            .insert("h264-level".to_owned(), "40".to_owned());
        assert!(
            !super::can_copy_video(&request, &h264(), context(&codecs)),
            "level 4.1 above 4.0"
        );
        request
            .stream_options
            .insert("h264-level".to_owned(), "51".to_owned());
        request.video_bit_rate = Some(4_000_000);
        assert!(
            !super::can_copy_video(&request, &h264(), context(&codecs)),
            "bit rate too high"
        );
        request.video_bit_rate = None;
        request.max_framerate = Some(23.98);
        assert!(
            super::can_copy_video(&request, &h264(), context(&codecs)),
            "within the tolerance"
        );
        assert!(
            !super::can_copy_video(&request, &h264(), context(&["hevc".to_owned()])),
            "codec not asked for"
        );
    }

    #[test]
    fn audio_copies_within_the_request() {
        let mut stream = MediaStream::new(1, MediaStreamType::Audio);
        stream.codec = Some("ac3".to_owned());
        stream.audio.channels = Some(6);
        stream.audio.sample_rate = Some(48_000);
        let codecs = vec!["aac".to_owned(), "ac3".to_owned()];
        let mut request = request();
        assert!(super::can_copy_audio(&request, &stream, &codecs));
        request.max_audio_channels = Some(2);
        assert!(
            !super::can_copy_audio(&request, &stream, &codecs),
            "six channels for two"
        );
        request.max_audio_channels = None;
        request.enable_auto_stream_copy = false;
        assert!(
            !super::can_copy_audio(&request, &stream, &codecs),
            "auto copy off"
        );
    }

    #[test]
    fn profile_scores() {
        assert_eq!(
            super::video_profile_score("h264", "Constrained Baseline"),
            0
        );
        assert_eq!(super::video_profile_score("hevc", "Main 10"), 1);
        assert_eq!(super::video_profile_score("vp9", "Profile 0"), -1);
    }
}
