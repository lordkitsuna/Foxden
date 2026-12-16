//! Audio arguments as Jellyfin's `EncodingHelper` and
//! `DynamicHlsController` build them, and the downmix filters run through
//! jellyfin-ffmpeg (skipped when it is not installed here).

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::EncodingJob;
use foxden_media::EncodingRequest;
use foxden_media::MediaSource;
use foxden_media::audio_arguments;
use foxden_media::audio_arguments::AudioArguments;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::down_mix_algorithm::DownMixAlgorithm;
use foxden_media::encoding_job::EncoderOptions;
use foxden_media::encoding_job::TranscodePermissions;
use foxden_media::transcoding_job::TranscodingJobKind;

const DAVE750_5_1: &str =
    "pan=stereo|c0=0.5*c2+0.707*c0+0.707*c4+0.5*c3|c1=0.5*c2+0.707*c1+0.707*c5+0.5*c3";
const FFMPEG_VERSION: [u32; 3] = [7, 1, 4];

fn audio_stream(codec: &str, channels: i32, layout: Option<&str>) -> MediaStream {
    let mut audio = MediaStream::new(1, MediaStreamType::Audio);
    audio.codec = Some(codec.to_owned());
    audio.audio.channels = Some(channels);
    audio.audio.channel_layout = layout.map(str::to_owned);
    audio.audio.sample_rate = Some(48_000);
    audio.bit_rate = Some(640_000);
    audio
}

fn video_stream() -> MediaStream {
    let mut video = MediaStream::new(0, MediaStreamType::Video);
    video.codec = Some("h264".to_owned());
    video.profile = Some("High".to_owned());
    video.level = Some(40.0);
    video.video.width = Some(1920);
    video.video.height = Some(1080);
    video
}

struct Case {
    audio: MediaStream,
    audio_codec: &'static str,
    max_channels: Option<i32>,
    video: bool,
    kind: TranscodingJobKind,
}

impl Case {
    fn new(audio: MediaStream, audio_codec: &'static str, max_channels: Option<i32>) -> Self {
        Self {
            audio,
            audio_codec,
            max_channels,
            video: true,
            kind: TranscodingJobKind::Hls,
        }
    }

    fn job(&self) -> EncodingJob {
        let mut source = MediaSource::new("abc".to_owned());
        source.container = Some("mkv".to_owned());
        source.run_time_ticks = Some(600_000_000);
        source.streams = if self.video {
            vec![video_stream(), self.audio.clone()]
        } else {
            vec![self.audio.clone()]
        };
        let mut request = EncodingRequest::new(ItemId::from_uuid(uuid::Uuid::from_u128(1)));
        request.video_codec = Some("h264".to_owned());
        request.audio_codec = Some(self.audio_codec.to_owned());
        request.max_audio_channels = self.max_channels;
        let permissions = TranscodePermissions {
            video: true,
            audio: true,
        };
        EncodingJob::new(
            request,
            source,
            self.video,
            self.kind,
            "m3u8",
            permissions,
            EncoderOptions::default(),
        )
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

fn arguments(job: &EncodingJob, settings: AudioEncodingSettings) -> AudioArguments<'_> {
    AudioArguments {
        job,
        settings,
        ffmpeg_version: &FFMPEG_VERSION,
    }
}

fn with(down_mix: DownMixAlgorithm) -> AudioEncodingSettings {
    AudioEncodingSettings {
        down_mix,
        ..AudioEncodingSettings::default()
    }
}

#[test]
fn hls_video_audio() {
    let job = Case::new(audio_stream("ac3", 6, Some("5.1")), "aac", Some(2)).job();
    assert_eq!(job.output_audio_channels, Some(2));
    assert_eq!(job.output_audio_bitrate, Some(256_000));
    let dave = arguments(&job, AudioEncodingSettings::default()).hls();
    let expected = format!("-codec:a:0 aac -ab 256000 -af {DAVE750_5_1},volume=2");
    assert_eq!(dave, words(&expected), "the filter mixes, so no -ac");
    let plain = arguments(&job, with(DownMixAlgorithm::None)).hls();
    assert_eq!(plain, words("-codec:a:0 aac -ac 2 -ab 256000 -af volume=2"));
    let unity = AudioEncodingSettings {
        down_mix_boost: 1.0,
        ..with(DownMixAlgorithm::None)
    };
    assert_eq!(
        arguments(&job, unity).hls(),
        words("-codec:a:0 aac -ac 2 -ab 256000")
    );

    let surround = Case::new(audio_stream("dts", 6, Some("5.1")), "aac", None).job();
    assert_eq!(
        arguments(&surround, AudioEncodingSettings::default()).hls(),
        words("-codec:a:0 aac -ac 6 -ab 640000"),
        "no downmix for 5.1 out"
    );
}

#[test]
fn hls_copies_and_audio_only() {
    let job = Case::new(audio_stream("aac", 2, Some("stereo")), "aac", None).job();
    assert!(job.copies_audio());
    assert_eq!(
        arguments(&job, AudioEncodingSettings::default()).hls(),
        words("-codec:a:0 copy")
    );

    let mut music = Case::new(audio_stream("flac", 6, Some("5.1")), "aac", Some(2));
    music.video = false;
    let job = music.job();
    assert_eq!(
        arguments(&job, AudioEncodingSettings::default()).hls(),
        words("-vn -acodec aac -ab 256000 -ac 2"),
        "Jellyfin adds no downmix filter to audio-only HLS"
    );
}

#[test]
fn progressive_audio() {
    let mut case = Case::new(audio_stream("ac3", 6, Some("5.1")), "aac", Some(2));
    case.kind = TranscodingJobKind::Progressive;
    let job = case.job();
    let expected = format!("-codec:a:0 aac -ab 256000 -af {DAVE750_5_1},volume=2");
    assert_eq!(
        arguments(&job, AudioEncodingSettings::default()).progressive_video(),
        words(&expected)
    );

    case.video = false;
    case.audio_codec = "mp3";
    let job = case.job();
    let vbr = AudioEncodingSettings {
        enable_audio_vbr: true,
        ..AudioEncodingSettings::default()
    };
    assert_eq!(
        arguments(&job, vbr).progressive_audio(),
        words("-abr:a 1 -b:a 256000 -ac 2 -acodec libmp3lame"),
        "128 kb/s a channel is above lame's VBR range"
    );
    let vbr = |encoder, bitrate| {
        audio_arguments::vbr_parameters(encoder, bitrate, 2).map(|words| words.join(" "))
    };
    assert_eq!(vbr("libmp3lame", 160_000).as_deref(), Some("-qscale:a 4"));
    assert_eq!(
        vbr("libmp3lame", 96_000).as_deref(),
        Some("-abr:a 1 -b:a 96000"),
        "48 kb/s is not above 48"
    );
    assert_eq!(vbr("libvorbis", 192_000).as_deref(), Some("-qscale:a 6"));
    assert_eq!(vbr("libfdk_aac", 128_000).as_deref(), Some("-vbr:a 4"));
    assert_eq!(vbr("aac", 128_000), None);
}

#[test]
fn channel_rules() {
    let channels = |stream: MediaStream, codec: &'static str, kind: TranscodingJobKind| {
        let mut case = Case::new(stream, codec, None);
        case.kind = kind;
        case.job().output_audio_channels
    };
    let hls = TranscodingJobKind::Hls;
    let progressive = TranscodingJobKind::Progressive;
    assert_eq!(
        channels(audio_stream("ac3", 5, None), "aac", hls),
        Some(6),
        "5 becomes 5.1"
    );
    assert_eq!(
        channels(audio_stream("ac3", 5, None), "aac", progressive),
        Some(5)
    );
    assert_eq!(channels(audio_stream("ac3", 4, None), "aac", hls), Some(2));
    assert_eq!(
        channels(audio_stream("truehd", 7, None), "aac", hls),
        Some(8)
    );
    assert_eq!(
        channels(audio_stream("truehd", 8, None), "mp3", hls),
        Some(2),
        "lame's limit"
    );
    assert_eq!(
        channels(audio_stream("truehd", 8, None), "ac3", progressive),
        Some(6)
    );
}

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// Jellyfin's table: algorithm, layout, channels.
const TABLE: [(DownMixAlgorithm, &str, i32); 15] = [
    (DownMixAlgorithm::Dave750, "5.1", 6),
    (DownMixAlgorithm::Dave750, "7.1", 8),
    (DownMixAlgorithm::NightmodeDialogue, "5.1", 6),
    (DownMixAlgorithm::NightmodeDialogue, "7.1", 8),
    (DownMixAlgorithm::Rfc7845, "3.0", 3),
    (DownMixAlgorithm::Rfc7845, "quad", 4),
    (DownMixAlgorithm::Rfc7845, "5.0", 5),
    (DownMixAlgorithm::Rfc7845, "5.1", 6),
    (DownMixAlgorithm::Rfc7845, "6.1", 7),
    (DownMixAlgorithm::Rfc7845, "7.1", 8),
    (DownMixAlgorithm::Ac4, "3.0", 3),
    (DownMixAlgorithm::Ac4, "5.0", 5),
    (DownMixAlgorithm::Ac4, "5.1", 6),
    (DownMixAlgorithm::Ac4, "7.0", 7),
    (DownMixAlgorithm::Ac4, "7.1", 8),
];

/// The levels `filter` gives: `pan` stages and `volume`, evaluated as
/// ffmpeg should (a channel the input lacks fails the test).
fn evaluate(filter: &str, input: &[f64]) -> Vec<f64> {
    let mut levels = input.to_vec();
    for stage in filter.split(',') {
        if let Some(volume) = stage.strip_prefix("volume=") {
            let volume: f64 = volume.parse().expect("volume");
            levels = levels.iter().map(|level| level * volume).collect();
            continue;
        }
        let spec = stage.strip_prefix("pan=").expect("a pan stage");
        let mut mixed = Vec::new();
        for definition in spec.split('|').skip(1) {
            let (_, expression) = definition.split_once('=').expect("cN=...");
            let mut sum = 0.0;
            for term in expression.split('+') {
                let (gain, channel) = match term.split_once("*c") {
                    Some((gain, channel)) => (gain.parse::<f64>().expect("gain"), channel),
                    None => (1.0, &term[1..]),
                };
                let channel: usize = channel.parse().expect("channel");
                let level = levels
                    .get(channel)
                    .unwrap_or_else(|| panic!("{stage}: no c{channel}"));
                sum += gain * level;
            }
            mixed.push(sum);
        }
        levels = mixed;
    }
    levels
}

/// Mixes a `layout` input whose channel n holds the level (n+1)/100 with
/// `filter` and returns the first output sample's levels.
fn mix(ffmpeg: &Path, layout: &str, count: i32, filter: &str) -> Vec<f64> {
    let levels: Vec<String> = (1..=count)
        .map(|level| format!("{}", f64::from(level) / 100.0))
        .collect();
    let input = format!(
        "aevalsrc=exprs={}:channel_layout={layout}:sample_rate=48000:duration=0.1",
        levels.join("|")
    );
    let output = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &input,
            "-af",
            filter,
        ])
        .args(["-c:a", "pcm_f32le", "-f", "f32le", "-"])
        .output()
        .expect("ffmpeg runs");
    assert!(output.status.success(), "{layout}: {filter}");
    let (samples, _) = output.stdout.as_chunks::<4>();
    let mut first = Vec::new();
    for sample in samples.iter().take(2) {
        first.push(f64::from(f32::from_le_bytes(*sample)));
    }
    first
}

/// Every filter of Jellyfin's table mixes a matching input to stereo.
#[test]
fn down_mix_filters_run() {
    let Some(ffmpeg) = ffmpeg() else { return };
    for (algorithm, layout, count) in TABLE {
        let mut case = Case::new(audio_stream("ac3", count, Some(layout)), "aac", Some(2));
        case.kind = TranscodingJobKind::Progressive;
        let job = case.job();
        let audio = arguments(&job, with(algorithm)).progressive_video();
        assert!(
            audio.iter().any(|word| word.starts_with("pan=")),
            "{algorithm:?} {layout}: {audio:?}"
        );
        let position = audio.iter().position(|word| word == "-af").expect("-af");
        let filter = &audio[position + 1];
        let input: Vec<f64> = (1..=count).map(|level| f64::from(level) / 100.0).collect();
        let expected = evaluate(filter, &input);
        assert_eq!(expected.len(), 2, "{algorithm:?} {layout}: stereo");
        let mixed = mix(&ffmpeg, layout, count, filter);
        assert_eq!(mixed.len(), 2, "{algorithm:?} {layout}");
        for (got, wanted) in mixed.iter().zip(&expected) {
            assert!(
                (got - wanted).abs() < 1e-4,
                "{algorithm:?} {layout}: {mixed:?} vs {expected:?}"
            );
        }
    }
}
