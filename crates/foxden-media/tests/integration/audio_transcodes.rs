//! P17.7d: `AudioTranscode` against jellyfin-ffmpeg transcoding the same
//! stream from the same `-ss`: float PCM sources to float PCM sample for
//! sample (the downmix filters, the rematrix and the resampler in
//! swresample's order, the cut at ffmpeg's start sample); to AAC with
//! ffmpeg's packet times and count and no more damage than ffmpeg's
//! encode has; an AAC source, read from before the start, cut cleanly.
//! Sources are made by jellyfin-ffmpeg; skipped without it.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_audio::AudioCodec;
use foxden_audio::AudioSpec;
use foxden_audio::ChannelLayout;
use foxden_audio::DecoderConfig;
use foxden_audio::EncodedFrame;
use foxden_audio::PcmBuffer;
use foxden_audio::PcmEncoding;
use foxden_audio::SignalComparison;
use foxden_media::audio_arguments::AudioEncodingSettings;
use foxden_media::audio_transcode;
use foxden_media::audio_transcode::AudioSource;
use foxden_media::audio_transcode::AudioTarget;
use foxden_media::audio_transcode::AudioTranscode;
use foxden_media::conformance_case;
use foxden_media::source_demuxer::SourceDemuxer;

use crate::pgs_script;

/// The start, in Matroska's milliseconds.
const START_MS: i64 = 3300;
/// The largest difference allowed against swresample's C code: none.
const TOLERANCE: f32 = 0.0;
/// The AAC test's output rate.
const AAC_RATE: u32 = 48_000;

/// Eight channels' worth of distinct sweeps and tones.
const VOICES: [&str; 8] = [
    "0.3*sin(2*PI*(100+300*t)*t)",
    "0.3*sin(2*PI*(700-40*t)*t)",
    "0.25*sin(2*PI*440*t)",
    "0.4*sin(2*PI*55*t)",
    "0.2*sin(2*PI*(1500+200*t)*t)",
    "0.2*sin(2*PI*3000*t)*sin(2*PI*2*t)",
    "0.2*sin(2*PI*900*t)",
    "0.2*sin(2*PI*1200*t)",
];

fn float_pcm() -> AudioCodec {
    AudioCodec::Pcm(PcmEncoding::F32Le)
}

/// `-ss`'s argument.
fn start_argument() -> String {
    format!("{}.{:03}", START_MS / 1000, START_MS % 1000)
}

/// Little-endian float bytes as samples.
fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}

/// Jellyfin's stored name for an ffmpeg layout.
fn stored_layout(layout: &str) -> String {
    layout.replace("(side)", "")
}

/// The worst channel's SNR.
fn worst_channel(comparison: &SignalComparison) -> f64 {
    comparison
        .channel_snr_db
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
}

/// One transcode to check.
struct Case {
    layout: &'static str,
    rate: u32,
    /// The source's codec: float PCM in Matroska, or AAC in MP4.
    source_codec: AudioCodec,
    target: AudioTarget,
}

impl Case {
    fn pcm(layout: &'static str, rate: u32, target: AudioTarget) -> Self {
        Self {
            layout,
            rate,
            source_codec: float_pcm(),
            target,
        }
    }

    fn name(&self) -> String {
        format!(
            "{} {} Hz {:?} to {:?} x{:?} at {:?} Hz{}",
            self.layout,
            self.rate,
            self.source_codec,
            self.target.codec,
            self.target.channels,
            self.target.sample_rate,
            if self.target.down_mix.is_some() {
                " with -af"
            } else {
                ""
            }
        )
    }

    fn channel_layout(&self) -> ChannelLayout {
        ChannelLayout::from_name(self.layout).expect("named")
    }

    /// The source, made by ffmpeg in `folder`.
    fn make_source(&self, ffmpeg: &Path, folder: &Path) -> PathBuf {
        let channels = usize::from(self.channel_layout().channel_count());
        let codec = self.source_codec.ffmpeg_name();
        let container = if self.source_codec == AudioCodec::Aac {
            "mp4"
        } else {
            "mkv"
        };
        let name = format!(
            "{}-{}-{codec}.{container}",
            stored_layout(self.layout),
            self.rate
        );
        let path = folder.join(name);
        let expressions = VOICES[..channels].join("|");
        let source = format!(
            "aevalsrc=exprs={expressions}:s={}:d=8:c={}",
            self.rate, self.layout
        );
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
            .args(["-c:a", codec, "-b:a", "256000"])
            .arg(&path)
            .status()
            .expect("run ffmpeg");
        assert!(status.success(), "ffmpeg made no source");
        path
    }

    /// ffmpeg's options for the target after `-i`.
    fn ffmpeg_options(&self) -> Vec<String> {
        let mut options = Vec::new();
        if let Some(settings) = &self.target.down_mix {
            let mut filters = Vec::new();
            if let Some(filter) = settings.down_mix.filter(&stored_layout(self.layout)) {
                filters.push(filter);
            }
            filters.push(format!("volume={}", settings.down_mix_boost));
            options.extend(["-af".to_owned(), filters.join(",")]);
        }
        if let Some(channels) = self.target.channels {
            options.extend(["-ac".to_owned(), channels.to_string()]);
        }
        if let Some(rate) = self.target.sample_rate {
            options.extend(["-ar".to_owned(), rate.to_string()]);
        }
        options
    }

    /// jellyfin-ffmpeg's float PCM of the target's mix from `-ss`, on
    /// swresample's C code.
    fn ffmpeg_pcm(&self, ffmpeg: &Path, source: &Path) -> Vec<f32> {
        let output = Command::new(ffmpeg)
            .args(["-cpuflags", "0", "-v", "error", "-ss", &start_argument()])
            .arg("-i")
            .arg(source)
            .args(self.ffmpeg_options())
            .args(["-c:a", "pcm_f32le", "-f", "f32le", "-"])
            .output()
            .expect("run ffmpeg");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        floats(&output.stdout)
    }

    /// Ours, read from `seek_time`.
    fn transcode(&self, source: &Path) -> (AudioTranscode, Vec<EncodedFrame>) {
        let mut demuxer = SourceDemuxer::open(source).expect("opens");
        let stream = demuxer.streams()[0].clone();
        let layout = self.channel_layout();
        let audio_source = AudioSource {
            decoder: DecoderConfig {
                codec: self.source_codec,
                spec: AudioSpec::new(self.rate, layout.channel_count()),
                extradata: audio_transcode::decoder_extradata(
                    self.source_codec,
                    demuxer.is_matroska(),
                    &stream.codec_private,
                ),
            },
            layout,
            stored_layout: stored_layout(self.layout),
            time_base: stream.time_base,
        };
        // ffmpeg's `-ss` counts from the file's start time: before 0 for
        // AAC's priming in Matroska, 0 in MP4, whose edit list hides it.
        let probe = foxden_probe::probe_file(source).expect("probes");
        let seconds: f64 = probe
            .format
            .start_time
            .as_deref()
            .and_then(|time| time.parse().ok())
            .unwrap_or(0.0);
        #[expect(clippy::cast_possible_truncation, reason = "a start time")]
        let file_start =
            (seconds * stream.time_base.den as f64 / stream.time_base.num as f64).round() as i64;
        let start = file_start
            + foxden_probe::rescale(START_MS, stream.time_base.den, 1000 * stream.time_base.num);
        let start_sample = audio_transcode::sample_position(start, stream.time_base, self.rate);
        let mut transcode = AudioTranscode::try_new(audio_source, self.target, start_sample)
            .expect("a native chain");
        demuxer.select_streams(&[stream.index]);
        let seek = audio_transcode::seek_time(self.source_codec, start, stream.time_base);
        demuxer.seek(stream.index, seek).expect("seeks");
        let mut packets = Vec::new();
        while let Some(packet) = demuxer.next_packet().expect("reads") {
            packets.extend(transcode.push(&packet).expect("transcodes"));
        }
        packets.extend(transcode.finish().expect("finishes"));
        (transcode, packets)
    }

    /// Ours against ffmpeg's float PCM, when they differ.
    fn pcm_mismatch(&self, ffmpeg: &Path, folder: &Path) -> Option<String> {
        let source = self.make_source(ffmpeg, folder);
        let expected = self.ffmpeg_pcm(ffmpeg, &source);
        let (_, packets) = self.transcode(&source);
        let mut actual = Vec::new();
        for packet in &packets {
            actual.extend(floats(&packet.data));
        }
        let mut largest: f32 = 0.0;
        for (ours, theirs) in actual.iter().zip(&expected) {
            largest = largest.max((ours - theirs).abs());
        }
        (actual.len() != expected.len() || largest > TOLERANCE).then(|| {
            format!(
                "{}: {} samples (ffmpeg {}), largest difference {largest:e}",
                self.name(),
                actual.len(),
                expected.len()
            )
        })
    }
}

fn pcm_target(
    channels: Option<u16>,
    sample_rate: Option<u32>,
    down_mix: Option<AudioEncodingSettings>,
) -> AudioTarget {
    AudioTarget {
        codec: float_pcm(),
        bit_rate: None,
        channels,
        sample_rate,
        down_mix,
    }
}

#[test]
fn pcm_transcodes_match_ffmpeg() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let settings = Some(AudioEncodingSettings::default());
    let cases = [
        // A video job's stereo downmix, then a rate change.
        Case::pcm(
            "5.1(side)",
            48_000,
            pcm_target(Some(2), Some(44_100), settings),
        ),
        Case::pcm("5.1(side)", 48_000, pcm_target(Some(2), None, settings)),
        // Audio-only HLS: no filters, swresample's own downmix.
        Case::pcm("5.1(side)", 48_000, pcm_target(Some(2), Some(44_100), None)),
        // Millisecond packet times that are 1/3 ms off: ffmpeg's clock.
        Case::pcm("7.1", 96_000, pcm_target(Some(6), Some(48_000), None)),
        Case::pcm("7.1", 96_000, pcm_target(None, Some(48_000), None)),
        Case::pcm("7.1", 48_000, pcm_target(Some(6), None, None)),
        Case::pcm("stereo", 96_000, pcm_target(None, Some(48_000), None)),
        // Upmixes: the rematrix before the resampler.
        Case::pcm("stereo", 44_100, pcm_target(Some(6), Some(48_000), None)),
        Case::pcm("mono", 22_050, pcm_target(Some(2), None, None)),
    ];
    let mut failures = Vec::new();
    for case in &cases {
        failures.extend(case.pcm_mismatch(&ffmpeg, folder.path()));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The packets' times in an MP4 ffmpeg wrote.
fn packet_times(ffmpeg: &Path, file: &Path) -> Vec<i64> {
    let ffprobe = ffmpeg.with_file_name("ffprobe");
    let output = Command::new(ffprobe)
        .args(["-v", "error", "-select_streams", "a:0"])
        .args(["-show_entries", "packet=pts", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .expect("run ffprobe");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim_end_matches(',').trim().parse().ok())
        .collect()
}

/// Our packets' times against those of the MP4 ffmpeg wrote. The last
/// packet's length is what the MP4 muxer trims: times only. ffmpeg's
/// encoder stamps packets from its input frames' times, rounded through
/// the resampler from millisecond packet times, so they wobble by a
/// sample where ours count samples.
fn assert_packet_times(ffmpeg: &Path, theirs: &Path, packets: &[EncodedFrame]) {
    let ours: Vec<i64> = packets.iter().map(|packet| packet.pts).collect();
    let expected = packet_times(ffmpeg, theirs);
    let close = ours.len() == expected.len()
        && ours
            .iter()
            .zip(&expected)
            .all(|(ours, theirs)| (ours - theirs).abs() <= 1);
    assert!(close, "packet times: ours {ours:?}, ffmpeg's {expected:?}");
}

/// Our AAC packets decoded, without the priming.
fn decode_aac(transcode: &AudioTranscode, packets: &[EncodedFrame]) -> PcmBuffer {
    let spec = AudioSpec::new(AAC_RATE, 2);
    let mut decoder = foxden_audio::open_decoder(&DecoderConfig {
        codec: AudioCodec::Aac,
        spec,
        extradata: transcode.extradata().to_vec(),
    })
    .expect("an AAC decoder");
    let mut decoded = PcmBuffer::new(spec);
    for packet in packets {
        decoded.append(&decoder.decode(&packet.data).expect("decodes"));
    }
    if let Some(rest) = decoder.finish().expect("finishes") {
        decoded.append(&rest);
    }
    let priming = usize::try_from(transcode.delay()).expect("small");
    PcmBuffer::from_interleaved(spec, decoded.samples()[priming * 2..].to_vec())
}

#[test]
fn aac_transcodes_are_timed_as_ffmpeg_times_them() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let settings = Some(AudioEncodingSettings::default());
    let reference_case = Case::pcm(
        "5.1(side)",
        44_100,
        pcm_target(Some(2), Some(AAC_RATE), settings),
    );
    let case = Case::pcm(
        reference_case.layout,
        reference_case.rate,
        AudioTarget {
            codec: AudioCodec::Aac,
            bit_rate: Some(192_000),
            ..reference_case.target
        },
    );
    let source = case.make_source(&ffmpeg, folder.path());
    let theirs = folder.path().join("ffmpeg.mp4");
    let status = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-ss", &start_argument(), "-i"])
        .arg(&source)
        .args(case.ffmpeg_options())
        .args(["-c:a", "aac", "-b:a", "192000"])
        .arg(&theirs)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg encodes");
    let (transcode, packets) = case.transcode(&source);
    assert_eq!(transcode.output_rate(), AAC_RATE);
    assert_packet_times(&ffmpeg, &theirs, &packets);

    // Damage: ours decoded against the source cut and mixed by ffmpeg,
    // next to ffmpeg's own encode.
    let reference = PcmBuffer::from_interleaved(
        AudioSpec::new(AAC_RATE, 2),
        reference_case.ffmpeg_pcm(&ffmpeg, &source),
    );
    let max_lag = foxden_audio::max_lag(AudioCodec::Aac);
    let decoded = decode_aac(&transcode, &packets);
    let ours =
        foxden_audio::signal_compare::compare(&reference, &decoded, max_lag).expect("compares");
    let theirs_decoded =
        conformance_case::ffmpeg_decode(&ffmpeg, &theirs, "0:a:0", None).expect("decodes");
    let ffmpeg_comparison =
        foxden_audio::signal_compare::compare(&reference, &theirs_decoded, max_lag)
            .expect("compares");
    assert_eq!(ours.lag, 0, "ours is not late: {ours:?}");
    assert!(
        worst_channel(&ours) >= worst_channel(&ffmpeg_comparison) - foxden_audio::SNR_MARGIN_DB
            && ours.worst_block_snr_db
                >= ffmpeg_comparison.worst_block_snr_db - foxden_audio::BLOCK_MARGIN_DB,
        "ours {ours:?}, ffmpeg's {ffmpeg_comparison:?}"
    );
}

#[test]
fn lossy_sources_are_cut_cleanly() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let case = Case {
        layout: "stereo",
        rate: 48_000,
        source_codec: AudioCodec::Aac,
        target: pcm_target(None, None, None),
    };
    let source = case.make_source(&ffmpeg, folder.path());
    let (_, packets) = case.transcode(&source);
    let mut samples = Vec::new();
    for packet in &packets {
        samples.extend(floats(&packet.data));
    }
    let spec = AudioSpec::new(case.rate, 2);
    let ours = PcmBuffer::from_interleaved(spec, samples);
    let from_seek = PcmBuffer::from_interleaved(spec, case.ffmpeg_pcm(&ffmpeg, &source));
    // A clean cut: the whole stream decoded, cut at `-ss`'s sample
    // (counted from the file's start, as `-ss` counts).
    let start = i64::from(case.rate) * START_MS / 1000;
    let output = Command::new(&ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(&source)
        .args(["-af", &format!("atrim=start_sample={start}")])
        .args(["-c:a", "pcm_f32le", "-f", "f32le", "-"])
        .output()
        .expect("run ffmpeg");
    let whole = PcmBuffer::from_interleaved(spec, floats(&output.stdout));
    let max_lag = foxden_audio::max_lag(AudioCodec::Aac);
    let ours = foxden_audio::signal_compare::compare(&whole, &ours, max_lag).expect("compares");
    let theirs =
        foxden_audio::signal_compare::compare(&whole, &from_seek, max_lag).expect("compares");
    assert!(
        ours.lag == 0 && ours.frame_difference == 0,
        "ours {ours:?}, ffmpeg's from -ss {theirs:?}"
    );
    // No damage where ffmpeg's `-ss` decode starts without the frame
    // before.
    assert!(
        worst_channel(&ours) >= foxden_audio::LOSSY_SNR_DB
            && ours.worst_block_snr_db >= foxden_audio::LOSSY_SNR_DB,
        "ours {ours:?}, ffmpeg's from -ss {theirs:?}"
    );
}

/// An AC3 track of 2 s of 5.1, 2 s of stereo and 2 s of 5.1 again, as
/// television recordings switch, in Matroska.
fn layout_switching_ac3(ffmpeg: &Path, folder: &Path) -> PathBuf {
    let mut raw = Vec::new();
    for (index, layout) in ["5.1", "stereo", "5.1"].into_iter().enumerate() {
        let channels = if layout == "stereo" { 2 } else { 6 };
        let part = folder.join(format!("part{index}.ac3"));
        let source = format!(
            "aevalsrc=exprs={}:s=48000:d=2:c={layout}",
            VOICES[..channels].join("|")
        );
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &source])
            .args(["-c:a", "ac3", "-b:a", "384000"])
            .arg(&part)
            .status()
            .expect("run ffmpeg");
        assert!(status.success(), "ffmpeg made no part");
        raw.extend(std::fs::read(&part).expect("reads the part"));
    }
    let joined = folder.join("joined.ac3");
    std::fs::write(&joined, raw).expect("writes the track");
    let path = folder.join("switching.mkv");
    let status = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(&joined)
        .args(["-c", "copy"])
        .arg(&path)
        .status()
        .expect("run ffmpeg");
    assert!(status.success(), "ffmpeg made no Matroska file");
    path
}

/// `source`'s first stream, probed as 5.1, transcoded to `target` from
/// the start.
fn transcode_whole(source: &Path, target: AudioTarget) -> (AudioTranscode, Vec<EncodedFrame>) {
    let mut demuxer = SourceDemuxer::open(source).expect("opens");
    let stream = demuxer.streams()[0].clone();
    let layout = ChannelLayout::from_name("5.1(side)").expect("a layout");
    let audio_source = AudioSource {
        decoder: DecoderConfig {
            codec: AudioCodec::Ac3,
            spec: AudioSpec::new(48_000, 6),
            extradata: stream.codec_private.clone(),
        },
        layout,
        stored_layout: "5.1".to_owned(),
        time_base: stream.time_base,
    };
    let mut transcode = AudioTranscode::try_new(audio_source, target, 0).expect("a native chain");
    demuxer.select_streams(&[stream.index]);
    let mut packets = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("reads") {
        packets.extend(
            transcode
                .push(&packet)
                .expect("transcodes past the switches"),
        );
    }
    packets.extend(transcode.finish().expect("finishes"));
    (transcode, packets)
}

/// The root mean square of `channel` over frames `from..to`.
fn level(pcm: &PcmBuffer, channel: usize, from: usize, to: usize) -> f64 {
    let channels = usize::from(pcm.spec().channels);
    let frames = &pcm.samples()[from * channels..to * channels];
    let sum: f64 = frames
        .chunks(channels)
        .map(|frame| f64::from(frame[channel]).powi(2))
        .sum();
    #[expect(clippy::cast_precision_loss, reason = "a frame count")]
    let count = (to - from) as f64;
    (sum / count).sqrt()
}

#[test]
fn ac3_switching_layout_keeps_playing() {
    let Some(ffmpeg) = pgs_script::ffmpeg() else {
        eprintln!("skipped: no jellyfin-ffmpeg");
        return;
    };
    let folder = tempfile::tempdir().expect("temporary folder");
    let source = layout_switching_ac3(&ffmpeg, folder.path());
    let aac = |channels| AudioTarget {
        codec: AudioCodec::Aac,
        bit_rate: Some(192_000),
        channels,
        sample_rate: Some(AAC_RATE),
        down_mix: Some(AudioEncodingSettings::default()),
    };

    // Downmixed to stereo: all 6 s, the stereo part audible on both sides.
    let (transcode, packets) = transcode_whole(&source, aac(Some(2)));
    let decoded = decode_aac(&transcode, &packets);
    let seconds = decoded.frame_count() / 48_000;
    assert!(
        (5..=6).contains(&seconds),
        "{} frames",
        decoded.frame_count()
    );
    for channel in 0..2 {
        let stereo_part = level(&decoded, channel, 48_000 * 5 / 2, 48_000 * 7 / 2);
        assert!(
            stereo_part > 0.05,
            "channel {channel} in the stereo part: {stereo_part}"
        );
    }

    // Kept 5.1: the stereo part goes to the front pair.
    let (_, packets) = transcode_whole(&source, aac(None));
    assert!(
        packets.len() >= 6 * 48_000 / 1024,
        "{} packets",
        packets.len()
    );
}
