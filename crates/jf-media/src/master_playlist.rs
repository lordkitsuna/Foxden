//! `MasterPlaylist`: the HLS master playlist of a remux or transcode, as
//! `DynamicHlsHelper.GetMasterPlaylistInternal` writes it. The entries
//! that need a transcode (SDR fallbacks of HDR video, adaptive bit rates)
//! come with Phase 12 (docs/wire-format.md).

use std::collections::BTreeMap;
use std::fmt::Write;

use jf_core::MediaStream;
use jf_core::TrickplayInfo;

use crate::device_profile::SubtitleDeliveryMethod;
use crate::device_profile::VideoRangeType;
use crate::encoding_job::EncodingJob;
use crate::hls_codec_string;
use crate::subtitle_format;
use crate::video_arguments;
use crate::video_range;
use crate::video_range::VideoRange;

/// HEVC level 5.0 as stored (30 times the level).
const HEVC_LEVEL_5: f64 = 150.0;

/// The subtitle rendition group's id.
const SUBTITLE_GROUP: &str = "subs";

/// What the master playlist is made from.
#[derive(Debug, Clone, Copy)]
pub struct MasterPlaylist<'job> {
    pub job: &'job EncodingJob,
    /// The variant playlist's URL: "main.m3u8" or "live.m3u8" and the
    /// query string.
    pub variant_url: &'job str,
    /// The display titles of the source's subtitle streams by index.
    pub subtitle_titles: &'job BTreeMap<i32, String>,
    /// The caller's token, which subtitle and trickplay playlist URLs
    /// carry.
    pub access_token: &'job str,
    /// The source's trickplay sets, by width (none for audio or when the
    /// request turns trickplay off).
    pub trickplay: &'job [TrickplayInfo],
}

impl MasterPlaylist<'_> {
    /// The playlist text.
    #[must_use]
    pub fn to_playlist(&self) -> String {
        let mut text = String::from("#EXTM3U\n");
        let group = self.subtitle_group();
        if group.is_some() {
            self.write_subtitles(&mut text);
        }
        let entry = self.entry(group);
        text.push_str(&entry);
        // Apple A10 devices refuse SDR HEVC above level 5.0 in a master
        // playlist yet play it: a second entry claims 5.0.
        let job = self.job;
        if let Some(stream) = &job.video_stream
            && job.copies_video()
            && stream.level.is_some_and(|level| level > HEVC_LEVEL_5)
            && video_range::video_color_range(stream).0 == VideoRange::Sdr
            && job
                .actual_video_codec()
                .is_some_and(|codec| codec.eq_ignore_ascii_case("hevc"))
        {
            let codecs = codecs_field(job, None);
            if !codecs.is_empty() {
                text.push_str(&entry.replace(&codecs, &codecs_field(job, Some(HEVC_LEVEL_5))));
            }
        }
        self.write_trickplay(&mut text);
        text
    }

    /// `AddTrickplay`: one `#EXT-X-IMAGE-STREAM-INF` line per width.
    fn write_trickplay(&self, text: &mut String) {
        let source_id = self
            .job
            .request
            .media_source_id
            .as_deref()
            .unwrap_or_default();
        for info in self.trickplay {
            let _ = writeln!(
                text,
                "#EXT-X-IMAGE-STREAM-INF:BANDWIDTH={},RESOLUTION={}x{},CODECS=\"jpeg\",URI=\"Trickplay/{}/tiles.m3u8?MediaSourceId={source_id}&ApiKey={}\"",
                info.bandwidth, info.width, info.height, info.width, self.access_token
            );
        }
    }

    /// "subs" when text subtitles go into the manifest and none is
    /// burnt in.
    fn subtitle_group(&self) -> Option<&'static str> {
        let job = self.job;
        let method = subtitle_delivery_method(job);
        let has_text = job
            .media_source
            .streams
            .iter()
            .any(subtitle_format::is_text_subtitle_stream);
        let wanted =
            method == SubtitleDeliveryMethod::Hls || job.request.enable_subtitles_in_manifest;
        let burnt_in = job.subtitle_stream.is_some() && method == SubtitleDeliveryMethod::Encode;
        (has_text && wanted && !burnt_in).then_some(SUBTITLE_GROUP)
    }

    /// `AddSubtitles`: one `#EXT-X-MEDIA` line per text subtitle stream
    /// (none when subtitles are dropped, though entries still name the
    /// group).
    fn write_subtitles(&self, text: &mut String) {
        let job = self.job;
        let method = subtitle_delivery_method(job);
        if method == SubtitleDeliveryMethod::Drop {
            return;
        }
        let selected = job
            .subtitle_stream
            .as_ref()
            .filter(|_| method == SubtitleDeliveryMethod::Hls)
            .map(|stream| stream.index);
        let source_id = job.request.media_source_id.as_deref().unwrap_or_default();
        for stream in &job.media_source.streams {
            if !subtitle_format::is_text_subtitle_stream(stream) {
                continue;
            }
            let name = self
                .subtitle_titles
                .get(&stream.index)
                .map_or("", String::as_str);
            let yes_no = |flag: bool| if flag { "YES" } else { "NO" };
            let index = stream.index;
            let _ = writeln!(
                text,
                "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"{SUBTITLE_GROUP}\",NAME=\"{name}\",DEFAULT={},FORCED={},AUTOSELECT=YES,URI=\"{source_id}/Subtitles/{index}/subtitles.m3u8?SegmentLength=30&ApiKey={}\",LANGUAGE=\"{}\"",
                yes_no(selected == Some(index)),
                yes_no(stream.flags.is_forced),
                self.access_token,
                stream.language.as_deref().unwrap_or("Unknown"),
            );
        }
    }

    /// `AppendPlaylist`: one `#EXT-X-STREAM-INF` entry and its URL.
    fn entry(&self, subtitle_group: Option<&str>) -> String {
        let job = self.job;
        let bitrate = job.total_output_bitrate();
        let mut line = format!("#EXT-X-STREAM-INF:BANDWIDTH={bitrate},AVERAGE-BANDWIDTH={bitrate}");
        if let Some(stream) = &job.video_stream {
            line.push_str(&video_range_field(job, stream));
        }
        line.push_str(&codecs_field(job, None));
        line.push_str(&supplemental_codecs_field(job));
        if let Some((width, height)) = job.output_size() {
            let _ = write!(line, ",RESOLUTION={width}x{height}");
        }
        let rate = job.target_framerate().or_else(|| {
            job.video_stream
                .as_ref()
                .and_then(|stream| stream.video.real_frame_rate)
        });
        if let Some(rate) = rate {
            let rounded = (f64::from(rate) * 1000.0).round_ties_even() / 1000.0;
            let _ = write!(line, ",FRAME-RATE={rounded}");
        }
        if let Some(group) = subtitle_group {
            let _ = write!(line, ",SUBTITLES=\"{group}\"");
        }
        format!("{line}\n{}\n", self.variant_url)
    }
}

/// `StreamState.SubtitleDeliveryMethod`: the requested method, except
/// that embedding DVB subtitles burns them in (`NormalizeSubtitleEmbed`).
fn subtitle_delivery_method(job: &EncodingJob) -> SubtitleDeliveryMethod {
    let method = job.request.subtitle_method;
    let is_dvb = job
        .subtitle_stream
        .as_ref()
        .and_then(|stream| stream.codec.as_deref())
        .is_some_and(|codec| codec.eq_ignore_ascii_case("dvbsub"));
    if method == SubtitleDeliveryMethod::Embed && is_dvb {
        SubtitleDeliveryMethod::Encode
    } else {
        method
    }
}

/// `AppendPlaylistVideoRangeField`.
fn video_range_field(job: &EncodingJob, stream: &MediaStream) -> String {
    let (range, range_type) = video_range::video_color_range(stream);
    let value = match range {
        VideoRange::Unknown => return String::new(),
        _ if !job.copies_video() => "SDR",
        VideoRange::Sdr => "SDR",
        VideoRange::Hdr
            if matches!(
                range_type,
                VideoRangeType::Hlg | VideoRangeType::DoviWithHlg
            ) =>
        {
            "HLG"
        }
        VideoRange::Hdr => "PQ",
    };
    format!(",VIDEO-RANGE={value}")
}

/// `AppendPlaylistCodecsField`, the video level optionally replaced.
fn codecs_field(job: &EncodingJob, level_override: Option<f64>) -> String {
    let video = job
        .actual_video_codec()
        .zip(output_level(job, level_override))
        .map(|(codec, level)| video_codecs(job, codec, level))
        .unwrap_or_default();
    let audio = job
        .actual_audio_codec()
        .map(|codec| audio_codecs(job, codec))
        .unwrap_or_default();
    let mut codecs = video;
    if !codecs.is_empty() && !audio.is_empty() {
        codecs.push(',');
    }
    codecs.push_str(&audio);
    if codecs.len() > 1 {
        format!(",CODECS=\"{codecs}\"")
    } else {
        String::new()
    }
}

/// `GetOutputVideoCodecLevel`: a copy's level is the source's; a
/// transcode's is the one asked for (or the codec's default), capped.
fn output_level(job: &EncodingJob, level_override: Option<f64>) -> Option<i32> {
    if !job.copies_video() {
        return transcoding_level(job);
    }
    let level = level_override.or(job.video_stream.as_ref()?.level)?;
    // int.TryParse of the level printed: whole numbers only.
    #[expect(clippy::cast_possible_truncation, reason = "a whole codec level")]
    let whole = level as i32;
    (f64::from(whole) == level).then_some(whole)
}

/// The level of a transcode's video (`GetOutputVideoCodecLevel`'s
/// second branch): H.264, HEVC and AV1 only.
fn transcoding_level(job: &EncodingJob) -> Option<i32> {
    let codec = job.actual_video_codec()?.to_ascii_lowercase();
    let (names, default): (&[&str], &str) = match codec.as_str() {
        "h264" => (&["h264"], "41"),
        "h265" | "hevc" => (&["h265", "hevc"], "120"),
        "av1" => (&["av1"], "19"),
        _ => return None,
    };
    let requested = names
        .iter()
        .find_map(|name| job.request.requested_level(name))
        .unwrap_or_else(|| default.to_owned());
    let level = video_arguments::normalize_transcoding_level(&codec, &requested)?;
    // int.TryParse: whole numbers only.
    level.parse::<i32>().ok()
}

/// `GetOutputVideoCodecProfile`: a copy's profile is the source's; a
/// transcode's the first one asked for under `codec`.
fn output_profile(job: &EncodingJob, codec: &str) -> Option<String> {
    let source = job
        .video_stream
        .as_ref()
        .and_then(|stream| stream.profile.clone())
        .filter(|profile| !profile.is_empty());
    if job.copies_video() && source.is_some() {
        return source;
    }
    job.request
        .requested_profiles(codec)
        .into_iter()
        .next()
        .filter(|profile| !profile.is_empty())
}

/// `GetPlaylistVideoCodecs`.
fn video_codecs(job: &EncodingJob, codec: &str, level: i32) -> String {
    let Some(stream) = &job.video_stream else {
        return String::new();
    };
    if level == 0 {
        return String::new();
    }
    match codec.to_ascii_lowercase().as_str() {
        "h264" => hls_codec_string::h264(output_profile(job, "h264").as_deref(), level),
        "h265" | "hevc" => hls_codec_string::h265(output_profile(job, "hevc").as_deref(), level),
        "av1" => {
            // Transcodes are 8-bit AV1.
            let bit_depth = if job.copies_video() {
                stream.bit_depth.unwrap_or(8)
            } else {
                8
            };
            hls_codec_string::av1(
                output_profile(job, "av1").as_deref(),
                level,
                false,
                bit_depth,
            )
        }
        "vp9" => hls_codec_string::vp9(
            stream.video.width.unwrap_or(0),
            stream.video.height.unwrap_or(0),
            stream.video.pixel_format.as_deref().unwrap_or_default(),
            video_range::reference_frame_rate(stream).unwrap_or(30.0),
            stream.bit_depth.unwrap_or(8),
        ),
        _ => String::new(),
    }
}

/// `GetPlaylistAudioCodecs`.
fn audio_codecs(job: &EncodingJob, codec: &str) -> String {
    match codec.to_ascii_lowercase().as_str() {
        "aac" => hls_codec_string::aac(
            job.request
                .requested_profiles("aac")
                .first()
                .map(String::as_str),
        )
        .to_owned(),
        "mp3" => hls_codec_string::MP3.to_owned(),
        "ac3" => hls_codec_string::AC3.to_owned(),
        "eac3" => hls_codec_string::EAC3.to_owned(),
        "flac" => hls_codec_string::FLAC.to_owned(),
        "alac" => hls_codec_string::ALAC.to_owned(),
        "opus" => hls_codec_string::OPUS.to_owned(),
        _ => String::new(),
    }
}

/// `AppendPlaylistSupplementalCodecsField`: the Dolby Vision or HDR10+
/// signalling of a copied video (the native remuxer never strips it).
fn supplemental_codecs_field(job: &EncodingJob) -> String {
    let Some(stream) = job.video_stream.as_ref().filter(|_| job.copies_video()) else {
        return String::new();
    };
    let (_, range_type) = video_range::video_color_range(stream);
    let codec = job.actual_video_codec().unwrap_or_default();
    let is_dovi = matches!(
        range_type,
        VideoRangeType::DoviWithHdr10
            | VideoRangeType::DoviWithEl
            | VideoRangeType::DoviWithHdr10Plus
            | VideoRangeType::DoviWithElHdr10Plus
            | VideoRangeType::DoviInvalid
            | VideoRangeType::Dovi
            | VideoRangeType::DoviWithHlg
            | VideoRangeType::DoviWithSdr
    );
    if is_dovi {
        let range = match range_type {
            VideoRangeType::DoviWithHdr10 | VideoRangeType::DoviWithHdr10Plus => "db1p",
            VideoRangeType::DoviWithHlg => "db4h",
            _ => return String::new(),
        };
        let Some(config) = stream.video.dolby_vision else {
            return String::new();
        };
        let fourcc = if codec.eq_ignore_ascii_case("av1") {
            "dav1"
        } else {
            "dvh1"
        };
        return format!(
            ",SUPPLEMENTAL-CODECS=\"{fourcc}.{:02}.{:02}/{range}\"",
            config.profile, config.level
        );
    }
    if matches!(range_type, VideoRangeType::Hdr10Plus) {
        let Some(level) = output_level(job, None) else {
            return String::new();
        };
        return format!(
            ",SUPPLEMENTAL-CODECS=\"{}/cdm4\"",
            video_codecs(job, codec, level)
        );
    }
    String::new()
}
