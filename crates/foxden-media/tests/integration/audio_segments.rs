//! P17.7e: HLS segments whose audio `AudioSegments` encodes, each made
//! by its own source as each request makes it, joined and read back by
//! jellyfin-ffmpeg: the audio decodes to the source mixed and resampled
//! as ffmpeg does, without a gap at the joins, and with no more damage
//! than ffmpeg's own continuous encode; copied video keeps every packet.
//! Sources are made by jellyfin-ffmpeg; skipped without it.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_audio::AudioCodec;
use foxden_audio::PcmBuffer;
use foxden_audio::SignalComparison;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::audio_segments::AudioPlan;
use foxden_media::audio_transcode::AudioTarget;
use foxden_media::conformance_case;
use foxden_media::remux_source::RemuxSource;
use foxden_media::segment_plan::SegmentPlan;
use foxden_media::video_sample_entry::DolbyVisionSignal;
use foxden_probe::ProbeResult;

use crate::pgs_script;

/// Seconds of source.
const SECONDS: u32 = 10;
/// Segment length asked for.
const SEGMENT_MS: i32 = 3000;

/// Six channels of distinct sweeps and tones, quiet enough that the
/// downmix with its boost stays within full scale (above it, ffmpeg's
/// AAC encoder distorts, which would make a poor yardstick).
const VOICES: &str = "0.1*sin(2*PI*(100+300*t)*t)|0.1*sin(2*PI*(700-40*t)*t)|0.08*sin(2*PI*440*t)|0.12*sin(2*PI*55*t)|0.07*sin(2*PI*(1500+200*t)*t)|0.07*sin(2*PI*3000*t)*sin(2*PI*2*t)";

/// 100 ns ticks per second.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// The segments' container.
#[derive(Clone, Copy)]
enum Container {
    Fmp4,
    MpegTs,
}

impl Container {
    const ALL: [Self; 2] = [Self::Fmp4, Self::MpegTs];

    /// The joined segments' file name.
    fn file_name(self) -> &'static str {
        match self {
            Self::Fmp4 => "whole.mp4",
            Self::MpegTs => "whole.ts",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Fmp4 => "fMP4",
            Self::MpegTs => "MPEG-TS",
        }
    }
}

/// A source file and what to make of it.
struct Case {
    path: PathBuf,
    probe: ProbeResult,
    /// ffprobe indexes: the video (if any), then the audio.
    streams: Vec<usize>,
    plan: AudioPlan,
}

impl Case {
    /// Makes the source with `arguments` (inputs and codecs) into
    /// `folder/name`.
    fn make(ffmpeg: &Path, folder: &Path, name: &str, arguments: &[&str], plan: AudioPlan) -> Self {
        let path = folder.join(name);
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-y"])
            .args(arguments)
            .arg(&path)
            .status()
            .expect("run ffmpeg");
        assert!(status.success(), "ffmpeg made no {name}");
        let probe = foxden_probe::probe_file(&path).expect("probes");
        let streams: Vec<usize> = (0..probe.streams.len()).collect();
        Self {
            path,
            probe,
            streams,
            plan,
        }
    }

    fn open(&self) -> RemuxSource {
        RemuxSource::open(
            &self.path,
            &self.probe,
            &self.streams,
            DolbyVisionSignal::Keep,
            Some(&self.plan),
        )
        .expect("a native source")
    }

    fn segment_plan(&self) -> SegmentPlan {
        if self.streams.len() > 1
            && let Some(keyframes) = &self.probe.keyframes
        {
            return SegmentPlan::from_keyframes(keyframes, SEGMENT_MS);
        }
        SegmentPlan::equal_lengths(SEGMENT_MS, i64::from(SECONDS) * TICKS_PER_SECOND)
            .expect("a plan")
    }

    /// The init segment and every media segment, each from a source of
    /// its own, written to `folder` as one fMP4 or MPEG-TS file.
    fn segments(&self, folder: &Path, container: Container) -> PathBuf {
        let plan = self.segment_plan();
        let mut whole = match container {
            Container::Fmp4 => self.open().init_segment(),
            Container::MpegTs => Vec::new(),
        };
        for index in 0..plan.lengths().len() {
            let mut source = self.open();
            let segment = match container {
                Container::Fmp4 => source.media_segment(&plan, index),
                Container::MpegTs => source.ts_segment(&plan, index),
            };
            whole.extend(segment.expect("a segment"));
        }
        let path = folder.join(container.file_name());
        std::fs::write(&path, whole).expect("written");
        path
    }

    /// ffmpeg's options for the target's mix and rate after `-i`.
    fn ffmpeg_options(&self) -> Vec<String> {
        let target = self.plan.target;
        let mut options = Vec::new();
        if let Some(settings) = target.down_mix {
            let layout = foxden_media::down_mix_algorithm::channel_layout(&self.plan.stored);
            let mut filters = Vec::new();
            filters.extend(settings.down_mix.filter(&layout));
            filters.push(format!("volume={}", settings.down_mix_boost));
            options.extend(["-af".to_owned(), filters.join(",")]);
        }
        if let Some(channels) = target.channels {
            options.extend(["-ac".to_owned(), channels.to_string()]);
        }
        if let Some(rate) = target.sample_rate {
            options.extend(["-ar".to_owned(), rate.to_string()]);
        }
        options
    }

    /// jellyfin-ffmpeg's mix of the whole audio stream for the target,
    /// as float PCM.
    fn ffmpeg_reference(&self, ffmpeg: &Path) -> PcmBuffer {
        let output = self
            .ffmpeg_command(ffmpeg)
            .args(["-c:a", "pcm_f32le", "-f", "wav", "-"])
            .output()
            .expect("run ffmpeg");
        assert!(output.status.success(), "ffmpeg decodes");
        foxden_audio::read_float_wav(&output.stdout).expect("a float WAV")
    }

    /// jellyfin-ffmpeg's continuous transcode of the whole audio stream
    /// to `codec`, written to `file` and decoded.
    fn ffmpeg_encode(&self, ffmpeg: &Path, codec: &str, file: &Path) -> PcmBuffer {
        let bit_rate = self.plan.target.bit_rate.expect("a bit rate").to_string();
        let status = self
            .ffmpeg_command(ffmpeg)
            .args(["-c:a", codec, "-b:a", &bit_rate])
            .arg(file)
            .status()
            .expect("run ffmpeg");
        assert!(status.success(), "ffmpeg encodes");
        conformance_case::ffmpeg_decode(ffmpeg, file, "0:a:0", None).expect("decodes")
    }

    /// ffmpeg reading the audio stream with the target's options.
    fn ffmpeg_command(&self, ffmpeg: &Path) -> Command {
        let audio = format!("0:{}", self.streams.last().expect("audio"));
        let mut command = Command::new(ffmpeg);
        command
            .args(["-v", "error", "-y", "-i"])
            .arg(&self.path)
            .args(["-map", &audio])
            .args(self.ffmpeg_options());
        command
    }
}

fn worst_channel(comparison: &SignalComparison) -> f64 {
    comparison
        .channel_snr_db
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
}

fn stored_audio(layout: &str, channels: i32) -> MediaStream {
    let mut stream = MediaStream::new(1, MediaStreamType::Audio);
    stream.audio.channel_layout = Some(layout.to_owned());
    stream.audio.channels = Some(channels);
    stream
}

/// The joined segments' audio against the source mixed by ffmpeg, next
/// to ffmpeg's continuous AAC encode; our comparison.
fn check_audio(
    ffmpeg: &Path,
    folder: &Path,
    case: &Case,
    container: Container,
) -> SignalComparison {
    let whole = case.segments(folder, container);
    let ours = conformance_case::ffmpeg_decode(ffmpeg, &whole, "0:a:0", None).expect("decodes");
    let reference = case.ffmpeg_reference(ffmpeg);
    let theirs = case.ffmpeg_encode(ffmpeg, "aac", &folder.join("ffmpeg.mp4"));
    let max_lag = foxden_audio::max_lag(AudioCodec::Aac);
    let ours = foxden_audio::signal_compare::compare(&reference, &ours, max_lag).expect("compares");
    let theirs =
        foxden_audio::signal_compare::compare(&reference, &theirs, max_lag).expect("compares");
    let format = container.name();
    eprintln!("{format}: ours {ours:?}\n  ffmpeg's {theirs:?}");
    // MPEG-TS has no edit list: the priming frame plays.
    let lag = match container {
        Container::Fmp4 => 0,
        Container::MpegTs => 1024,
    };
    assert_eq!(ours.lag, lag, "{format}: ours {ours:?}");
    assert!(
        worst_channel(&ours) >= worst_channel(&theirs) - foxden_audio::SNR_MARGIN_DB
            && ours.worst_block_snr_db >= theirs.worst_block_snr_db - foxden_audio::BLOCK_MARGIN_DB,
        "{format}: ours {ours:?}, ffmpeg's {theirs:?}"
    );
    ours
}

#[test]
fn audio_only_segments_join_cleanly() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let source = format!("aevalsrc=exprs={VOICES}:s=44100:d={SECONDS}:c=5.1(side)");
    let plan = AudioPlan {
        stored: stored_audio("5.1", 6),
        target: AudioTarget {
            codec: AudioCodec::Aac,
            bit_rate: Some(192_000),
            channels: Some(2),
            sample_rate: Some(48_000),
            down_mix: None,
        },
    };
    let case = Case::make(
        &ffmpeg,
        folder.path(),
        "source.mp4",
        &["-f", "lavfi", "-i", &source, "-c:a", "ac3", "-b:a", "448k"],
        plan,
    );
    for container in Container::ALL {
        check_audio(&ffmpeg, folder.path(), &case, container);
    }
}

#[test]
fn copied_video_keeps_its_packets_beside_encoded_audio() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let audio = format!("aevalsrc=exprs={VOICES}:s=48000:d={SECONDS}:c=5.1(side)");
    let video = format!("testsrc2=s=320x180:r=24:d={SECONDS}");
    let plan = AudioPlan {
        stored: stored_audio("5.1", 6),
        target: AudioTarget {
            codec: AudioCodec::Aac,
            bit_rate: Some(128_000),
            channels: Some(2),
            sample_rate: None,
            down_mix: Some(AudioEncodingSettings::default()),
        },
    };
    let case = Case::make(
        &ffmpeg,
        folder.path(),
        "source.mkv",
        &[
            "-f", "lavfi", "-i", &video, "-f", "lavfi", "-i", &audio, "-c:v", "libx264", "-g",
            "48", "-c:a", "flac",
        ],
        plan,
    );
    for container in Container::ALL {
        check_audio(&ffmpeg, folder.path(), &case, container);
        let whole = folder.path().join(container.file_name());
        let count = |path: &Path| {
            let output = Command::new(ffmpeg.with_file_name("ffprobe"))
                .args(["-v", "error", "-select_streams", "v:0", "-count_packets"])
                .args(["-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"])
                .arg(path)
                .output()
                .expect("run ffprobe");
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        assert_eq!(count(&whole), count(&case.path), "every video packet");
    }
}

/// AAC in MP4 starts with a priming packet before time 0 that the first
/// segment's decode needs for its overlap (it came out silent without).
#[test]
fn aac_sources_keep_their_priming_packet() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let voices: Vec<&str> = VOICES.split('|').take(2).collect();
    let source = format!(
        "aevalsrc=exprs={}:s=48000:d={SECONDS}:c=stereo",
        voices.join("|")
    );
    let plan = AudioPlan {
        stored: stored_audio("stereo", 2),
        target: AudioTarget {
            codec: AudioCodec::Aac,
            bit_rate: Some(128_000),
            channels: Some(2),
            sample_rate: None,
            down_mix: None,
        },
    };
    let case = Case::make(
        &ffmpeg,
        folder.path(),
        "source.mp4",
        &["-f", "lavfi", "-i", &source, "-c:a", "aac", "-b:a", "256k"],
        plan,
    );
    // ffmpeg's own encode of this source is poor at the start (about
    // 7 dB), which would hide a silent first frame (about 3.5 dB): a
    // floor of our own.
    let ours = check_audio(&ffmpeg, folder.path(), &case, Container::Fmp4);
    assert!(ours.worst_block_snr_db > 20.0, "{ours:?}");
}
