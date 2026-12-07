//! `VideoArguments`: ffmpeg's video options for a software encode as
//! Jellyfin builds them: the encoder (`GetVideoEncoder`), preset, CRF and
//! bit rate caps, frame rate, profile and level (`GetVideoQualityParam`),
//! HLS keyframes (`GetHlsVideoKeyFrameArguments`), the software filter
//! chain (`GetSwVidFilterChain`: deinterlace, scale, pixel format), and
//! the HLS and progressive video options
//! (`DynamicHlsController.GetVideoArguments`,
//! `GetProgressiveVideoArguments`). Tone mapping and subtitle burn-in
//! come with P12.4; 3D frame packing and hardware encoders are not
//! supported.

use jf_core::MediaStream;

use crate::device_profile::VideoRangeType;
use crate::encoding_job::COPY;
use crate::encoding_job::EncodingJob;
use crate::file_position;
use crate::hdr_metadata_removal::HdrMetadataRemoval;
use crate::subtitle_format;
use crate::video_range;
use crate::video_range::VideoRange;

/// Jellyfin's H.264 profile names (`_videoProfilesH264`).
const H264_PROFILES: [&str; 8] = [
    "constrainedbaseline",
    "baseline",
    "extended",
    "main",
    "high",
    "progressivehigh",
    "constrainedhigh",
    "high10",
];
const HEVC_PROFILES: [&str; 2] = ["main", "main10"];
const AV1_PROFILES: [&str; 3] = ["main", "high", "professional"];
/// x264 settings that keep live encodes fast and segments independent.
const X264_OPTIONS: &str = "subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0";
const X265_OPTIONS: &str = "no-scenecut=1:no-open-gop=1:no-info=1";
/// Added to x265's options for presets slower than ultrafast.
const X265_FAST_OPTIONS: &str = ":subme=3:merange=25:rc-lookahead=10:me=star:ctu=32:max-tu-size=32:min-cu-size=16:rskip=2:rskip-edge-threshold=2:no-sao=1:no-strong-intra-smoothing=1";
const SVT_AV1_OPTIONS: &str = "rc=1:tune=0:film-grain=0:enable-overlays=1:enable-tf=0";
/// The first ffmpeg taking `-svtav1-params`.
const SVT_AV1_PARAMS_VERSION: [u32; 2] = [5, 1];
/// The first ffmpeg whose x265 B-frames play in fMP4 on iOS.
const X265_BFRAMES_VERSION: [u32; 3] = [7, 0, 1];
/// The colour properties every SDR output is tagged with.
const SDR_PROPERTIES: &str = "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709";

/// `EncoderPreset`, slowest to fastest after `Auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EncoderPreset {
    Auto,
    Placebo,
    Veryslow,
    Slower,
    Slow,
    Medium,
    Fast,
    Faster,
    Veryfast,
    Superfast,
    Ultrafast,
}

impl EncoderPreset {
    /// The x264/x265 name (`Auto` means veryfast).
    #[must_use]
    pub fn x26x_name(self) -> &'static str {
        match self {
            Self::Auto | Self::Veryfast => "veryfast",
            Self::Placebo => "placebo",
            Self::Veryslow => "veryslow",
            Self::Slower => "slower",
            Self::Slow => "slow",
            Self::Medium => "medium",
            Self::Fast => "fast",
            Self::Faster => "faster",
            Self::Superfast => "superfast",
            Self::Ultrafast => "ultrafast",
        }
    }

    /// The preset an x264/x265 name stands for.
    #[must_use]
    pub fn from_x26x_name(name: &str) -> Option<Self> {
        let all = [
            Self::Placebo,
            Self::Veryslow,
            Self::Slower,
            Self::Slow,
            Self::Medium,
            Self::Fast,
            Self::Faster,
            Self::Veryfast,
            Self::Superfast,
            Self::Ultrafast,
        ];
        all.into_iter()
            .find(|preset| preset.x26x_name().eq_ignore_ascii_case(name))
    }

    /// SVT-AV1's preset number (presets below 5 are too slow live).
    #[must_use]
    pub fn svt_av1_number(self) -> &'static str {
        match self {
            Self::Veryslow => "5",
            Self::Slower => "6",
            Self::Slow => "7",
            Self::Medium => "8",
            Self::Fast => "9",
            Self::Veryfast => "11",
            Self::Superfast => "12",
            Self::Ultrafast => "13",
            Self::Auto | Self::Placebo | Self::Faster => "10",
        }
    }
}

/// `DeinterlaceMethod` (software filters).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeinterlaceMethod {
    #[default]
    Yadif,
    Bwdif,
}

/// The `Tonemapping*` encoding options software tone mapping reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToneMapping {
    /// `TonemappingAlgorithm` as `tonemapx` names it.
    pub algorithm: &'static str,
    pub desat: f64,
    pub peak: f64,
    /// Left out when 0.
    pub param: f64,
    /// `TonemappingRange` `tv` or `pc`; `None` for `auto`.
    pub range: Option<&'static str>,
}

impl Default for ToneMapping {
    /// Jellyfin's defaults.
    fn default() -> Self {
        Self {
            algorithm: "bt2390",
            desat: 0.0,
            peak: 100.0,
            param: 0.0,
            range: None,
        }
    }
}

/// The `EncodingOptions` the video arguments read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoEncodingSettings {
    /// `EncoderPreset`; `None` takes the caller's default.
    pub encoder_preset: Option<EncoderPreset>,
    pub h264_crf: i32,
    pub h265_crf: i32,
    pub deinterlace_method: DeinterlaceMethod,
    pub deinterlace_double_rate: bool,
    /// x264 reference frames for every preset (`ref=`), so that a preset
    /// change during playback keeps the stream's parameter sets (ADR
    /// 0025); `None`: the preset's own.
    pub x264_reference_frames: Option<u32>,
    pub tone_mapping: ToneMapping,
}

impl Default for VideoEncodingSettings {
    /// Jellyfin's defaults.
    fn default() -> Self {
        Self {
            encoder_preset: None,
            h264_crf: 23,
            h265_crf: 28,
            deinterlace_method: DeinterlaceMethod::Yadif,
            deinterlace_double_rate: false,
            x264_reference_frames: None,
            tone_mapping: ToneMapping::default(),
        }
    }
}

/// `GetVideoEncoder` with software encoders only: `copy` when no codec
/// (or an unsafe name) is asked for.
#[must_use]
pub fn video_encoder(codec: Option<&str>) -> String {
    let Some(codec) = codec.filter(|codec| !codec.is_empty()) else {
        return COPY.to_owned();
    };
    match codec.to_ascii_lowercase().as_str() {
        "h264" => "libx264".to_owned(),
        "h265" | "hevc" => "libx265".to_owned(),
        "av1" => "libsvtav1".to_owned(),
        "mjpeg" => "mjpeg".to_owned(),
        lower if is_safe_name(lower) => lower.to_owned(),
        _ => COPY.to_owned(),
    }
}

/// `ContainerValidationRegex`: `[a-zA-Z0-9-._,|]{0,40}`.
fn is_safe_name(name: &str) -> bool {
    name.len() <= 40
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._,|".contains(&byte))
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

/// The video options of one job.
#[derive(Debug, Clone, Copy)]
pub struct VideoArguments<'a> {
    pub job: &'a EncodingJob,
    pub settings: VideoEncodingSettings,
    pub ffmpeg_version: &'a [u32],
}

impl VideoArguments<'_> {
    /// The encoder for the job's output codec.
    #[must_use]
    pub fn encoder(&self) -> String {
        video_encoder(self.job.output_video_codec.as_deref())
    }

    /// `GetVideoQualityParam` for software encoders.
    #[must_use]
    pub fn quality(&self, encoder: &str, default_preset: EncoderPreset) -> Vec<String> {
        let mut arguments = self.preset_and_crf(encoder, default_preset);
        arguments.extend(self.bitrate(encoder));
        if let Some(rate) = self.framerate() {
            arguments.extend(["-r".to_owned(), rate.to_string()]);
        }
        let codec = self.target_codec();
        if let Some(profile) = self.profile(encoder, &codec) {
            arguments.extend(["-profile:v:0".to_owned(), profile]);
        }
        if let Some(level) = self.level(encoder, &codec) {
            arguments.extend(["-level".to_owned(), level]);
        }
        match encoder {
            "libx264" => {
                let options = match self.settings.x264_reference_frames {
                    Some(frames) => format!("{X264_OPTIONS}:ref={frames}"),
                    None => X264_OPTIONS.to_owned(),
                };
                arguments.extend(["-x264opts:0".to_owned(), options]);
            }
            "libx265" => {
                let mut options = X265_OPTIONS.to_owned();
                if self
                    .settings
                    .encoder_preset
                    .is_none_or(|preset| preset < EncoderPreset::Ultrafast)
                {
                    options.push_str(X265_FAST_OPTIONS);
                }
                arguments.extend(["-x265-params:0".to_owned(), options]);
            }
            "libsvtav1" if self.ffmpeg_version >= SVT_AV1_PARAMS_VERSION.as_slice() => {
                arguments.extend(["-svtav1-params:0".to_owned(), SVT_AV1_OPTIONS.to_owned()]);
            }
            _ => {}
        }
        arguments
    }

    /// `GetEncoderParam` for the software encoders.
    fn preset_and_crf(&self, encoder: &str, default_preset: EncoderPreset) -> Vec<String> {
        let preset = self.settings.encoder_preset.unwrap_or(default_preset);
        match encoder {
            "libx264" | "libx265" => {
                let (crf, fallback) = if encoder == "libx265" {
                    (self.settings.h265_crf, "28")
                } else {
                    (self.settings.h264_crf, "23")
                };
                let crf = if (0..=51).contains(&crf) {
                    crf.to_string()
                } else {
                    fallback.to_owned()
                };
                vec![
                    "-preset".to_owned(),
                    preset.x26x_name().to_owned(),
                    "-crf".to_owned(),
                    crf,
                ]
            }
            "libsvtav1" => words(&["-preset", preset.svt_av1_number()]),
            _ => Vec::new(),
        }
    }

    /// `GetVideoBitrateParam` for software encoders: x264 and x265 cap a
    /// CRF encode; others encode at the bit rate.
    fn bitrate(&self, encoder: &str) -> Vec<String> {
        let Some(bitrate) = self.job.output_video_bitrate else {
            return Vec::new();
        };
        let buffer = i64::from(bitrate)
            .saturating_mul(2)
            .min(i64::from(i32::MAX));
        match encoder {
            "libsvtav1" => vec![
                "-b:v".to_owned(),
                bitrate.to_string(),
                "-bufsize".to_owned(),
                buffer.to_string(),
            ],
            "libx264" | "libx265" => {
                vec![
                    "-maxrate".to_owned(),
                    bitrate.to_string(),
                    "-bufsize".to_owned(),
                    buffer.to_string(),
                ]
            }
            _ => vec![
                "-b:v".to_owned(),
                bitrate.to_string(),
                "-maxrate".to_owned(),
                bitrate.to_string(),
                "-bufsize".to_owned(),
                buffer.to_string(),
            ],
        }
    }

    /// `GetFramerateParam`: the requested rate, or the maximum when the
    /// source is faster.
    #[must_use]
    pub fn framerate(&self) -> Option<f64> {
        let request = &self.job.request;
        if let Some(rate) = request.framerate {
            return Some(f64::from(rate));
        }
        let maximum = request.max_framerate?;
        let content = self
            .job
            .video_stream
            .as_ref()
            .and_then(video_range::reference_frame_rate)?;
        (content > maximum).then_some(f64::from(maximum))
    }

    /// `ActualOutputVideoCodec` with h265 spelt hevc.
    fn target_codec(&self) -> String {
        let codec = self
            .job
            .actual_video_codec()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if codec == "h265" {
            "hevc".to_owned()
        } else {
            codec
        }
    }

    /// The requested profile as the encoder names it.
    fn profile(&self, encoder: &str, codec: &str) -> Option<String> {
        let requested = self
            .job
            .request
            .requested_profiles(codec)
            .into_iter()
            .next()?;
        let mut profile: String = requested
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>()
            .to_lowercase();
        let known: &[&str] = match codec {
            "h264" => &H264_PROFILES,
            "hevc" => &HEVC_PROFILES,
            "av1" => &AV1_PROFILES,
            _ => &[],
        };
        if !known.contains(&profile.as_str()) {
            return None;
        }
        // Only 8-bit HEVC is encoded; no encoder writes Extended.
        if profile.contains("main10")
            || profile.contains("mainstill")
            || profile.contains("extended")
        {
            profile = "main".to_owned();
        }
        if encoder != "libx264" && profile.contains("high10") {
            profile = "high".to_owned();
        }
        if encoder.contains("av1") && (profile.contains("high") || profile.contains("professional"))
        {
            profile = "main".to_owned();
        }
        // x264 writes neither constrained profile; Jellyfin also turns
        // its High 10 into High here.
        if encoder == "libx264" && profile.contains("baseline") {
            profile = "baseline".to_owned();
        }
        if encoder == "libx264" && profile.contains("high") {
            profile = "high".to_owned();
        }
        Some(profile)
    }

    /// `NormalizeTranscodingLevel` and the encoder's level option (x265
    /// takes none; SVT-AV1 its own numbering).
    fn level(&self, encoder: &str, codec: &str) -> Option<String> {
        let requested = self.job.request.requested_level(codec)?;
        let value: f64 = requested.parse().ok()?;
        let ceiling = match codec {
            "av1" => Some((15.0, "15")),
            "hevc" => Some((150.0, "150")),
            "h264" => Some((51.0, "51")),
            _ => None,
        };
        let level = match ceiling {
            Some((maximum, text)) if value < 0.0 || value >= maximum => text.to_owned(),
            _ => requested,
        };
        match encoder {
            "libx265" => None,
            "libsvtav1" => {
                let number: i32 = level.trim().parse().ok()?;
                Some((((2 + (number >> 2)) * 10) + (number & 3)).to_string())
            }
            _ => Some(level),
        }
    }

    /// `GetHlsVideoKeyFrameArguments` for software encoders: a keyframe
    /// at every segment start; SVT-AV1 sets the GOP instead.
    #[must_use]
    pub fn hls_key_frames(&self, encoder: &str, segment_length: i32) -> Vec<String> {
        let force = vec![
            "-force_key_frames:0".to_owned(),
            format!("expr:gte(t,n_forced*{segment_length})"),
        ];
        let gop = self
            .job
            .video_stream
            .as_ref()
            .and_then(|stream| stream.video.real_frame_rate)
            .map(|rate| {
                // `segmentLength * framerate` multiplies in single precision.
                #[expect(clippy::cast_precision_loss, reason = "a segment length in seconds")]
                let frames = f64::from(segment_length as f32 * rate).ceil();
                vec![
                    "-g:v:0".to_owned(),
                    frames.to_string(),
                    "-keyint_min:v:0".to_owned(),
                    frames.to_string(),
                ]
            })
            .unwrap_or_default();
        match encoder {
            "libsvtav1" => gop,
            "libx264" => {
                let mut arguments = force;
                // x264's scene cuts would move the forced keyframes.
                arguments.extend(["-sc_threshold:v:0".to_owned(), "0".to_owned()]);
                arguments
            }
            "libx265" => force,
            _ => {
                let mut arguments = force;
                arguments.extend(gop);
                arguments
            }
        }
    }

    /// `GetVideoProcessingFilterParam` with the software chain: frame
    /// rate, colour properties, deinterlacing, scaling and the pixel
    /// format, as one `-vf`.
    #[must_use]
    pub fn filters(&self) -> Vec<String> {
        let Some(stream) = &self.job.video_stream else {
            return Vec::new();
        };
        let main = self.main_filters(stream);
        match self.job.burnt_picture_subtitle() {
            Some(subtitle) => self.overlay_graph(stream, subtitle, &main),
            None => vec!["-vf".to_owned(), main.join(",")],
        }
    }

    /// `GetSwVidFilterChain`'s main filters, with the frame rate first.
    fn main_filters(&self, stream: &MediaStream) -> Vec<String> {
        let tone_map = self.tone_maps(stream);
        let mut filters = Vec::new();
        if let Some(rate) = self.framerate() {
            filters.push(format!("fps={rate}"));
        }
        if tone_map {
            filters.push(hdr_input_properties(stream).to_owned());
        } else {
            filters.push(SDR_PROPERTIES.to_owned());
        }
        if stream.video.is_interlaced {
            filters.push(self.deinterlace_filter(stream));
        }
        if let Some(scale) = self.scale_filter() {
            filters.push(scale);
        }
        if tone_map {
            filters.push(self.tonemapx_filter());
        } else {
            filters.push("format=yuv420p".to_owned());
        }
        if let Some(subtitles) = self.text_subtitles_filter() {
            filters.push(subtitles);
        }
        filters
    }

    /// `GetTextSubtitlesFilter`: `subtitles=` on the burnt-in text
    /// subtitle's file, with a sidecar's character set, the fonts folder
    /// and the progressive shift.
    fn text_subtitles_filter(&self) -> Option<String> {
        let job = self.job;
        let subtitle = job.burnt_text_subtitle()?;
        let Some(file) = &job.text_subtitle_file else {
            tracing::warn!("no file for the text subtitle to burn in");
            return None;
        };
        let mut filter = format!(
            "subtitles=f='{}'",
            escape_subtitle_filter_path(&file.path.to_string_lossy())
        );
        if subtitle.is_external
            && let Some(charset) = &file.charset
        {
            filter.push_str(&format!(":charenc={charset}"));
        }
        filter.push_str(&format!(
            ":fontsdir='{}'",
            escape_subtitle_filter_path(&file.fonts.to_string_lossy())
        ));
        if let Some(seconds) = job.subtitle_shift_seconds() {
            filter.push_str(&format!(",setpts=PTS -{seconds}/TB"));
        }
        Some(filter)
    }

    /// `-filter_complex` overlaying a picture subtitle (the second input's
    /// stream when it is a sidecar) on the processed video; nothing when
    /// the output size is unknown, as in Jellyfin.
    fn overlay_graph(
        &self,
        video: &MediaStream,
        subtitle: &MediaStream,
        main: &[String],
    ) -> Vec<String> {
        let request = &self.job.request;
        let swap = video
            .video
            .rotation
            .is_some_and(|rotation| rotation.abs() == 90);
        let (width, height) = if swap {
            (video.video.height, video.video.width)
        } else {
            (video.video.width, video.video.height)
        };
        let Some(scaling) = graphical_subtitle_scaling(
            (width, height),
            (subtitle.video.width, subtitle.video.height),
            (request.width, request.height),
            (request.max_width, request.max_height),
        ) else {
            return Vec::new();
        };
        let streams = &self.job.media_source.streams;
        let position =
            |stream: &MediaStream| file_position::file_position(streams, stream.index).unwrap_or(0);
        let graph = format!(
            "[{}:{}]{scaling}[sub];[0:{}]{}[main];[main][sub]overlay=eof_action=pass:repeatlast=0",
            u8::from(subtitle.is_external),
            position(subtitle),
            position(video),
            main.join(",")
        );
        vec!["-filter_complex".to_owned(), graph]
    }

    /// `GetNegativeMapArgsByFilters`: the video's own map is dropped when
    /// a filter graph makes the video.
    fn negative_map(&self, filters: &[String]) -> Vec<String> {
        match (&self.job.video_stream, filters.first()) {
            (Some(video), Some(first)) if first == "-filter_complex" => {
                let streams = &self.job.media_source.streams;
                let position = file_position::file_position(streams, video.index).unwrap_or(0);
                vec!["-map".to_owned(), format!("-0:{position}")]
            }
            _ => Vec::new(),
        }
    }

    /// `IsSwTonemapAvailable`: HDR of 10 bits or more, and an ffmpeg with
    /// `tonemapx` (Jellyfin's `EnableTonemapping` is for hardware only).
    fn tone_maps(&self, stream: &MediaStream) -> bool {
        let (range, _) = video_range::video_color_range(stream);
        self.job.tonemapx && video_color_bit_depth(stream) >= 10 && range == VideoRange::Hdr
    }

    /// The `tonemapx` filter to BT.709 in yuv420p (also what Dolby
    /// Vision reshaping needs).
    fn tonemapx_filter(&self) -> String {
        let tone = self.settings.tone_mapping;
        let mut filter = format!(
            "tonemapx=tonemap={}:desat={}:peak={}:t=bt709:m=bt709:p=bt709:format=yuv420p",
            tone.algorithm, tone.desat, tone.peak
        );
        if tone.param != 0.0 {
            filter.push_str(&format!(":param={}", tone.param));
        }
        if let Some(range) = tone.range {
            filter.push_str(&format!(":range={range}"));
        }
        filter
    }

    /// `GetSwDeinterlaceFilter`: double rate only up to 30 fps.
    fn deinterlace_filter(&self, stream: &MediaStream) -> String {
        let method = match self.settings.deinterlace_method {
            DeinterlaceMethod::Yadif => "yadif",
            DeinterlaceMethod::Bwdif => "bwdif",
        };
        let double_rate = self.settings.deinterlace_double_rate
            && video_range::reference_frame_rate(stream).is_some_and(|rate| rate <= 30.0);
        format!("{method}={}:-1:0", u8::from(double_rate))
    }

    /// `GetSwScaleFilter` (without 3D formats): expressions on ffmpeg's
    /// input size, so a rotated source needs nothing more.
    fn scale_filter(&self) -> Option<String> {
        let request = &self.job.request;
        let filter = match (
            request.width,
            request.height,
            request.max_width,
            request.max_height,
        ) {
            (Some(width), Some(height), _, _) => {
                format!("scale=trunc({width}/2)*2:trunc({height}/2)*2")
            }
            (_, _, Some(max_width), Some(max_height)) => format!(
                "scale=trunc(min(max(iw\\,ih*a)\\,min({max_width}\\,{max_height}*a))/2)*2:trunc(min(max(iw/a\\,ih)\\,min({max_width}/a\\,{max_height}))/2)*2"
            ),
            (Some(width), None, _, _) => format!("scale={width}:trunc(ow/a/2)*2"),
            (None, Some(height), _, _) => format!("scale=trunc(oh*a/2)*2:{height}"),
            (None, None, Some(max_width), None) => {
                format!("scale=trunc(min(max(iw\\,ih*a)\\,{max_width})/2)*2:trunc(ow/a/2)*2")
            }
            (None, None, None, Some(max_height)) => {
                format!("scale=trunc(oh*a/2)*2:min(max(iw/a\\,ih)\\,{max_height})")
            }
            (None, None, None, None) => return None,
        };
        Some(filter)
    }

    /// `DynamicHlsController.GetVideoArguments` (the `-map` options of
    /// subtitle overlays come with burn-in).
    #[must_use]
    pub fn hls(
        &self,
        segment_length: i32,
        event_playlist: bool,
        segment_container: &str,
    ) -> Vec<String> {
        let job = self.job;
        let Some(stream) = &job.video_stream else {
            return Vec::new();
        };
        if !job.is_video_request {
            return Vec::new();
        }
        let encoder = self.encoder();
        let mut arguments = vec!["-codec:v:0".to_owned(), encoder.clone()];
        let target = self.target_codec();
        let dovi_tag = if encoder == COPY && matches!(target.as_str(), "hevc" | "av1") {
            dolby_vision_tag(job, stream, &target)
        } else {
            None
        };
        if let Some(tag) = dovi_tag {
            arguments.extend(words(&["-tag:v:0", tag, "-strict", "-2"]));
        } else if target == "hevc" {
            // hvc1 rather than hev1.
            arguments.extend(words(&["-tag:v:0", "hvc1"]));
        }
        if encoder == COPY {
            let packing = if stream.video.nal_length_size.as_deref() == Some("0") {
                Packing::AsStored
            } else {
                Packing::AnnexB
            };
            arguments.extend(copy_bitstream_filter(job, stream, packing));
            arguments.push("-start_at_zero".to_owned());
        } else {
            let preset = if event_playlist {
                EncoderPreset::Superfast
            } else {
                EncoderPreset::Veryfast
            };
            arguments.extend(self.quality(&encoder, preset));
            arguments.extend(self.hls_key_frames(&encoder, segment_length));
            if encoder == "libx265" && self.ffmpeg_version < X265_BFRAMES_VERSION.as_slice() {
                arguments.extend(["-bf".to_owned(), "0".to_owned()]);
            }
            let filters = self.filters();
            let mut prefixed = self.negative_map(&filters);
            prefixed.append(&mut arguments);
            arguments = prefixed;
            arguments.extend(filters);
            // `-start_at_zero` for seeking with a subtitle stream chosen
            // (not for external picture subtitles).
            if let Some(subtitle) = &job.subtitle_stream
                && !(subtitle.is_external && !subtitle_format::is_text_subtitle_stream(subtitle))
            {
                arguments.push("-start_at_zero".to_owned());
            }
        }
        if event_playlist && segment_container.eq_ignore_ascii_case("ts") {
            arguments.extend(["-flags".to_owned(), "-global_header".to_owned()]);
        }
        arguments
    }

    /// `GetProgressiveVideoArguments` for `encoder` into `container`.
    #[must_use]
    pub fn progressive(
        &self,
        encoder: &str,
        container: &str,
        default_preset: EncoderPreset,
    ) -> Vec<String> {
        let job = self.job;
        let mut arguments = vec!["-codec:v:0".to_owned(), encoder.to_owned()];
        if job.request.enable_mpegts_m2ts_mode {
            arguments.extend(["-mpegts_m2ts_mode".to_owned(), "1".to_owned()]);
        }
        let timed = job.media_source.run_time_ticks.is_some();
        let copy_timestamps = timed && job.request.copy_timestamps;
        if encoder == COPY {
            if let Some(stream) = &job.video_stream {
                let annex_b = container.eq_ignore_ascii_case("ts")
                    && stream.video.nal_length_size.as_deref() != Some("0");
                let packing = if annex_b {
                    Packing::AnnexB
                } else {
                    Packing::AsStored
                };
                arguments.extend(copy_bitstream_filter(job, stream, packing));
            }
            if copy_timestamps {
                arguments.extend(words(&[
                    "-copyts",
                    "-avoid_negative_ts",
                    "disabled",
                    "-start_at_zero",
                ]));
            }
            if !timed {
                arguments.extend(words(&["-fflags", "+genpts"]));
            }
            return arguments;
        }
        arguments.extend(words(&["-force_key_frames", "expr:gte(t,n_forced*5)"]));
        let filters = self.filters();
        let mut prefixed = self.negative_map(&filters);
        prefixed.append(&mut arguments);
        arguments = prefixed;
        arguments.extend(filters);
        if copy_timestamps {
            arguments.extend(words(&["-copyts", "-avoid_negative_ts", "disabled"]));
            let external_picture = job.subtitle_stream.as_ref().is_some_and(|subtitle| {
                subtitle.is_external && !subtitle_format::is_text_subtitle_stream(subtitle)
            });
            if !external_picture {
                arguments.push("-start_at_zero".to_owned());
            }
        }
        arguments.extend(self.quality(encoder, default_preset));
        arguments
    }
}

/// `GetGraphicalSubPreProcessFilters`: the subtitle picture scaled (and
/// padded when its shape differs) to the output size, from the video's
/// size, the subtitle's, and the requested size and ceilings; `None`
/// when the output size is unknown.
fn graphical_subtitle_scaling(
    video: (Option<i32>, Option<i32>),
    subtitle: (Option<i32>, Option<i32>),
    requested: (Option<i32>, Option<i32>),
    ceilings: (Option<i32>, Option<i32>),
) -> Option<String> {
    let (width, height) = fixed_output_size(video, requested, ceilings)?;
    if width <= 0 || height <= 0 {
        return None;
    }
    if let (Some(sub_width), Some(sub_height)) = subtitle
        && sub_width > 0
        && sub_height > 0
    {
        let video_ratio = f64::from(width) / f64::from(height);
        let subtitle_ratio = f64::from(sub_width) / f64::from(sub_height);
        if (video_ratio - subtitle_ratio).abs() < 0.01 {
            return Some(format!("scale,scale={width}:{height}:fast_bilinear"));
        }
    }
    Some(format!(
        "scale,scale=-1:{height}:fast_bilinear,crop,pad=max({width}\\,iw):max({height}\\,ih):(ow-iw)/2:(oh-ih)/2:black@0,crop={width}:{height}"
    ))
}

/// `GetFixedOutputSize`: the requested size, else the video's, held
/// within the ceilings (and 4096) and made even.
fn fixed_output_size(
    video: (Option<i32>, Option<i32>),
    requested: (Option<i32>, Option<i32>),
    ceilings: (Option<i32>, Option<i32>),
) -> Option<(i32, i32)> {
    let input_width = video.0.or(requested.0)?;
    let input_height = video.1.or(requested.1)?;
    let mut width = requested.0.unwrap_or(input_width);
    let mut height = requested.1.unwrap_or(input_height);
    let max_width = ceilings.0.unwrap_or(width).min(4096);
    let max_height = ceilings.1.unwrap_or(height).min(4096);
    if width > max_width || height > max_height {
        let scale = (f64::from(max_width) / f64::from(width))
            .min(f64::from(max_height) / f64::from(height));
        // `Convert.ToInt32` rounds half to even.
        #[expect(clippy::cast_possible_truncation, reason = "sizes within 4096")]
        let scaled = |value: i32| (f64::from(value) * scale).round_ties_even() as i32;
        width = max_width.min(scaled(width));
        height = max_height.min(scaled(height));
    }
    Some((2 * (width / 2), 2 * (height / 2)))
}

/// `EscapeSubtitleFilterPath` for a path handed to ffmpeg as one word:
/// slashes for backslashes, `\:` for colons, `'\\\''` for quotes. Jellyfin
/// also escapes double quotes, for its own command-line quoting, which a
/// word does not go through.
#[must_use]
pub fn escape_subtitle_filter_path(path: &str) -> String {
    path.replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "'\\\\\\''")
}

/// `GetInputHdrParam`: the source's HDR properties, for `tonemapx`.
fn hdr_input_properties(stream: &MediaStream) -> &'static str {
    if stream
        .video
        .color_transfer
        .as_deref()
        .is_some_and(|transfer| transfer.eq_ignore_ascii_case("arib-std-b67"))
    {
        "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc"
    } else {
        "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc"
    }
}

/// `GetVideoColorBitDepth`: the stream's bit depth, else its pixel
/// format's (8 for others).
#[must_use]
pub fn video_color_bit_depth(stream: &MediaStream) -> i32 {
    if let Some(depth) = stream.bit_depth {
        return depth;
    }
    let format = stream
        .video
        .pixel_format
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match format.as_str() {
        "yuv420p10le" | "yuv422p10le" | "yuv444p10le" => 10,
        "yuv420p12le" | "yuv422p12le" | "yuv444p12le" => 12,
        _ => 8,
    }
}

/// How a copied video's packets are packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Packing {
    /// Annex B start codes (HLS and MPEG-TS from length-prefixed packets).
    AnnexB,
    /// As the source stores them.
    AsStored,
}

/// `GetBitStreamArgs` for a copied video: Annex B where asked, and the
/// dynamic HDR metadata removal planned for the client. Jellyfin applies
/// the removal only with Annex B; we apply it to every copy that needs it
/// (the copy decision counted on it).
fn copy_bitstream_filter(job: &EncodingJob, stream: &MediaStream, packing: Packing) -> Vec<String> {
    let codec = stream
        .codec
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let annex_b = |filter: &'static str| (packing == Packing::AnnexB).then_some(filter);
    let mut filters: Vec<&str> = Vec::new();
    if codec.contains("264") || codec.contains("avc") {
        filters.extend(annex_b("h264_mp4toannexb"));
    } else {
        if codec.contains("265") || codec.contains("hevc") {
            filters.extend(annex_b("hevc_mp4toannexb"));
        }
        let removal = HdrMetadataRemoval::plan(&job.request, stream);
        filters.extend(removal.filter(stream, job.bitstream_options));
    }
    if filters.is_empty() {
        return Vec::new();
    }
    vec!["-bsf:v".to_owned(), filters.join(",")]
}

/// The tag of a copied Dolby Vision stream for a Dolby Vision client
/// (`-tag:v:0` with `-strict -2`), when the metadata stays.
fn dolby_vision_tag(job: &EncodingJob, stream: &MediaStream, codec: &str) -> Option<&'static str> {
    let requested = job.request.requested_range_types(codec);
    let client_dovi = requested
        .iter()
        .any(|kind| kind.eq_ignore_ascii_case(VideoRangeType::Dovi.as_str()));
    let (_, range_type) = video_range::video_color_range(stream);
    let removal = HdrMetadataRemoval::plan(&job.request, stream);
    let dovi_removed =
        removal == HdrMetadataRemoval::Dovi && removal.possible(stream, job.bitstream_options);
    if !client_dovi || !is_dovi(range_type) || dovi_removed {
        return None;
    }
    if codec == "av1" {
        Some("dav1")
    } else if range_type == VideoRangeType::DoviWithHlg {
        // hvc1 for profile 8.4, as Dolby's own samples (Safari checks tags).
        Some("hvc1")
    } else {
        Some("dvh1")
    }
}

/// `IsDovi`.
fn is_dovi(range_type: VideoRangeType) -> bool {
    matches!(
        range_type,
        VideoRangeType::Dovi
            | VideoRangeType::DoviWithHdr10
            | VideoRangeType::DoviWithHlg
            | VideoRangeType::DoviWithSdr
            | VideoRangeType::DoviWithEl
            | VideoRangeType::DoviWithHdr10Plus
            | VideoRangeType::DoviWithElHdr10Plus
            | VideoRangeType::DoviInvalid
    )
}

#[cfg(test)]
mod tests {
    use super::fixed_output_size;
    use super::graphical_subtitle_scaling;

    #[test]
    fn picture_subtitle_scaling() {
        assert_eq!(
            graphical_subtitle_scaling(
                (Some(3840), Some(2160)),
                (Some(1920), Some(1080)),
                (None, None),
                (Some(1920), None)
            )
            .as_deref(),
            Some("scale,scale=1920:1080:fast_bilinear"),
            "a 1080p PGS on 2160p video scaled to the 1080p output"
        );
        assert_eq!(
            graphical_subtitle_scaling(
                (Some(1440), Some(1080)),
                (Some(1920), Some(1080)),
                (None, None),
                (None, None)
            )
            .as_deref(),
            Some(
                "scale,scale=-1:1080:fast_bilinear,crop,pad=max(1440\\,iw):max(1080\\,ih):(ow-iw)/2:(oh-ih)/2:black@0,crop=1440:1080"
            ),
            "another shape is padded and cropped"
        );
        assert_eq!(
            graphical_subtitle_scaling((None, None), (None, None), (None, None), (None, None)),
            None,
            "no size, no overlay (Jellyfin then draws nothing)"
        );
    }

    #[test]
    fn output_sizes() {
        assert_eq!(
            fixed_output_size((Some(1921), Some(1081)), (None, None), (None, None)),
            Some((1920, 1080))
        );
        assert_eq!(
            fixed_output_size((Some(7680), Some(4320)), (None, None), (None, None)),
            Some((4096, 2304)),
            "never past 4096"
        );
        assert_eq!(
            fixed_output_size((Some(1920), Some(1080)), (Some(1280), None), (None, None)),
            Some((1280, 1080)),
            "a requested width alone keeps the height, as in Jellyfin"
        );
    }
}
