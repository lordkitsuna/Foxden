//! `MatroskaStream`: a track or attachment as an ffprobe stream, before
//! timing (`matroska_parse_tracks` and the attachment loop of
//! `matroska_read_header`).

use std::collections::BTreeMap;

use crate::CodecName;
use crate::Disposition;
use crate::StreamInfo;
use crate::attached_picture;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::matroska::attachment::Attachment;
use crate::matroska::matroska_codec::MatroskaCodec;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::matroska_track::TYPE_AUDIO;
use crate::matroska::matroska_track::TYPE_METADATA;
use crate::matroska::matroska_track::TYPE_SUBTITLE;
use crate::matroska::matroska_track::TYPE_VIDEO;
use crate::picture_size;
use crate::rational;
use crate::rational::Rational;

/// `ff_matroska_video_stereo_mode`, by `StereoMode` value.
const STEREO_MODES: [&str; 15] = [
    "mono",
    "left_right",
    "bottom_top",
    "top_bottom",
    "checkerboard_rl",
    "checkerboard_lr",
    "row_interleaved_rl",
    "row_interleaved_lr",
    "col_interleaved_rl",
    "col_interleaved_lr",
    "anaglyph_cyan_red",
    "right_left",
    "anaglyph_green_magenta",
    "block_lr",
    "block_rl",
];

/// What links a stream back to the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StreamSource {
    /// A track: its number, UID, codec delay in stream ticks and
    /// `TrackTimestampScale`.
    Track {
        number: u64,
        uid: u64,
        codec_delay: i64,
        time_scale: f64,
    },
    Attachment {
        uid: u64,
    },
}

/// A stream and its time base.
#[derive(Debug, Clone, PartialEq)]
pub struct MatroskaStream {
    pub info: StreamInfo,
    pub time_base: Rational,
    pub source: StreamSource,
}

impl MatroskaStream {
    /// The stream for `track`, or `None` for tracks ffmpeg skips (other
    /// types, no codec id, or a codec id of the wrong kind).
    #[must_use]
    pub fn of_track(index: usize, track: &MatroskaTrack, segment_time_scale: u64) -> Option<Self> {
        let codec_id = track.codec_id.as_deref()?;
        if !is_consistent(track.kind, codec_id) {
            return None;
        }
        let codec = MatroskaCodec::of(track);
        let track_scale = if track.time_scale < 0.01 {
            1.0
        } else {
            track.time_scale
        };
        let time_base = time_base(segment_time_scale, track_scale);
        let mut info = StreamInfo {
            index,
            codec_name: codec.codec.map(|codec| codec.name.to_owned()),
            codec_long_name: codec.codec.map(|codec| codec.long_name.to_owned()),
            codec_tag_string: Some(codec.tag.text()),
            codec_tag: Some(codec.tag.hex()),
            r_frame_rate: Some(Rational::UNKNOWN.to_string()),
            avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
            time_base: Some(time_base.to_string()),
            disposition: disposition(track),
            ..StreamInfo::default()
        };
        let mut tags = BTreeMap::new();
        let kind = if codec.codec == Some(codec_names::WEBVTT) {
            TYPE_SUBTITLE
        } else {
            track.kind
        };
        match kind {
            TYPE_VIDEO => video(&mut info, &mut tags, track),
            TYPE_AUDIO => audio(&mut info, track, &codec),
            TYPE_SUBTITLE => subtitle(&mut info, track, codec_id),
            _ => {}
        }
        if track.language != "und" {
            tags.insert("language".to_owned(), track.language.clone());
        }
        if let Some(name) = &track.name {
            tags.insert("title".to_owned(), name.clone());
        }
        info.tags = tags;
        let codec_delay = rational::rescale(
            i64::try_from(track.codec_delay).unwrap_or(i64::MAX),
            time_base.den,
            1_000_000_000 * time_base.num,
        );
        Some(Self {
            info,
            time_base,
            source: StreamSource::Track {
                number: track.number,
                uid: track.uid,
                codec_delay,
                time_scale: track_scale,
            },
        })
    }

    /// The stream for a complete attachment (name, type and data), or
    /// `None`. Images become attached pictures.
    #[must_use]
    pub fn of_attachment(index: usize, attachment: &Attachment) -> Option<Self> {
        let (Some(file_name), Some(mime_type)) = (&attachment.file_name, &attachment.mime_type)
        else {
            return None;
        };
        if attachment.data_size == 0 {
            return None;
        }
        let (codec, is_image) = attachment_codec(mime_type);
        let time_base = Rational {
            num: 1,
            den: 90_000,
        };
        let mut tags = BTreeMap::from([
            ("filename".to_owned(), file_name.clone()),
            ("mimetype".to_owned(), mime_type.clone()),
        ]);
        if let Some(description) = &attachment.description {
            tags.insert("title".to_owned(), description.clone());
        }
        // Images are attached pictures, sized by decoding.
        let info = if is_image {
            let size = codec
                .and_then(|codec| picture_size::picture_size(codec, &attachment.image_data))
                .unwrap_or((0, 0));
            attached_picture::attached_picture_stream(index, codec, size, tags)
        } else {
            StreamInfo {
                index,
                codec_name: codec.map(|codec| codec.name.to_owned()),
                codec_long_name: codec.map(|codec| codec.long_name.to_owned()),
                codec_type: Some("attachment".to_owned()),
                codec_tag_string: Some(CodecTag::default().text()),
                codec_tag: Some(CodecTag::default().hex()),
                r_frame_rate: Some(Rational::UNKNOWN.to_string()),
                avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
                time_base: Some(time_base.to_string()),
                tags,
                ..StreamInfo::default()
            }
        };
        Some(Self {
            info,
            time_base,
            source: StreamSource::Attachment {
                uid: attachment.uid,
            },
        })
    }
}

/// An attachment's codec by MIME type prefix, and whether it is an image
/// (`mkv_image_mime_tags`, `mkv_mime_tags`).
fn attachment_codec(mime_type: &str) -> (Option<CodecName>, bool) {
    let images = [
        ("image/gif", codec_names::GIF),
        ("image/jpeg", codec_names::MJPEG),
        ("image/png", codec_names::PNG),
        ("image/tiff", codec_names::TIFF),
    ];
    if let Some((_, codec)) = images
        .iter()
        .find(|(prefix, _)| mime_type.starts_with(prefix))
    {
        return (Some(*codec), true);
    }
    let others = [
        ("application/x-truetype-font", codec_names::TTF),
        ("application/x-font", codec_names::TTF),
        ("application/vnd.ms-opentype", codec_names::OTF),
        ("binary", codec_names::BIN_DATA),
    ];
    let codec = others
        .iter()
        .find(|(prefix, _)| mime_type.starts_with(prefix))
        .map(|(_, codec)| *codec);
    (codec, false)
}

fn disposition(track: &MatroskaTrack) -> Disposition {
    let flags = track.flags;
    Disposition {
        default: u8::from(flags.default),
        forced: u8::from(flags.forced),
        comment: u8::from(flags.commentary),
        hearing_impaired: u8::from(flags.hearing_impaired),
        visual_impaired: u8::from(flags.visual_impaired),
        original: u8::from(flags.original == Some(true)),
        dub: u8::from(flags.original == Some(false)),
        ..Disposition::default()
    }
}

/// Size, frame rates from the default duration, stereo and alpha tags.
fn video(info: &mut StreamInfo, tags: &mut BTreeMap<String, String>, track: &MatroskaTrack) {
    let video = &track.video;
    info.codec_type = Some("video".to_owned());
    info.width = u32::try_from(video.pixel_width).ok();
    info.height = u32::try_from(video.pixel_height).ok();
    let mut default_duration = track.default_duration;
    if default_duration == 0 && video.frame_rate > 0.0 {
        let duration = 1_000_000_000.0 / video.frame_rate;
        #[expect(clippy::cast_precision_loss, reason = "a range check")]
        if duration >= 0.0 && duration <= u64::MAX as f64 {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked above"
            )]
            let duration = duration as u64;
            default_duration = duration;
        }
    }
    if default_duration > 0 {
        let average = Rational::reduced(
            1_000_000_000,
            i64::try_from(default_duration).unwrap_or(i64::MAX),
            30_000,
        );
        info.avg_frame_rate = Some(average.to_string());
        if average.num < average.den * 1000 && average.num > average.den * 5 {
            info.r_frame_rate = Some(average.to_string());
        }
    }
    if let Some(mode) = video.stereo_mode.filter(|mode| *mode != 0)
        && let Some(name) = usize::try_from(mode)
            .ok()
            .and_then(|mode| STEREO_MODES.get(mode))
    {
        tags.insert("stereo_mode".to_owned(), (*name).to_owned());
    }
    if video.alpha_mode != 0 {
        tags.insert("alpha_mode".to_owned(), "1".to_owned());
    }
}

/// Whether the `CodecID`'s kind letter fits the track type; ffmpeg skips
/// other types and mismatches.
fn is_consistent(kind: u64, codec_id: &str) -> bool {
    match kind {
        TYPE_VIDEO => codec_id.starts_with('V'),
        TYPE_AUDIO => codec_id.starts_with('A'),
        TYPE_SUBTITLE | TYPE_METADATA => codec_id.starts_with('D') || codec_id.starts_with('S'),
        _ => false,
    }
}

/// `avpriv_set_pts_info(st, 64, time_scale * track_scale, 1e9)`.
fn time_base(segment_time_scale: u64, track_scale: f64) -> Rational {
    #[expect(clippy::cast_precision_loss, reason = "ffmpeg multiplies in doubles")]
    let ticks = segment_time_scale as f64 * track_scale;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "ffmpeg's unsigned pts_num"
    )]
    let numerator = ticks as u32;
    Rational::reduced(i64::from(numerator), 1_000_000_000, i64::from(i32::MAX))
}

/// Subtitle type and the WebVTT kinds' dispositions.
fn subtitle(info: &mut StreamInfo, track: &MatroskaTrack, codec_id: &str) {
    info.codec_type = Some("subtitle".to_owned());
    info.disposition.descriptions |= u8::from(track.flags.text_descriptions);
    match codec_id {
        "D_WEBVTT/CAPTIONS" => info.disposition.captions = 1,
        "D_WEBVTT/DESCRIPTIONS" => info.disposition.descriptions = 1,
        "D_WEBVTT/METADATA" => info.disposition.metadata = 1,
        _ => {}
    }
}

/// Sample rate (the output rate when given) and channels.
fn audio(info: &mut StreamInfo, track: &MatroskaTrack, codec: &MatroskaCodec) {
    let audio = &track.audio;
    info.codec_type = Some("audio".to_owned());
    let valid = |rate: f64| rate >= 0.0 && rate <= f64::from(i32::MAX);
    let sampling = if valid(audio.sampling_frequency) {
        audio.sampling_frequency
    } else {
        8000.0
    };
    let output = if audio.output_sampling_frequency == 0.0 {
        sampling
    } else {
        audio.output_sampling_frequency
    };
    #[expect(clippy::cast_possible_truncation, reason = "ffmpeg truncates to int")]
    let mut sample_rate = output as i32;
    let mut channels = codec.channels.map_or(audio.channels, u64::from);
    if codec.codec == Some(codec_names::RA_144) {
        (sample_rate, channels) = (8000, 1);
    }
    info.sample_rate = Some(sample_rate.to_string());
    info.channels = u32::try_from(channels).ok();
}
