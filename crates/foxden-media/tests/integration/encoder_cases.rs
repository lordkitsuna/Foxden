//! The encoder harness (P17.1c1, ADR 0040): the native PCM encoder comes
//! back bit-exact through jellyfin-ffmpeg, a lossy encoder is measured
//! against jellyfin-ffmpeg's own (here an encoder that is jellyfin-ffmpeg,
//! so it matches) and its bit rate checked, altered output fails, and
//! what no native encoder makes is reported as such.
//! Skipped without jellyfin-ffmpeg.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_audio::AudioCodec;
use foxden_audio::AudioEncoder;
use foxden_audio::AudioError;
use foxden_audio::AudioSpec;
use foxden_audio::EncodedFrame;
use foxden_audio::EncoderConfig;
use foxden_audio::PcmBuffer;
use foxden_audio::PcmEncoding;
use foxden_audio::TestSignal;
use foxden_media::encoder_case::EncoderCase;
use foxden_media::encoder_case::EncoderOutcome;
use foxden_media::encoder_case::RoundTrip;

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

fn pcm_case(encoding: PcmEncoding, channels: u16) -> EncoderCase {
    EncoderCase {
        codec: AudioCodec::Pcm(encoding),
        spec: AudioSpec::new(48_000, channels),
        bit_rate: None,
        seconds: 2,
        signal: TestSignal::Tones,
    }
}

/// An AC-3 "encoder" that hands the whole signal to jellyfin-ffmpeg's
/// AC-3 encoder at `actual` bits per second.
struct FfmpegAc3 {
    ffmpeg: PathBuf,
    actual: u32,
    held: Option<PcmBuffer>,
    scratch: PathBuf,
}

impl AudioEncoder for FfmpegAc3 {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Ac3
    }

    fn extradata(&self) -> &[u8] {
        &[]
    }

    fn delay(&self) -> u32 {
        256
    }

    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        self.held = Some(pcm.clone());
        Ok(Vec::new())
    }

    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let pcm = self.held.take().expect("encoded first");
        let input = self.scratch.join("ac3-input.wav");
        std::fs::write(&input, foxden_audio::write_float_wav(&pcm)).expect("input");
        let output = Command::new(&self.ffmpeg)
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(&input)
            .args([
                "-c:a",
                "ac3",
                "-b:a",
                &self.actual.to_string(),
                "-f",
                "ac3",
                "-",
            ])
            .output()
            .expect("ffmpeg runs");
        Ok(vec![EncodedFrame {
            data: output.stdout,
            pts: -256,
            duration: u32::try_from(pcm.frame_count()).expect("frames"),
        }])
    }
}

fn run_ac3(ffmpeg: &Path, target: u32, actual: u32) -> EncoderOutcome {
    let scratch = tempfile::tempdir().expect("scratch");
    let case = EncoderCase {
        codec: AudioCodec::Ac3,
        spec: AudioSpec::new(48_000, 2),
        bit_rate: Some(target),
        seconds: 3,
        signal: TestSignal::Tones,
    };
    let path = scratch.path().to_path_buf();
    let ffmpeg_path = ffmpeg.to_path_buf();
    let open = move |_: &EncoderConfig| -> Result<Box<dyn AudioEncoder>, AudioError> {
        Ok(Box::new(FfmpegAc3 {
            ffmpeg: ffmpeg_path.clone(),
            actual,
            held: None,
            scratch: path.clone(),
        }))
    };
    case.run(ffmpeg, &open, scratch.path())
}

#[test]
fn native_pcm_round_trips_bit_exact() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    for (encoding, channels) in [
        (PcmEncoding::S16Le, 2),
        (PcmEncoding::S24Le, 6),
        (PcmEncoding::F32Le, 1),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let outcome =
            pcm_case(encoding, channels).run(&ffmpeg, &foxden_audio::open_encoder, scratch.path());
        let EncoderOutcome::Passed(RoundTrip::Lossless(comparison)) = &outcome else {
            panic!("{encoding:?}: {outcome:?}");
        };
        assert_eq!(comparison.compared_frames, 96_000, "{encoding:?}");
    }
}

#[test]
fn a_lossy_encoder_is_measured_against_ffmpegs() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let outcome = run_ac3(&ffmpeg, 192_000, 192_000);
    let EncoderOutcome::Passed(RoundTrip::Lossy(round_trip)) = &outcome else {
        panic!("{outcome:?}");
    };
    let gap = (round_trip.ours.min_snr_db() - round_trip.ffmpeg.min_snr_db()).abs();
    assert!(gap < 0.01, "the same encoder: {round_trip:?}");
    assert!(
        (round_trip.bit_rate - 192_000.0).abs() < 2_000.0,
        "{round_trip:?}"
    );

    let starved = run_ac3(&ffmpeg, 192_000, 96_000);
    assert!(
        matches!(&starved, EncoderOutcome::Failed { reason, .. } if reason.contains("dB")),
        "half the bits lose quality: {starved:?}"
    );
}

#[test]
fn altered_and_missing_encoders() {
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let scratch = tempfile::tempdir().expect("scratch");
    // 8-bit PCM cannot hold the 16-bit test signal.
    let coarse =
        pcm_case(PcmEncoding::U8, 2).run(&ffmpeg, &foxden_audio::open_encoder, scratch.path());
    assert!(
        matches!(&coarse, EncoderOutcome::Failed { reason, .. } if reason.contains("not bit-exact")),
        "{coarse:?}"
    );
    // The native Opus encoder declines surround, which stays on ffmpeg.
    let surround = EncoderCase {
        codec: AudioCodec::Opus,
        spec: AudioSpec::new(48_000, 6),
        bit_rate: Some(256_000),
        seconds: 1,
        signal: TestSignal::Tones,
    };
    assert_eq!(
        surround.run(&ffmpeg, &foxden_audio::open_encoder, scratch.path()),
        EncoderOutcome::Unsupported
    );
}
