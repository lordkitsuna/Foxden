//! `CommandLine`: whole ffmpeg argument lists for software transcodes as
//! Jellyfin builds them: the input options (`GetInputModifier`: probing,
//! seeking, read rate, input flags), inputs (`GetInputArgument`, external
//! audio seeked alongside), stream maps (`GetMapArgs`), threads, and the
//! HLS (`DynamicHlsController.GetCommandLineArguments`) and progressive
//! (`GetProgressiveVideoFullCommandLine`,
//! `GetProgressiveAudioFullCommandLine`) command lines. Disc folders,
//! remote inputs' headers, burn-in and hardware are not handled here.

use std::path::Path;

use foxden_core::MediaStream;
use foxden_core::ticks;

use crate::audio_arguments::AudioArguments;
use crate::audio_arguments::AudioEncodingSettings;
use crate::device_profile::EncodingContext;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::encoder_preset::EncoderPreset;
use crate::encoding_job::COPY;
use crate::encoding_job::EncodingJob;
use crate::file_position;
use crate::media_source::MediaProtocol;
use crate::subtitle_format;
use crate::transcoding_job::TranscodingJobKind;
use crate::video_arguments::VideoArguments;
use crate::video_encoding_settings::VideoEncodingSettings;

/// Containers whose MP4 output needs `-movflags` (`_mp4ContainerNames`).
const MP4_CONTAINERS: [&str; 6] = ["mp4", "m4a", "m4p", "m4b", "m4r", "m4v"];
/// The first ffmpeg with `-readrate` and `-hls_segment_options`.
const FFMPEG_5: [u32; 1] = [5];
/// The first ffmpeg with `-readrate_catchup`.
const FFMPEG_8: [u32; 1] = [8];

/// A sidecar picture subtitle's input: the `.idx` beside a VobSub `.sub`.
fn subtitle_input_path(path: &str) -> String {
    let as_path = std::path::Path::new(path);
    let is_sub = as_path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("sub"));
    let index = as_path.with_extension("idx");
    if is_sub && index.exists() {
        index.to_string_lossy().into_owned()
    } else {
        path.to_owned()
    }
}

/// What the command lines read from the configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscodeSettings {
    pub audio: AudioEncodingSettings,
    pub video: VideoEncodingSettings,
    /// `FFmpeg:analyzeduration` (startup configuration).
    pub analyze_duration: Option<String>,
    /// `FFmpeg:probesize`.
    pub probe_size: Option<String>,
    /// `EncodingThreadCount`; 0 or less lets ffmpeg choose.
    pub encoding_thread_count: i32,
    pub max_muxing_queue_size: i32,
    pub enable_segment_deletion: bool,
}

impl Default for TranscodeSettings {
    /// Jellyfin's defaults (with Dave750, ADR 0011).
    fn default() -> Self {
        Self {
            audio: AudioEncodingSettings::default(),
            video: VideoEncodingSettings::default(),
            analyze_duration: Some("200M".to_owned()),
            probe_size: Some("1G".to_owned()),
            encoding_thread_count: -1,
            max_muxing_queue_size: 2048,
            enable_segment_deletion: false,
        }
    }
}

/// Where and how an HLS job writes.
#[derive(Debug, Clone, Copy)]
pub struct HlsOutput<'a> {
    /// The playlist; segments are `<stem><n><ext>` beside it.
    pub playlist: &'a Path,
    pub segment_length: i32,
    pub event_playlist: bool,
    pub start_number: i64,
}

/// One segment-parallel worker's part of an HLS encode (ADR 0024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkOutput {
    /// Where its first segment starts, and where its last ends (none: at
    /// the end of the stream).
    pub start_ticks: i64,
    pub end_ticks: Option<i64>,
    pub threads: usize,
    /// Whether it writes the playlist and fMP4 header the client reads.
    pub files: ChunkFiles,
}

/// Which playlist and fMP4 header a worker writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkFiles {
    /// The group's own (its first chunk).
    Shared,
    /// Its own, named after its first segment, beside them.
    Own,
}

/// The command lines of one job.
#[derive(Debug, Clone, Copy)]
pub struct CommandLine<'a> {
    pub job: &'a EncodingJob,
    pub settings: &'a TranscodeSettings,
    pub ffmpeg_version: &'a [u32],
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

/// `TimeSpan.ToString("hh:mm:ss.fff")`, with whole hours past a day
/// (Jellyfin's `hh` wraps at 24).
fn time_parameter(ticks: i64) -> String {
    let milliseconds = ticks / 10_000;
    let (hours, rest) = (milliseconds / 3_600_000, milliseconds % 3_600_000);
    let (minutes, rest) = (rest / 60_000, rest % 60_000);
    let (seconds, millis) = (rest / 1000, rest % 1000);
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

/// `GetSegmentFileExtension`'s container: `ts` unless one is given.
fn segment_container(job: &EncodingJob) -> String {
    job.request
        .segment_container
        .clone()
        .filter(|container| !container.trim().is_empty())
        .unwrap_or_else(|| "ts".to_owned())
}

/// `-hls_segment_type` and, for fMP4, the header's name.
fn segment_type(fmp4: bool, stem: &str, container: &str) -> Vec<String> {
    if fmp4 {
        vec![
            "fmp4".to_owned(),
            "-hls_fmp4_init_filename".to_owned(),
            format!("{stem}-1.{container}"),
        ]
    } else {
        vec!["mpegts".to_owned()]
    }
}

impl CommandLine<'_> {
    fn video(&self) -> VideoArguments<'_> {
        VideoArguments {
            job: self.job,
            settings: self.settings.video,
            ffmpeg_version: self.ffmpeg_version,
        }
    }

    fn audio(&self) -> AudioArguments<'_> {
        AudioArguments {
            job: self.job,
            settings: self.settings.audio,
            ffmpeg_version: self.ffmpeg_version,
        }
    }

    /// `GetNumberOfThreads`: the request's core limit or the setting,
    /// at most the processors here; 0 lets ffmpeg choose.
    #[must_use]
    pub fn threads(&self) -> usize {
        let threads = self
            .job
            .request
            .cpu_core_limit
            .unwrap_or(self.settings.encoding_thread_count);
        let Ok(threads) = usize::try_from(threads) else {
            return 0;
        };
        let processors = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        threads.min(processors)
    }

    /// `GetFastSeekCommandLineParameter`: `-ss` to the request's start
    /// (half a second later for HLS remuxes, so ffmpeg lands on the
    /// keyframe; never within 5 s of the end), and `-noaccurate_seek` for
    /// fMP4 HLS encodes.
    #[must_use]
    pub fn fast_seek(&self, segment_container: Option<&str>) -> Vec<String> {
        let job = self.job;
        let start = job.request.start_time_ticks.unwrap_or(0);
        if start <= 0 {
            return Vec::new();
        }
        let hls = job.transcoding == TranscodingJobKind::Hls;
        let mut seek = if job.is_video_request && hls && job.copies_video() {
            start.saturating_add(ticks::PER_SECOND / 2)
        } else {
            start
        };
        let runtime = job.media_source.run_time_ticks.unwrap_or(0);
        if runtime > 0 {
            seek = seek.clamp(0, (runtime - 5 * ticks::PER_SECOND).max(0));
        }
        let mut arguments = vec!["-ss".to_owned(), time_parameter(seek)];
        let segments_ts =
            segment_container.is_none_or(|container| container.eq_ignore_ascii_case("ts"));
        let wtv = job
            .media_source
            .container
            .as_deref()
            .is_some_and(|container| container.eq_ignore_ascii_case("wtv"));
        if job.is_video_request && !wtv && !segments_ts && hls && !job.breaks_on_non_key_frames() {
            arguments.push("-noaccurate_seek".to_owned());
        }
        arguments
    }

    /// `-analyzeduration` and `-probesize` from the startup configuration.
    fn probe_options(&self) -> Vec<String> {
        let mut arguments = Vec::new();
        if let Some(duration) = &self.settings.analyze_duration {
            arguments.extend(["-analyzeduration".to_owned(), duration.clone()]);
        }
        if let Some(size) = &self.settings.probe_size {
            arguments.extend(["-probesize".to_owned(), size.clone()]);
        }
        arguments
    }

    /// `GetInputModifier` for local files.
    #[must_use]
    pub fn input_modifier(&self, segment_container: Option<&str>) -> Vec<String> {
        let job = self.job;
        let mut arguments = self.probe_options();
        arguments.extend(self.fast_seek(segment_container));
        let container = job
            .media_source
            .container
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(container.as_str(), "wtv" | "wma" | "asf") {
            // `InputAudioSync`: stutter on these containers otherwise.
            arguments.extend(words(&["-async", "1"]));
        }
        let copies_video = job.copies_video();
        if self.settings.enable_segment_deletion
            && job.video_stream.is_some()
            && job.transcoding == TranscodingJobKind::Hls
            && copies_video
            && self.ffmpeg_version >= FFMPEG_5.as_slice()
        {
            // A fast drive would let a stream copy finish before the
            // segment cleaner has anything to clean.
            arguments.extend(words(&["-readrate", "10"]));
            if self.ffmpeg_version >= FFMPEG_8.as_slice() {
                arguments.extend(words(&["-readrate_catchup", "1000"]));
            }
        }
        if copies_video {
            arguments.extend(words(&["-fflags", "+genpts"]));
        }
        arguments
    }

    /// `GetInputArgument`: the file (after the canvas size of a burnt-in
    /// picture subtitle), a sidecar picture subtitle being burnt in, then
    /// an external audio file, each seeked the same way.
    #[must_use]
    pub fn inputs(&self, segment_container: Option<&str>) -> Vec<String> {
        let job = self.job;
        let path = job.media_source.path.clone().unwrap_or_default();
        let canvas = self.canvas_size();
        let mut arguments = canvas.clone();
        match job.media_source.protocol {
            MediaProtocol::File => arguments.extend(["-i".to_owned(), format!("file:{path}")]),
            _ => arguments.extend(remote_input(path)),
        }
        if let Some(subtitle) = job.burnt_picture_subtitle()
            && subtitle.is_external
        {
            arguments.extend(self.probe_options());
            arguments.extend(self.fast_seek(segment_container));
            arguments.extend(canvas);
            let path = subtitle_input_path(subtitle.path.as_deref().unwrap_or_default());
            arguments.extend(["-i".to_owned(), format!("file:{path}")]);
        }
        if let Some(audio) = &job.audio_stream
            && audio.is_external
        {
            arguments.extend(self.fast_seek(segment_container));
            let path = audio.path.clone().unwrap_or_default();
            if Path::new(&path).is_absolute() {
                arguments.extend(["-i".to_owned(), format!("file:{path}")]);
            } else {
                arguments.extend(remote_input(path));
            }
        }
        arguments
    }

    /// `GetGraphicalSubCanvasSize`: the burnt-in picture subtitle's size
    /// (DVB subtitles keep their fixed 720x576).
    fn canvas_size(&self) -> Vec<String> {
        match self.job.burnt_picture_subtitle() {
            Some(subtitle)
                if !subtitle
                    .codec
                    .as_deref()
                    .is_some_and(|codec| codec.eq_ignore_ascii_case("dvbsub")) =>
            {
                match (subtitle.video.width, subtitle.video.height) {
                    (Some(width), Some(height)) if width > 0 && height > 0 => {
                        vec!["-canvas_size".to_owned(), format!("{width}x{height}")]
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// The stream's position in its own file.
    fn position(&self, stream: &MediaStream) -> usize {
        file_position::file_position(&self.job.media_source.streams, stream.index).unwrap_or(0)
    }

    /// `GetMapArgs`.
    #[must_use]
    pub fn map(&self) -> Vec<String> {
        let job = self.job;
        let (video, audio) = (&job.video_stream, &job.audio_stream);
        if video.is_none() && audio.is_none() {
            return if job.is_video_request {
                words(&["-sn"])
            } else {
                Vec::new()
            };
        }
        if video.as_ref().is_some_and(|stream| stream.index == -1) {
            return words(&["-sn"]);
        }
        if audio.as_ref().is_some_and(|stream| stream.index == -1) {
            return if job.is_video_request {
                words(&["-sn"])
            } else {
                Vec::new()
            };
        }
        let mut arguments = Vec::new();
        match video {
            Some(stream) => {
                arguments.extend(["-map".to_owned(), format!("0:{}", self.position(stream))])
            }
            None => arguments.push("-vn".to_owned()),
        }
        let external_picture = job
            .burnt_picture_subtitle()
            .is_some_and(|subtitle| subtitle.is_external);
        match audio {
            // External audio follows a burnt-in sidecar picture subtitle.
            Some(stream) if stream.is_external => {
                let input = if external_picture { 2 } else { 1 };
                arguments.extend([
                    "-map".to_owned(),
                    format!("{input}:{}", self.position(stream)),
                ]);
            }
            Some(stream) => {
                arguments.extend(["-map".to_owned(), format!("0:{}", self.position(stream))])
            }
            None => arguments.extend(words(&["-map", "-0:a"])),
        }
        let method = job.request.subtitle_method;
        match &job.subtitle_stream {
            None => arguments.extend(words(&["-map", "-0:s"])),
            Some(_) if method == SubtitleDeliveryMethod::Hls => {
                arguments.extend(words(&["-map", "-0:s"]))
            }
            Some(stream) if method == SubtitleDeliveryMethod::Embed => {
                arguments.extend(["-map".to_owned(), format!("0:{}", self.position(stream))]);
            }
            Some(stream)
                if stream.is_external && !subtitle_format::is_text_subtitle_stream(stream) =>
            {
                arguments.extend(["-map".to_owned(), format!("1:{}", self.position(stream))]);
                arguments.push("-sn".to_owned());
            }
            Some(_) => {}
        }
        arguments
    }

    /// `DynamicHlsController.GetCommandLineArguments` (it ignores
    /// `BreakOnNonKeyFrames`).
    #[must_use]
    pub fn hls(&self, output: HlsOutput<'_>) -> Vec<String> {
        let mut job = self.job.clone();
        job.request.break_on_non_key_frames = false;
        let line = CommandLine { job: &job, ..*self };
        line.hls_unbroken(output)
    }

    fn hls_unbroken(&self, output: HlsOutput<'_>) -> Vec<String> {
        let job = self.job;
        let container = segment_container(job);
        let mut arguments = self.input_modifier(Some(&container));
        arguments.extend(self.inputs(Some(&container)));
        arguments.extend(words(&[
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
        ]));
        arguments.push(self.threads().to_string());
        if job.is_video_request {
            arguments.extend(self.map());
        }
        arguments.extend(self.video().hls(
            output.segment_length,
            output.event_playlist,
            &container,
        ));
        arguments.extend(self.audio().hls());
        arguments.extend(self.hls_muxer(output, &container));
        arguments
    }

    /// A segment-parallel worker's command (ADR 0024): the HLS command
    /// from `chunk.start_ticks` (an exact seek, so that chunks meet on the
    /// segment grid), ending at `chunk.end_ticks` (`-to`, in the source's
    /// time, as `-copyts` keeps it), with its own thread count and, unless
    /// it is the group's first, its own playlist and fMP4 header. x265
    /// gets the thread count as its pool size too (`pools`): it would
    /// otherwise build a pool of every core in each worker.
    #[must_use]
    pub fn hls_chunk(&self, output: HlsOutput<'_>, chunk: ChunkOutput) -> Vec<String> {
        let mut job = self.job.clone();
        job.request.start_time_ticks = (chunk.start_ticks > 0).then_some(chunk.start_ticks);
        let line = CommandLine { job: &job, ..*self };
        let words = line.hls(output);
        let own_playlist = output
            .playlist
            .with_extension(format!("chunk{}.m3u8", output.start_number));
        let last = words.len().saturating_sub(1);
        let mut arguments = Vec::with_capacity(words.len() + 2);
        let mut previous: Option<String> = None;
        for (position, word) in words.into_iter().enumerate() {
            match previous.as_deref() {
                // The playlist, the last word; segments keep its stem.
                _ if position == last && chunk.files == ChunkFiles::Own => {
                    arguments.push(own_playlist.to_string_lossy().into_owned());
                }
                Some("-threads") => arguments.push(chunk.threads.to_string()),
                // x265 builds its thread pool from the cores, not -threads.
                Some(flag) if flag.starts_with("-x265-params") => {
                    arguments.push(format!("{word}:pools={}", chunk.threads));
                }
                Some("-hls_fmp4_init_filename") if chunk.files == ChunkFiles::Own => {
                    let stem = word.strip_suffix(".mp4").unwrap_or(&word);
                    arguments.push(format!("{stem}-chunk{}.mp4", output.start_number));
                }
                _ if word == "-noaccurate_seek" => {}
                // The HLS muxer does not pass `-avoid_negative_ts` on to
                // the MPEG-TS segments, which then move the first chunk
                // (decode times below zero from B-frames and audio
                // priming) two frames later than the chunks after it,
                // overlapping them. fMP4 segments keep the times.
                Some("-hls_segment_type") if word == "mpegts" => {
                    arguments.push(word.clone());
                    arguments.extend([
                        self.segment_options_flag().to_owned(),
                        "avoid_negative_ts=disabled".to_owned(),
                    ]);
                }
                _ if word == "-copyts" => {
                    if let Some(end) = chunk.end_ticks {
                        arguments.extend(["-to".to_owned(), time_parameter(end)]);
                    }
                    // A copied stream (audio) would otherwise start at the
                    // keyframe before the seek, repeating the end of the
                    // chunk before: the exact seek trims only what is
                    // decoded.
                    arguments.extend(["-copypriorss".to_owned(), "0".to_owned()]);
                    arguments.push(word.clone());
                }
                _ => arguments.push(word.clone()),
            }
            previous = Some(word);
        }
        arguments
    }

    /// The HLS muxer's options: segments named `<stem><n>.<container>`
    /// beside the playlist, the fMP4 header `<stem>-1.mp4`.
    fn hls_muxer(&self, output: HlsOutput<'_>, container: &str) -> Vec<String> {
        let job = self.job;
        let directory = output.playlist.parent().unwrap_or_else(|| Path::new(""));
        let stem = output
            .playlist
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let segments = directory.join(format!("{stem}%d.{container}"));
        let queue = self.settings.max_muxing_queue_size.max(128);
        let mut arguments = words(&[
            "-copyts",
            "-avoid_negative_ts",
            "disabled",
            "-max_muxing_queue_size",
        ]);
        arguments.push(queue.to_string());
        arguments.extend(words(&["-f", "hls", "-max_delay", "5000000", "-hls_time"]));
        arguments.push(output.segment_length.to_string());
        let fmp4 = container.eq_ignore_ascii_case("mp4");
        arguments.push("-hls_segment_type".to_owned());
        arguments.extend(segment_type(fmp4, &stem, container));
        arguments.extend(["-start_number".to_owned(), output.start_number.to_string()]);
        if output.event_playlist {
            arguments.extend(["-hls_base_url".to_owned(), format!("hls/{stem}/")]);
        }
        arguments.extend([
            "-hls_segment_filename".to_owned(),
            segments.to_string_lossy().into_owned(),
        ]);
        let playlist_type = if output.event_playlist {
            "event"
        } else {
            "vod"
        };
        arguments.extend(words(&[
            "-hls_playlist_type",
            playlist_type,
            "-hls_list_size",
            "0",
        ]));
        if fmp4 && job.video_stream.is_some() && job.is_video_request {
            // Audio's initial delay goes into the fragments' decode times.
            arguments.extend([
                self.segment_options_flag().to_owned(),
                "movflags=+frag_discont".to_owned(),
            ]);
        }
        arguments.extend([
            "-y".to_owned(),
            output.playlist.to_string_lossy().into_owned(),
        ]);
        arguments
    }

    /// The HLS muxer's option for its segments' muxer options.
    fn segment_options_flag(&self) -> &'static str {
        if self.ffmpeg_version < FFMPEG_5.as_slice() {
            "-hls_ts_options"
        } else {
            "-hls_segment_options"
        }
    }

    /// `GetProgressiveVideoFullCommandLine` into `output`.
    #[must_use]
    pub fn progressive_video(&self, output: &Path, default_preset: EncoderPreset) -> Vec<String> {
        let job = self.job;
        let encoder = self.video().encoder();
        let container = output
            .extension()
            .map(|extension| extension.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut arguments = self.input_modifier(None);
        arguments.extend(self.inputs(None));
        arguments.extend(self.map());
        arguments.extend(
            self.video()
                .progressive(&encoder, &container, default_preset),
        );
        arguments.extend(words(&[
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-threads",
        ]));
        arguments.push(self.threads().to_string());
        arguments.extend(self.audio().progressive_video());
        arguments.extend(self.subtitle_embedding());
        if container.eq_ignore_ascii_case("mp4")
            && job.request.context == EncodingContext::Streaming
        {
            arguments.extend(words(&[
                "-f",
                "mp4",
                "-movflags",
                "frag_keyframe+empty_moov+delay_moov",
            ]));
        }
        arguments.extend(["-y".to_owned(), output.to_string_lossy().into_owned()]);
        arguments
    }

    /// `GetSubtitleEmbedArguments`.
    fn subtitle_embedding(&self) -> Vec<String> {
        let job = self.job;
        let Some(stream) = &job.subtitle_stream else {
            return Vec::new();
        };
        if job.request.subtitle_method != SubtitleDeliveryMethod::Embed {
            return Vec::new();
        }
        let format = job.request.subtitle_codec.as_deref().and_then(|codecs| {
            codecs
                .split(',')
                .map(str::trim)
                .find(|codec| !codec.is_empty())
        });
        let codec = match format {
            Some(format)
                if !stream
                    .codec
                    .as_deref()
                    .is_some_and(|codec| codec.eq_ignore_ascii_case(format)) =>
            {
                format.to_owned()
            }
            _ => COPY.to_owned(),
        };
        vec![
            "-codec:s:0".to_owned(),
            codec,
            "-disposition:s:0".to_owned(),
            "default".to_owned(),
        ]
    }

    /// `GetProgressiveAudioFullCommandLine` into `output` of `container`.
    #[must_use]
    pub fn progressive_audio(&self, output: &Path, container: &str) -> Vec<String> {
        let mut arguments = self.input_modifier(None);
        arguments.extend(self.inputs(None));
        arguments.push("-threads".to_owned());
        arguments.push(self.threads().to_string());
        arguments.push("-vn".to_owned());
        arguments.extend(self.audio().progressive_audio());
        if MP4_CONTAINERS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(container))
        {
            arguments.extend(words(&["-movflags", "empty_moov+delay_moov"]));
        }
        arguments.extend(words(&["-id3v2_version", "3", "-write_id3v1", "1", "-y"]));
        arguments.push(output.to_string_lossy().into_owned());
        arguments
    }
}

/// The protocols a remote input (an HLS playlist from rustpiped, a live
/// stream) may open, its segments and keys included: without the list a
/// playlist could make ffmpeg read local files (`file:`) or other
/// protocols.
const REMOTE_PROTOCOLS: &str = "http,https,tcp,tls,crypto,hls,httpproxy";

/// How long a remote input may give no data before ffmpeg gives up on
/// the read, in microseconds (`-rw_timeout`): 30 seconds. Without it a
/// server that stops answering holds the job, and its ffmpeg, forever.
const REMOTE_READ_TIMEOUT: &str = "30000000";

/// `-i url`, limited to [`REMOTE_PROTOCOLS`] and [`REMOTE_READ_TIMEOUT`].
fn remote_input(url: String) -> [String; 6] {
    [
        "-rw_timeout".to_owned(),
        REMOTE_READ_TIMEOUT.to_owned(),
        "-protocol_whitelist".to_owned(),
        REMOTE_PROTOCOLS.to_owned(),
        "-i".to_owned(),
        url,
    ]
}
