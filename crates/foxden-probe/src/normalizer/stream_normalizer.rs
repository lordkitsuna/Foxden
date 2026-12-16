//! `media_stream`: one ffprobe stream as a [`MediaStream`]
//! (`GetMediaStream` in Jellyfin's `ProbeResultNormalizer`).

use foxden_core::DolbyVisionConfig;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::StreamFlags;
use foxden_core::dotnet_text;

use crate::FormatInfo;
use crate::StreamInfo;
use crate::normalizer::aspect_ratio;
use crate::normalizer::frame_rate;
use crate::normalizer::tag_values;

/// Whether the probed item is audio (music) or video; it decides how
/// pictures and bit rates are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbedItem {
    Audio,
    Video,
}

/// The stream as Jellyfin stores it, or `None` for attachments and
/// unknown stream types.
#[must_use]
pub fn media_stream(
    stream: &StreamInfo,
    format: &FormatInfo,
    item: ProbedItem,
) -> Option<MediaStream> {
    let kind = stream_type(stream, item)?;
    let index = i32::try_from(stream.index).unwrap_or(i32::MAX);
    let mut result = MediaStream::new(index, kind);
    result.codec.clone_from(&stream.codec_name);
    result.profile.clone_from(&stream.profile);
    result.level = Some(f64::from(stream.level.unwrap_or(0)));
    result.time_base.clone_from(&stream.time_base);
    result.video.pixel_format.clone_from(&stream.pix_fmt);
    result
        .video
        .nal_length_size
        .clone_from(&stream.nal_length_size);
    result.video.is_avc = Some(
        stream
            .is_avc
            .as_deref()
            .is_some_and(|avc| avc.eq_ignore_ascii_case("true")),
    );
    result.codec_tag = codec_tag(stream.codec_tag_string.as_deref());
    let tag = |key: &str| tag_values::tag(&stream.tags, key).map(str::to_owned);
    result.language = tag("language");
    result.comment = tag("comment");
    result.title = tag("title");
    match kind {
        MediaStreamType::Audio => audio_fields(stream, &mut result),
        MediaStreamType::Subtitle => subtitle_fields(stream, &mut result),
        MediaStreamType::Video | MediaStreamType::EmbeddedImage => {
            video_fields(stream, &mut result)
        }
        MediaStreamType::Data | MediaStreamType::Lyric => {}
    }
    result.bit_rate = bit_rate(stream, format, kind, item);
    result.flags = StreamFlags {
        is_default: stream.disposition.default == 1,
        is_forced: stream.disposition.forced == 1,
        is_hearing_impaired: stream.disposition.hearing_impaired == 1,
    };
    // `NormalizeStreamTitle`.
    if kind == MediaStreamType::EmbeddedImage
        || result
            .title
            .as_deref()
            .is_some_and(|title| title.eq_ignore_ascii_case("cc"))
    {
        result.title = None;
    }
    Some(result)
}

/// The stream type: pictures in audio files, and still-image codecs, are
/// embedded images; MJPEG is video only with a codec tag.
fn stream_type(stream: &StreamInfo, item: ProbedItem) -> Option<MediaStreamType> {
    let codec = stream.codec_name.as_deref().unwrap_or_default();
    let is = |name: &str| codec.eq_ignore_ascii_case(name);
    let kind = match stream.codec_type.as_deref()? {
        "audio" => MediaStreamType::Audio,
        "subtitle" => MediaStreamType::Subtitle,
        "data" => MediaStreamType::Data,
        "video"
            if item == ProbedItem::Audio || ["bmp", "gif", "png", "webp"].into_iter().any(is) =>
        {
            MediaStreamType::EmbeddedImage
        }
        "video" if is("mjpeg") && codec_tag(stream.codec_tag_string.as_deref()).is_none() => {
            MediaStreamType::EmbeddedImage
        }
        "video" => MediaStreamType::Video,
        _ => return None,
    };
    Some(kind)
}

/// The codec tag unless it is blank or ffprobe's `[0]` filler.
fn codec_tag(tag: Option<&str>) -> Option<String> {
    tag.filter(|tag| !dotnet_text::is_blank(tag) && !tag.contains("[0]"))
        .map(str::to_owned)
}

fn audio_fields(stream: &StreamInfo, result: &mut MediaStream) {
    result.audio.channels = Some(to_i32(stream.channels.unwrap_or(0)));
    result.audio.sample_rate = stream
        .sample_rate
        .as_deref()
        .and_then(dotnet_text::parse_int);
    // ffprobe's name up to the first parenthesis: "5.1(side)" is "5.1".
    result.audio.channel_layout = stream
        .channel_layout
        .as_deref()
        .filter(|layout| !layout.is_empty())
        .map(|layout| layout.split('(').next().unwrap_or_default().to_owned());
    result.bit_depth = bit_depth(stream);
    handler_name_title(stream, result, "SoundHandler");
}

fn subtitle_fields(stream: &StreamInfo, result: &mut MediaStream) {
    result.codec = result.codec.take().map(subtitle_codec);
    result.video.width = Some(to_i32(stream.width.unwrap_or(0)));
    result.video.height = Some(to_i32(stream.height.unwrap_or(0)));
    handler_name_title(stream, result, "SubtitleHandler");
}

/// `NormalizeSubtitleCodec`: Jellyfin's names for bitmap subtitle codecs.
fn subtitle_codec(codec: String) -> String {
    const NAMES: [(&str, &str); 4] = [
        ("dvb_subtitle", "DVBSUB"),
        ("dvb_teletext", "DVBTXT"),
        ("dvd_subtitle", "DVDSUB"),
        ("hdmv_pgs_subtitle", "PGSSUB"),
    ];
    for (ffmpeg, jellyfin) in NAMES {
        if codec.eq_ignore_ascii_case(ffmpeg) {
            return jellyfin.to_owned();
        }
    }
    codec
}

/// MP4 tracks without a title: the handler name, unless it is the muxer's
/// default.
fn handler_name_title(stream: &StreamInfo, result: &mut MediaStream, default_handler: &str) {
    if result
        .title
        .as_deref()
        .is_some_and(|title| !title.is_empty())
    {
        return;
    }
    if let Some(handler) = tag_values::tag(&stream.tags, "handler_name")
        .filter(|handler| !handler.is_empty() && !handler.eq_ignore_ascii_case(default_handler))
    {
        result.title = Some(handler.to_owned());
    }
}

fn video_fields(stream: &StreamInfo, result: &mut MediaStream) {
    let width = to_i32(stream.width.unwrap_or(0));
    let height = to_i32(stream.height.unwrap_or(0));
    let video = &mut result.video;
    video.average_frame_rate = stream
        .avg_frame_rate
        .as_deref()
        .and_then(frame_rate::frame_rate);
    video.real_frame_rate = stream
        .r_frame_rate
        .as_deref()
        .and_then(frame_rate::frame_rate);
    video.is_interlaced = stream.field_order.as_deref().is_some_and(|order| {
        !dotnet_text::is_blank(order) && !order.eq_ignore_ascii_case("progressive")
    });
    video.width = Some(width);
    video.height = Some(height);
    let sample = stream.sample_aspect_ratio.as_deref();
    let display = stream.display_aspect_ratio.as_deref();
    video.aspect_ratio = aspect_ratio::aspect_ratio(display, width, height);
    video.is_anamorphic = Some(aspect_ratio::is_anamorphic(sample, display, width, height));
    video.ref_frames = stream.refs.filter(|refs| *refs > 0).map(to_i32);
    let present = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    video.color_range = present(&stream.color_range);
    video.color_space = present(&stream.color_space);
    video.color_transfer = present(&stream.color_transfer);
    video.color_primaries = present(&stream.color_primaries);
    for side_data in &stream.side_data_list {
        let kind = side_data.side_data_type.as_str();
        if kind.eq_ignore_ascii_case("DOVI configuration record") {
            video.dolby_vision = side_data.dovi.as_ref().map(|dovi| DolbyVisionConfig {
                version_major: i32::from(dovi.dv_version_major),
                version_minor: i32::from(dovi.dv_version_minor),
                profile: i32::from(dovi.dv_profile),
                level: i32::from(dovi.dv_level),
                rpu_present: i32::from(dovi.rpu_present_flag),
                el_present: i32::from(dovi.el_present_flag),
                bl_present: i32::from(dovi.bl_present_flag),
                bl_signal_compatibility_id: i32::from(dovi.dv_bl_signal_compatibility_id),
            });
        } else if kind.eq_ignore_ascii_case("Display Matrix") {
            video.rotation = side_data
                .rotation
                .and_then(|rotation| i32::try_from(rotation).ok());
        } else if kind.eq_ignore_ascii_case("Frame Cropping") {
            video.is_anamorphic = Some(false);
        }
    }
    result.bit_depth = bit_depth(stream).or_else(|| pixel_format_depth(stream.pix_fmt.as_deref()));
}

/// `bits_per_sample`, else `bits_per_raw_sample`, when positive.
fn bit_depth(stream: &StreamInfo) -> Option<i32> {
    stream
        .bits_per_sample
        .map(to_i32)
        .filter(|bits| *bits > 0)
        .or_else(|| {
            stream
                .bits_per_raw_sample
                .as_deref()
                .and_then(dotnet_text::parse_int)
                .filter(|bits| *bits > 0)
        })
}

/// The depth of the common YUV pixel formats.
fn pixel_format_depth(pixel_format: Option<&str>) -> Option<i32> {
    let format = pixel_format?;
    let is = |names: [&str; 2]| names.iter().any(|name| format.eq_ignore_ascii_case(name));
    if is(["yuv420p", "yuv444p"]) {
        Some(8)
    } else if is(["yuv420p10le", "yuv444p10le"]) {
        Some(10)
    } else if is(["yuv420p12le", "yuv444p12le"]) {
        Some(12)
    } else {
        None
    }
}

/// The stream's bit rate; for video, and audio in an audio item, the
/// container's when the stream has none; then Matroska statistics tags.
fn bit_rate(
    stream: &StreamInfo,
    format: &FormatInfo,
    kind: MediaStreamType,
    item: ProbedItem,
) -> Option<i32> {
    let parse = |text: &Option<String>| {
        text.as_deref()
            .and_then(dotnet_text::parse_int)
            .unwrap_or(0)
    };
    let mut bit_rate = parse(&stream.bit_rate);
    let uses_format = kind == MediaStreamType::Video
        || (item == ProbedItem::Audio && kind == MediaStreamType::Audio);
    if bit_rate == 0 && uses_format {
        bit_rate = parse(&format.bit_rate);
    }
    if bit_rate > 0 {
        return Some(bit_rate);
    }
    if !matches!(stream.codec_type.as_deref(), Some("audio" | "video")) {
        return None;
    }
    statistics_bit_rate(stream)
}

/// mkvmerge's statistics tags: `BPS`, else `NUMBER_OF_BYTES` over
/// `DURATION` (at least a second long).
fn statistics_bit_rate(stream: &StreamInfo) -> Option<i32> {
    let tag = |key: &str| {
        tag_values::tag(&stream.tags, &format!("{key}-eng"))
            .or_else(|| tag_values::tag(&stream.tags, key))
    };
    let bps = tag("BPS").and_then(dotnet_text::parse_int);
    if let Some(bps) = bps.filter(|bps| *bps > 0) {
        return Some(bps);
    }
    let seconds = tag("DURATION").and_then(tag_values::parse_time_span)?;
    let bytes = tag("NUMBER_OF_BYTES").and_then(dotnet_text::parse_long)?;
    if seconds < 1.0 {
        return None;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "C# divides the long by a double too"
    )]
    let rate = (bytes.wrapping_mul(8) as f64 / seconds).round_ties_even();
    // `Convert.ToInt32` throws beyond the range; the stream keeps no rate.
    #[expect(clippy::cast_possible_truncation, reason = "range checked first")]
    let rate = (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&rate)
        .then_some(rate as i32)?;
    (rate > 0).then_some(rate)
}

/// ffprobe's unsigned counts as Jellyfin's `int`.
fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
