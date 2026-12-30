//! `EncodingJob`: the state of a streaming request against a media source
//! (`StreamingHelpers.GetStreamingState` with `EncodingHelper`'s
//! `AttachMediaSourceInfo`, `TryStreamCopy` and output parameters) as far
//! as deciding copies and describing the output needs.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_os::Confinement;
use foxden_os::Priority;
use uuid::Uuid;

use crate::assumed_encoders::AssumedEncoders;
use crate::audio_arguments;
use crate::bitstream_options::BitstreamOptions;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::encoding_bitrates;
use crate::encoding_request;
use crate::encoding_request::EncodingRequest;
use crate::media_source::MediaProtocol;
use crate::media_source::MediaSource;
use crate::resolution_limit::BitrateFacts;
use crate::resolution_limit::ResolutionLimit;
use crate::stream_copy;
use crate::stream_copy::VideoCopyContext;
use crate::subtitle_format;
use crate::transcoding_job::TranscodingJobKind;
use crate::video_range;

/// The codec name that means "copy the stream".
pub const COPY: &str = "copy";
/// Audio codecs moved last when the source has six channels or more.
const MULTICHANNEL_SHIFTED: [&str; 2] = ["dts", "truehd"];
/// Audio codecs moved last for fewer channels.
const STEREO_SHIFTED: [&str; 2] = ["ac3", "eac3"];

/// Which transcodes the user may cause (`EnableVideoPlaybackTranscoding`,
/// `EnableAudioPlaybackTranscoding`); without them streams are copied
/// whatever the client supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscodePermissions {
    pub video: bool,
    pub audio: bool,
}

/// Which video codecs the server may encode to (`EncodingOptions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EncoderOptions {
    pub allow_hevc_encoding: bool,
    pub allow_av1_encoding: bool,
    /// What the ffmpeg found can remove from copies (none without one).
    pub bitstream_options: BitstreamOptions,
    /// The ffmpeg found tone maps in software (`tonemapx`).
    pub tonemapx: bool,
}

impl EncoderOptions {
    /// Whether the server may encode video to `codec`: HEVC and AV1 only
    /// when the administrator allows them.
    #[must_use]
    pub fn allows_video(&self, codec: &str) -> bool {
        let is = |names: &[&str]| names.iter().any(|name| name.eq_ignore_ascii_case(codec));
        if is(&["hevc", "h265"]) {
            return self.allow_hevc_encoding;
        }
        if is(&["av1"]) {
            return self.allow_av1_encoding;
        }
        true
    }
}

/// A text subtitle being burnt in, as the caller found it before ffmpeg
/// starts (`GetSubtitleFilePath`, `GetSubtitleFileCharacterSet`,
/// `GetAttachmentFolderPath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSubtitleFile {
    /// The file `subtitles=` reads: the cached track or the sidecar.
    pub path: PathBuf,
    /// A sidecar's character set (`charenc`).
    pub charset: Option<String>,
    /// The media source's attachment folder (`fontsdir`).
    pub fonts: PathBuf,
}

/// A streaming request's job state.
#[derive(Debug, Clone)]
pub struct EncodingJob {
    /// The request after normalisation (first codecs, ceilings).
    pub request: EncodingRequest,
    pub media_source: MediaSource,
    pub is_video_request: bool,
    /// `TranscodingType`.
    pub transcoding: TranscodingJobKind,
    pub video_stream: Option<MediaStream>,
    pub audio_stream: Option<MediaStream>,
    pub subtitle_stream: Option<MediaStream>,
    pub supported_video_codecs: Vec<String>,
    pub supported_audio_codecs: Vec<String>,
    /// "copy" or the codec to encode to.
    pub output_video_codec: Option<String>,
    pub output_audio_codec: Option<String>,
    pub output_video_bitrate: Option<i32>,
    pub output_audio_bitrate: Option<i32>,
    pub output_audio_channels: Option<i32>,
    /// What the ffmpeg found can remove from a video copy.
    pub bitstream_options: BitstreamOptions,
    /// The ffmpeg found tone maps in software (`tonemapx`).
    pub tonemapx: bool,
    /// The text subtitle burnt in, once the caller has found its file.
    pub text_subtitle_file: Option<TextSubtitleFile>,
}

impl EncodingJob {
    /// The item whose file the job reads: the media source's, which is
    /// another version's item when one is played (ADR 0080), else the
    /// requested item.
    #[must_use]
    pub fn source_item_id(&self) -> ItemId {
        Uuid::parse_str(&self.media_source.id).map_or(self.request.item_id, ItemId::from_uuid)
    }

    /// The job for `request` on `media_source`; `url_extension` is the
    /// requested URL's extension (".m3u8"), which infers missing codecs.
    #[must_use]
    pub fn new(
        mut request: EncodingRequest,
        media_source: MediaSource,
        is_video_request: bool,
        transcoding: TranscodingJobKind,
        url_extension: &str,
        permissions: TranscodePermissions,
        encoders: EncoderOptions,
    ) -> Self {
        if request.audio_codec.as_deref().is_none_or(str::is_empty) {
            request.audio_codec = Some(infer_audio_codec(url_extension).to_owned());
        }
        let mut supported_video_codecs = if is_video_request {
            request
                .video_codec
                .as_deref()
                .map(encoding_request::split_list)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut supported_audio_codecs = request
            .audio_codec
            .as_deref()
            .map(encoding_request::split_list)
            .unwrap_or_default();
        let (video_stream, audio_stream, subtitle_stream) = select_streams(
            &mut request,
            &media_source.streams,
            is_video_request,
            url_extension,
        );
        normalize_subtitle_embed(&mut request, subtitle_stream.as_ref());
        shift_audio_codecs(&mut supported_audio_codecs, audio_stream.as_ref());
        shift_video_codecs(&mut supported_video_codecs, encoders);
        // `AttachMediaSourceInfo`: the first codec that can be encoded,
        // else the first.
        use crate::stream_builder::TranscoderSupport;
        let encodable = supported_audio_codecs
            .iter()
            .find(|codec| AssumedEncoders.can_encode_to_audio_codec(codec));
        if let Some(codec) = encodable.or(supported_audio_codecs.first()) {
            request.audio_codec = Some(codec.clone());
        }
        if let Some(first) = supported_video_codecs.first() {
            request.video_codec = Some(first.clone());
        }
        let mut job = Self {
            request,
            media_source,
            is_video_request,
            transcoding,
            video_stream,
            audio_stream,
            subtitle_stream,
            supported_video_codecs,
            supported_audio_codecs,
            output_video_codec: None,
            output_audio_codec: None,
            output_video_bitrate: None,
            output_audio_bitrate: None,
            output_audio_channels: None,
            bitstream_options: encoders.bitstream_options,
            tonemapx: encoders.tonemapx,
            text_subtitle_file: None,
        };
        job.decide(permissions);
        job
    }

    /// Output codecs, copies and bit rates (`GetStreamingState`).
    fn decide(&mut self, permissions: TranscodePermissions) {
        self.set_output_audio(self.request.audio_codec.clone());
        if !self.is_video_request {
            // Jellyfin copies only for video requests (`TryStreamCopy`
            // runs for them alone), so audio HLS re-encodes even a
            // matching codec; audio that fits is copied here too (ADR
            // 0019), as for video requests.
            self.decide_audio_copy(permissions);
            return;
        }
        self.output_video_codec = self.request.video_codec.clone();
        self.output_video_bitrate = Some(encoding_bitrates::video_bitrate(
            &self.request,
            self.video_stream.as_ref(),
            self.output_video_codec.as_deref().unwrap_or_default(),
        ));
        let context = VideoCopyContext {
            supported_codecs: &self.supported_video_codecs,
            subtitle_method: self.request.subtitle_method,
            input_container: self.media_source.container.as_deref(),
            bitstream_options: self.bitstream_options,
        };
        let copy_video = self
            .video_stream
            .as_ref()
            .is_some_and(|stream| stream_copy::can_copy_video(&self.request, stream, context));
        if copy_video || !permissions.video {
            self.output_video_codec = Some(COPY.to_owned());
        }
        if !self.copies_video()
            && let Some(bitrate) = self.output_video_bitrate
        {
            self.limit_resolution(bitrate);
        }
        self.decide_audio_copy(permissions);
        self.avoid_encoding_to_source_codec();
    }

    /// The output audio codec with its channels and bit rate (the
    /// source's for a lossless codec).
    fn set_output_audio(&mut self, codec: Option<String>) {
        let name = codec.as_deref().unwrap_or_default();
        self.output_audio_channels = self.audio_channels(name);
        self.output_audio_bitrate = Some(match &self.audio_stream {
            Some(stream) if audio_arguments::LOSSLESS_AUDIO.contains(&name) => {
                stream.bit_rate.unwrap_or(0)
            }
            Some(stream) => encoding_bitrates::audio_bitrate(
                self.request.audio_bit_rate,
                name,
                stream,
                self.output_audio_channels,
            ),
            None => 0,
        });
        self.output_audio_codec = codec;
    }

    /// `GetStreamingState`'s last step for video requests: audio encoded
    /// to its own codec (not copied, as its channels or bit rate do not
    /// fit) goes to the first requested codec that is not lossless and
    /// can be encoded, so 6-channel FLAC asked for as `flac,aac` with at
    /// most 2 channels becomes 2-channel AAC. Unlike Jellyfin, channels
    /// and bit rate follow the new codec (Jellyfin keeps the source's bit
    /// rate the lossless rule set), and without such a codec the job
    /// keeps its own (Jellyfin's becomes none).
    fn avoid_encoding_to_source_codec(&mut self) {
        use crate::stream_builder::TranscoderSupport;

        if self.copies_audio() {
            return;
        }
        let (Some(stream), Some(output)) = (&self.audio_stream, &self.output_audio_codec) else {
            return;
        };
        if !stream
            .codec
            .as_deref()
            .is_some_and(|codec| codec.eq_ignore_ascii_case(output))
        {
            return;
        }
        let replacement = self.supported_audio_codecs.iter().find(|codec| {
            !audio_arguments::LOSSLESS_AUDIO.contains(&codec.as_str())
                && AssumedEncoders.can_encode_to_audio_codec(codec)
        });
        if let Some(codec) = replacement.filter(|codec| *codec != output).cloned() {
            self.set_output_audio(Some(codec));
        }
    }

    /// `GetStreamingState` for a video encode: a request naming no size
    /// whose bit rate is at least the source's keeps the source's size;
    /// otherwise `ResolutionNormalizer` lowers the ceilings to the bit
    /// rate.
    fn limit_resolution(&mut self, bitrate: i32) {
        let request = &self.request;
        let size_requested = request.width.is_some()
            || request.height.is_some()
            || request.max_width.is_some()
            || request.max_height.is_some();
        let stream = self.video_stream.as_ref();
        if !size_requested
            && let Some(stream) = stream
            && let (Some(requested), Some(source)) = (request.video_bit_rate, stream.bit_rate)
            && requested >= source
        {
            if stream.video.width.is_some() || stream.video.height.is_some() {
                self.request.max_width = stream.video.width;
                self.request.max_height = stream.video.height;
            }
            return;
        }
        let codec = self.output_video_codec.clone().unwrap_or_default();
        let limit = ResolutionLimit {
            max_width: request.max_width,
            max_height: request.max_height,
        };
        let limit = limit.normalize(BitrateFacts {
            input: stream.and_then(|stream| stream.bit_rate),
            output: bitrate,
            h264_equivalent: encoding_bitrates::scale_bitrate(bitrate, &codec, "h264"),
            target_framerate: self.target_framerate(),
        });
        self.request.max_width = limit.max_width;
        self.request.max_height = limit.max_height;
    }

    /// `TryStreamCopy`'s audio half: copy what fits the request, or
    /// anything for a user without audio transcoding rights.
    fn decide_audio_copy(&mut self, permissions: TranscodePermissions) {
        let copy_audio = self.audio_stream.as_ref().is_some_and(|stream| {
            stream_copy::can_copy_audio(&self.request, stream, &self.supported_audio_codecs)
        });
        if copy_audio || !permissions.audio {
            self.output_audio_codec = Some(COPY.to_owned());
        }
    }

    /// `GetNumAudioChannelsParam`: the request's channels within the
    /// source's; for an encode (judged by the requested codec, before any
    /// copy is decided) also within the encoder's limit and
    /// `TranscodingMaxAudioChannels`, and for HLS only 1, 2, 6 or 8.
    fn audio_channels(&self, codec: &str) -> Option<i32> {
        let stream = self.audio_stream.as_ref()?;
        let requested = self.request.requested_audio_channels(codec);
        let mut channels = match stream.audio.channels.filter(|channels| *channels > 0) {
            Some(input) => Some(requested.map_or(input, |requested| input.min(requested))),
            None => requested,
        };
        if codec.eq_ignore_ascii_case(COPY) {
            return channels;
        }
        let limit = audio_arguments::encoder_channel_limit(&audio_arguments::audio_encoder(codec));
        channels = Some(channels.map_or(limit, |channels| channels.min(limit)));
        if let (Some(maximum), Some(current)) =
            (self.request.transcoding_max_audio_channels, channels)
            && maximum < current
        {
            channels = Some(maximum);
        }
        if self.transcoding != TranscodingJobKind::Progressive
            && let Some(current) = channels
            && ((current > 2 && current < 6) || current == 7)
        {
            // Apple's HLS rules: ffmpeg adds an LFE to 5 and 7 channels.
            channels = Some(match current {
                5 => 6,
                7 => 8,
                _ => 2,
            });
        }
        channels
    }

    /// `OutputAudioSampleRate`: the source's for static streams and
    /// copies, else the requested one.
    #[must_use]
    pub fn output_audio_sample_rate(&self) -> Option<i32> {
        if self.request.is_static || self.copies_audio() {
            return self
                .audio_stream
                .as_ref()
                .and_then(|stream| stream.audio.sample_rate);
        }
        self.request.audio_sample_rate
    }

    /// `EnableBreakOnNonKeyFrames` for a copied video (no live streams).
    #[must_use]
    pub fn breaks_on_non_key_frames(&self) -> bool {
        self.transcoding != TranscodingJobKind::Progressive && self.request.break_on_non_key_frames
    }

    /// Whether the video is copied.
    #[must_use]
    pub fn copies_video(&self) -> bool {
        self.output_video_codec
            .as_deref()
            .is_some_and(|codec| codec.eq_ignore_ascii_case(COPY))
    }

    /// `ShouldEncodeSubtitle`: the subtitle is burnt into the video.
    #[must_use]
    pub fn encodes_subtitle(&self) -> bool {
        self.request.subtitle_method == SubtitleDeliveryMethod::Encode
            || (self.request.always_burn_in_subtitle_when_transcoding && !self.copies_video())
    }

    /// How this job's ffmpeg is confined (`foxden_os::Confinement`): it
    /// may read the folders of the files it takes in (the media, a
    /// sidecar subtitle or audio file, the subtitle and fonts burnt in)
    /// and write `output_folder`; TCP only when the media is a URL, and
    /// then only to the web's ports and the ones its URLs name.
    #[must_use]
    pub fn confinement(&self, ffmpeg: &Path, output_folder: &Path) -> Confinement {
        let mut confinement =
            Confinement::for_program(ffmpeg, Priority::Normal).write(output_folder);
        match (&self.media_source.protocol, &self.media_source.path) {
            (MediaProtocol::File, Some(path)) => {
                confinement = confinement.read_folder_of(Path::new(path));
            }
            (_, path) => {
                // rustpiped's HLS has its audio separate, a URL too.
                let audio = self
                    .audio_stream
                    .as_ref()
                    .filter(|stream| stream.is_external)
                    .and_then(|stream| stream.path.as_deref());
                let urls: Vec<&str> = path.as_deref().into_iter().chain(audio).collect();
                confinement = confinement.with_network(&urls);
            }
        }
        let sidecars = [self.burnt_picture_subtitle(), self.audio_stream.as_ref()];
        for stream in sidecars.into_iter().flatten() {
            if stream.is_external
                && let Some(path) = &stream.path
            {
                confinement = confinement.read_folder_of(Path::new(path));
            }
        }
        if let Some(subtitle) = &self.text_subtitle_file {
            confinement = confinement
                .read_folder_of(&subtitle.path)
                .read(subtitle.fonts.clone());
        }
        confinement
    }

    /// The picture subtitle burnt into the video, if any.
    #[must_use]
    pub fn burnt_picture_subtitle(&self) -> Option<&MediaStream> {
        let subtitle = self.subtitle_stream.as_ref()?;
        (self.encodes_subtitle() && !subtitle_format::is_text_subtitle_stream(subtitle))
            .then_some(subtitle)
    }

    /// The text subtitle burnt in, if any (its file comes from the caller).
    #[must_use]
    pub fn burnt_text_subtitle(&self) -> Option<&MediaStream> {
        let subtitle = self.subtitle_stream.as_ref()?;
        (self.encodes_subtitle() && subtitle_format::is_text_subtitle_stream(subtitle))
            .then_some(subtitle)
    }

    /// The seconds burnt-in text subtitles are shifted by
    /// (`setpts`/`asetpts`): the start, rounded half to even, for
    /// progressive streams that do not copy timestamps; none otherwise.
    #[must_use]
    pub fn subtitle_shift_seconds(&self) -> Option<i64> {
        let copies_timestamps =
            self.request.copy_timestamps || self.transcoding != TranscodingJobKind::Progressive;
        if copies_timestamps {
            return None;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "TimeSpan.TotalSeconds is a double"
        )]
        let seconds = self.request.start_time_ticks.unwrap_or(0) as f64 / 10_000_000.0;
        #[expect(clippy::cast_possible_truncation, reason = "Math.Round of seconds")]
        let rounded = seconds.round_ties_even() as i64;
        Some(rounded)
    }

    /// Whether the audio is copied.
    #[must_use]
    pub fn copies_audio(&self) -> bool {
        self.output_audio_codec
            .as_deref()
            .is_some_and(|codec| codec.eq_ignore_ascii_case(COPY))
    }

    /// `ActualOutputVideoCodec`: the source's when copied.
    #[must_use]
    pub fn actual_video_codec(&self) -> Option<&str> {
        let stream = self.video_stream.as_ref()?;
        if self.copies_video() {
            stream.codec.as_deref()
        } else {
            self.output_video_codec.as_deref()
        }
    }

    /// `ActualOutputAudioCodec`: the source's when copied.
    #[must_use]
    pub fn actual_audio_codec(&self) -> Option<&str> {
        let stream = self.audio_stream.as_ref()?;
        if self.copies_audio() {
            stream.codec.as_deref()
        } else {
            self.output_audio_codec.as_deref()
        }
    }

    /// `OutputWidth` and `OutputHeight`: the source resized within the
    /// request's ceilings (`DrawingUtils.Resize`).
    #[must_use]
    pub fn output_size(&self) -> Option<(i32, i32)> {
        let video = &self.video_stream.as_ref()?.video;
        let (Some(width), Some(height)) = (video.width, video.height) else {
            return self
                .request
                .max_width
                .or(self.request.width)
                .zip(self.request.max_height.or(self.request.height));
        };
        Some(resize(
            (width, height),
            (self.request.width, self.request.height),
            (self.request.max_width, self.request.max_height),
        ))
    }

    /// `TargetFramerate`: the source's for copies.
    #[must_use]
    pub fn target_framerate(&self) -> Option<f32> {
        if self.request.is_static || self.copies_video() {
            return self
                .video_stream
                .as_ref()
                .and_then(video_range::reference_frame_rate);
        }
        self.request.max_framerate.or(self.request.framerate)
    }

    /// `TotalOutputBitrate`.
    #[must_use]
    pub fn total_output_bitrate(&self) -> i32 {
        self.output_audio_bitrate
            .unwrap_or(0)
            .saturating_add(self.output_video_bitrate.unwrap_or(0))
    }
}

/// `NormalizeSubtitleEmbed`: DVB subtitles asked to be embedded are burnt
/// in instead (converted for the output container they end up in the
/// wrong place, Jellyfin says).
fn normalize_subtitle_embed(request: &mut EncodingRequest, subtitle: Option<&MediaStream>) {
    let is_dvb = subtitle
        .and_then(|stream| stream.codec.as_deref())
        .is_some_and(|codec| codec.eq_ignore_ascii_case("dvbsub"));
    if is_dvb && request.subtitle_method == SubtitleDeliveryMethod::Embed {
        request.subtitle_method = SubtitleDeliveryMethod::Encode;
    }
}

/// `AttachMediaSourceInfo`'s stream choice; for video requests the
/// missing video codec is inferred and sizes become ceilings
/// (`EnforceResolutionLimit`).
fn select_streams(
    request: &mut EncodingRequest,
    streams: &[MediaStream],
    is_video_request: bool,
    url_extension: &str,
) -> (
    Option<MediaStream>,
    Option<MediaStream>,
    Option<MediaStream>,
) {
    if !is_video_request {
        return (
            None,
            media_stream(streams, None, MediaStreamType::Audio, true),
            None,
        );
    }
    if request.video_codec.as_deref().is_none_or(str::is_empty) {
        request.video_codec = Some(infer_video_codec(url_extension).to_owned());
    }
    request.max_width = request.max_width.or(request.width);
    request.max_height = request.max_height.or(request.height);
    request.width = None;
    request.height = None;
    (
        media_stream(
            streams,
            request.video_stream_index,
            MediaStreamType::Video,
            true,
        ),
        media_stream(
            streams,
            request.audio_stream_index,
            MediaStreamType::Audio,
            true,
        ),
        media_stream(
            streams,
            request.subtitle_stream_index,
            MediaStreamType::Subtitle,
            false,
        ),
    )
}

/// `InferAudioCodec` from the URL's extension.
fn infer_audio_codec(extension: &str) -> &str {
    match extension
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "" => "aac",
        "ogg" | "oga" | "ogv" | "webm" | "webma" => "opus",
        "m4a" | "m4b" | "mp4" | "mov" | "mkv" | "mka" => "aac",
        "ts" | "avi" | "flv" | "f4v" | "swf" => "mp3",
        _ => extension.trim_start_matches('.'),
    }
}

/// `InferVideoCodec` from the URL's extension.
fn infer_video_codec(extension: &str) -> &'static str {
    match extension
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "asf" => "wmv",
        "webm" => "vp8",
        "ogg" | "ogv" => "theora",
        "m3u8" | "ts" => "h264",
        _ => COPY,
    }
}

/// `GetMediaStream`: the stream at `index`, else (when allowed) the first
/// of its type; for audio the first with channels.
fn media_stream(
    streams: &[MediaStream],
    index: Option<i32>,
    kind: MediaStreamType,
    first_if_none: bool,
) -> Option<MediaStream> {
    let mut of_kind: Vec<&MediaStream> = streams
        .iter()
        .filter(|stream| stream.kind == kind)
        .collect();
    of_kind.sort_by_key(|stream| stream.index);
    if let Some(found) = index.and_then(|index| of_kind.iter().find(|stream| stream.index == index))
    {
        return Some((*found).clone());
    }
    if !first_if_none {
        return None;
    }
    if kind == MediaStreamType::Audio
        && let Some(found) = of_kind
            .iter()
            .find(|stream| stream.audio.channels.is_some_and(|channels| channels > 0))
    {
        return Some((*found).clone());
    }
    of_kind.first().map(|stream| (*stream).clone())
}

/// `ShiftAudioCodecsIfNeeded`: codecs HLS cannot use for this channel
/// count go last (unless every codec is one).
fn shift_audio_codecs(codecs: &mut Vec<String>, stream: Option<&MediaStream>) {
    let channels = stream.and_then(|stream| stream.audio.channels).unwrap_or(6);
    let shifted: &[&str] = if channels >= 6 {
        &MULTICHANNEL_SHIFTED
    } else {
        &STEREO_SHIFTED
    };
    shift_codecs(codecs, shifted);
}

/// `ShiftVideoCodecsIfNeeded`: codecs the server may not encode go last.
fn shift_video_codecs(codecs: &mut Vec<String>, encoders: EncoderOptions) {
    shift_codecs_where(codecs, |codec| !encoders.allows_video(codec));
}

fn shift_codecs(codecs: &mut Vec<String>, shifted: &[&str]) {
    shift_codecs_where(codecs, |codec| {
        shifted
            .iter()
            .any(|known| known.eq_ignore_ascii_case(codec))
    });
}

/// Moves the codecs at the front that `is_shifted` to the end, unless
/// every codec is one.
fn shift_codecs_where(codecs: &mut Vec<String>, is_shifted: impl Fn(&str) -> bool) {
    let is_shifted = |codec: &String| is_shifted(codec);
    if codecs.len() < 2 || codecs.iter().all(is_shifted) {
        return;
    }
    while codecs.first().is_some_and(is_shifted) {
        let first = codecs.remove(0);
        codecs.push(first);
    }
}

/// `DrawingUtils.Resize` on (width, height).
fn resize(
    size: (i32, i32),
    fixed: (Option<i32>, Option<i32>),
    max: (Option<i32>, Option<i32>),
) -> (i32, i32) {
    let given = |value: Option<i32>| value.filter(|value| *value > 0);
    let with_height = |(width, height): (i32, i32), new: i32| {
        (
            encoding_bitrates::round_half_even(
                f64::from(new) / f64::from(height.max(1)) * f64::from(width),
            ),
            new,
        )
    };
    let with_width = |(width, height): (i32, i32), new: i32| {
        (
            new,
            encoding_bitrates::round_half_even(
                f64::from(new) / f64::from(width.max(1)) * f64::from(height),
            ),
        )
    };
    let mut size = match (given(fixed.0), given(fixed.1)) {
        (Some(width), Some(height)) => (width, height),
        (None, Some(height)) => with_height(size, height),
        (Some(width), None) => with_width(size, width),
        (None, None) => size,
    };
    if let Some(max_height) = given(max.1).filter(|max| *max < size.1) {
        size = with_height(size, max_height);
    }
    if let Some(max_width) = given(max.0).filter(|max| *max < size.0) {
        size = with_width(size, max_width);
    }
    size
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::EncoderOptions;
    use super::EncodingJob;
    use super::TranscodePermissions;
    use crate::device_profile::SubtitleDeliveryMethod;
    use crate::encoding_request::EncodingRequest;
    use crate::media_source::MediaSource;
    use crate::transcoding_job::TranscodingJobKind;

    const ALLOWED: TranscodePermissions = TranscodePermissions {
        video: true,
        audio: true,
    };

    fn source() -> MediaSource {
        let mut source = MediaSource::new("abc".to_owned());
        source.container = Some("mkv".to_owned());
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = Some("hevc".to_owned());
        video.bit_rate = Some(10_000_000);
        video.video.width = Some(3840);
        video.video.height = Some(2160);
        video.video.average_frame_rate = Some(23.976);
        let mut truehd = MediaStream::new(1, MediaStreamType::Audio);
        truehd.codec = Some("truehd".to_owned());
        truehd.audio.channels = Some(8);
        let mut ac3 = MediaStream::new(2, MediaStreamType::Audio);
        ac3.codec = Some("ac3".to_owned());
        ac3.audio.channels = Some(6);
        ac3.bit_rate = Some(640_000);
        source.streams = vec![video, truehd, ac3];
        source
    }

    fn request(video: &str, audio: &str) -> EncodingRequest {
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        request.video_codec = Some(video.to_owned());
        request.audio_codec = Some(audio.to_owned());
        request
    }

    #[test]
    fn a_remux_copies_both() {
        let mut request = request("hevc,h264", "aac,ac3");
        request.audio_stream_index = Some(2);
        let job = EncodingJob::new(
            request,
            source(),
            true,
            TranscodingJobKind::Hls,
            ".m3u8",
            ALLOWED,
            EncoderOptions::default(),
        );
        assert!(job.copies_video() && job.copies_audio(), "{job:?}");
        assert_eq!(job.actual_video_codec(), Some("hevc"));
        assert_eq!(job.actual_audio_codec(), Some("ac3"));
        assert_eq!(job.output_size(), Some((3840, 2160)));
        assert_eq!(
            job.output_audio_bitrate,
            Some(640_000),
            "six channels of AAC, the first codec"
        );
    }

    #[test]
    fn the_first_audio_codec_that_can_be_encoded_is_taken() {
        let mut source = source();
        let mut stereo = MediaStream::new(3, MediaStreamType::Audio);
        stereo.codec = Some("mp3".to_owned());
        stereo.audio.channels = Some(2);
        source.streams.push(stereo);
        let job_for = |audio: &str| {
            let mut request = request("h264", audio);
            request.audio_stream_index = Some(3);
            EncodingJob::new(
                request,
                source.clone(),
                true,
                TranscodingJobKind::Hls,
                ".m3u8",
                ALLOWED,
                EncoderOptions::default(),
            )
        };
        let job = job_for("dts,aac");
        assert_eq!(
            job.request.audio_codec.as_deref(),
            Some("aac"),
            "no dts encoder by that name"
        );
        assert_eq!(job.actual_audio_codec(), Some("aac"));
        let job = job_for("vorbis,opus");
        assert_eq!(job.actual_audio_codec(), Some("opus"));
        let job = job_for("dts,eac3");
        assert_eq!(
            job.request.audio_codec.as_deref(),
            Some("dts"),
            "none can: the first"
        );
    }

    #[test]
    fn embedded_dvb_subtitles_are_burnt_in() {
        let mut source = source();
        let mut dvb = MediaStream::new(3, MediaStreamType::Subtitle);
        dvb.codec = Some("dvbsub".to_owned());
        source.streams.push(dvb);
        let mut request = request("hevc,h264", "aac,ac3");
        request.audio_stream_index = Some(2);
        request.subtitle_stream_index = Some(3);
        request.subtitle_method = SubtitleDeliveryMethod::Embed;
        let job = EncodingJob::new(
            request,
            source,
            true,
            TranscodingJobKind::Hls,
            ".m3u8",
            ALLOWED,
            EncoderOptions::default(),
        );
        assert_eq!(
            job.request.subtitle_method,
            SubtitleDeliveryMethod::Encode,
            "as NormalizeSubtitleEmbed"
        );
        assert!(job.encodes_subtitle(), "{job:?}");
        assert!(!job.copies_video(), "burning in needs the video encoded");
    }

    #[test]
    fn unsupported_audio_is_transcoded_unless_forbidden() {
        let request = request("hevc", "aac,ac3");
        let job = EncodingJob::new(
            request.clone(),
            source(),
            true,
            TranscodingJobKind::Hls,
            ".m3u8",
            ALLOWED,
            EncoderOptions::default(),
        );
        assert!(
            job.copies_video() && !job.copies_audio(),
            "TrueHD is not asked for"
        );
        let forbidden = TranscodePermissions {
            video: true,
            audio: false,
        };
        let job = EncodingJob::new(
            request,
            source(),
            true,
            TranscodingJobKind::Hls,
            ".m3u8",
            forbidden,
            EncoderOptions::default(),
        );
        assert!(job.copies_audio(), "the user may not transcode audio");
    }

    #[test]
    fn lossless_audio_that_cannot_be_copied_goes_to_a_lossy_codec() {
        let mut source = source();
        let mut flac = MediaStream::new(3, MediaStreamType::Audio);
        flac.codec = Some("flac".to_owned());
        flac.audio.channels = Some(6);
        flac.bit_rate = Some(2_000_000);
        source.streams.push(flac);
        let job_for = |max_channels: Option<i32>| {
            let mut request = request("hevc", "flac,aac");
            request.audio_stream_index = Some(3);
            request.transcoding_max_audio_channels = max_channels;
            EncodingJob::new(
                request,
                source.clone(),
                true,
                TranscodingJobKind::Hls,
                ".m3u8",
                ALLOWED,
                EncoderOptions::default(),
            )
        };
        let job = job_for(Some(2));
        assert_eq!(
            job.output_audio_codec.as_deref(),
            Some("aac"),
            "six channels do not fit two: not FLAC again"
        );
        assert_eq!(job.output_audio_channels, Some(2));
        assert_eq!(
            job.output_audio_bitrate,
            Some(256_000),
            "AAC's rate for two channels, not the FLAC source's"
        );
        assert!(job_for(None).copies_audio(), "FLAC fits: copied");
    }

    #[test]
    fn hevc_moves_behind_codecs_the_server_may_encode() {
        let job = EncodingJob::new(
            request("hevc,h264", "aac"),
            source(),
            true,
            TranscodingJobKind::Hls,
            ".m3u8",
            ALLOWED,
            EncoderOptions::default(),
        );
        assert_eq!(job.supported_video_codecs, ["h264", "hevc"]);
        assert_eq!(job.request.video_codec.as_deref(), Some("h264"));
        assert!(job.copies_video(), "HEVC is still in the list");
    }

    #[test]
    fn bitrate_scaling() {
        assert_eq!(
            crate::encoding_bitrates::scale_bitrate(400_000, "h264", "h264"),
            1_600_000
        );
        assert_eq!(
            crate::encoding_bitrates::scale_bitrate(8_000_000, "hevc", "h264"),
            13_333_333
        );
        assert_eq!(
            crate::encoding_bitrates::scale_bitrate(40_000_000, "hevc", "h264"),
            40_000_000
        );
    }
}
