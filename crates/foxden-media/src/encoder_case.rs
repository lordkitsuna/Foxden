//! The encoder side of the codec conformance harness (ADR 0040): the test
//! signal through a native encoder, the packets written as a file
//! jellyfin-ffmpeg reads and decoded back. A lossless codec must come back
//! bit-exact; a lossy one undamaged next to jellyfin-ffmpeg's own encoder
//! at the same bit rate (`foxden_audio::lossy_shortfall`).
//!
//! Offline tooling, like `conformance_case`: synchronous, files in a
//! scratch folder the caller owns.

use std::path::Path;
use std::process::Command;
use std::process::Stdio;

use foxden_audio::AudioCodec;
use foxden_audio::AudioEncoder;
use foxden_audio::AudioError;
use foxden_audio::AudioSpec;
use foxden_audio::EncodedFrame;
use foxden_audio::EncoderConfig;
use foxden_audio::EncoderFloor;
use foxden_audio::LossyRoundTrip;
use foxden_audio::PcmBuffer;
use foxden_audio::SignalComparison;
use foxden_audio::TestSignal;

use crate::conformance_case;
use crate::elementary_file::ElementaryFile;

/// One encoder configuration to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderCase {
    pub codec: AudioCodec,
    pub spec: AudioSpec,
    /// Required for lossy codecs.
    pub bit_rate: Option<u32>,
    /// Length of the test signal.
    pub seconds: u32,
    /// The input.
    pub signal: TestSignal,
}

/// What a round trip measured.
#[derive(Debug, Clone, PartialEq)]
pub enum RoundTrip {
    Lossless(SignalComparison),
    Lossy(LossyRoundTrip),
}

/// How an encoder case went.
#[derive(Debug, Clone, PartialEq)]
pub enum EncoderOutcome {
    Passed(RoundTrip),
    Failed {
        round_trip: RoundTrip,
        reason: String,
    },
    /// No native encoder for the codec.
    Unsupported,
    Error(String),
}

/// Opens the encoder under test.
pub type EncoderOpener = dyn Fn(&EncoderConfig) -> Result<Box<dyn AudioEncoder>, AudioError>;

impl EncoderCase {
    /// Runs the case with `open`'s encoder, using `scratch` for files.
    #[must_use]
    pub fn run(&self, ffmpeg: &Path, open: &EncoderOpener, scratch: &Path) -> EncoderOutcome {
        let frames = usize::try_from(self.seconds * self.spec.sample_rate).unwrap_or(0);
        let signal = self.signal.generate(self.spec, frames);
        let config = EncoderConfig {
            codec: self.codec,
            spec: self.spec,
            bit_rate: self.bit_rate,
            bits_per_sample: None,
        };
        let mut encoder = match open(&config) {
            Ok(encoder) => encoder,
            Err(AudioError::Unsupported { .. }) => return EncoderOutcome::Unsupported,
            Err(error) => return EncoderOutcome::Error(error.to_string()),
        };
        match self.measure(ffmpeg, encoder.as_mut(), &signal, scratch) {
            Ok(round_trip) => match shortfall(&round_trip) {
                None => EncoderOutcome::Passed(round_trip),
                Some(reason) => EncoderOutcome::Failed { round_trip, reason },
            },
            Err(reason) => EncoderOutcome::Error(reason),
        }
    }

    fn measure(
        &self,
        ffmpeg: &Path,
        encoder: &mut dyn AudioEncoder,
        signal: &PcmBuffer,
        scratch: &Path,
    ) -> Result<RoundTrip, String> {
        let started = thread_cpu_seconds();
        let packets = encode(encoder, signal).map_err(|error| error.to_string())?;
        let encode_seconds = thread_cpu_seconds() - started;
        let file =
            ElementaryFile::from_frames(self.codec, self.spec, encoder.extradata(), &packets)?;
        let ours_path = scratch.join(format!("ours.{}", file.format));
        std::fs::write(&ours_path, &file.bytes).map_err(|error| error.to_string())?;
        let ours = self.compare(
            signal,
            &conformance_case::ffmpeg_decode(ffmpeg, &ours_path, "0:a:0", Some(self.codec))?,
        )?;
        if EncoderFloor::of(self.codec) == EncoderFloor::BitExact {
            return Ok(RoundTrip::Lossless(ours));
        }
        let target_bit_rate = self
            .bit_rate
            .ok_or_else(|| format!("{} needs a bit rate", self.codec))?;
        let ffmpeg_path = self.ffmpeg_encode(ffmpeg, signal, target_bit_rate, scratch)?;
        let theirs = self.compare(
            signal,
            &conformance_case::ffmpeg_decode(ffmpeg, &ffmpeg_path, "0:a:0", Some(self.codec))?,
        )?;
        let mut bytes = 0_usize;
        for packet in &packets {
            bytes += packet.data.len();
        }
        let seconds = f64::from(self.seconds.max(1));
        #[expect(clippy::cast_precision_loss, reason = "a few seconds of packets")]
        let bit_rate = bytes as f64 * 8.0 / seconds;
        #[expect(clippy::cast_precision_loss, reason = "a few seconds of packets")]
        let ffmpeg_bit_rate = packet_bytes(ffmpeg, &ffmpeg_path)? as f64 * 8.0 / seconds;
        Ok(RoundTrip::Lossy(LossyRoundTrip {
            codec: self.codec,
            ours,
            ffmpeg: theirs,
            bit_rate,
            ffmpeg_bit_rate,
            target_bit_rate,
            real_time_factor: f64::from(self.seconds) / encode_seconds.max(1e-9),
        }))
    }

    fn compare(&self, signal: &PcmBuffer, decoded: &PcmBuffer) -> Result<SignalComparison, String> {
        let max_lag = foxden_audio::max_lag(self.codec);
        foxden_audio::signal_compare::compare(signal, decoded, max_lag)
            .map_err(|error| error.to_string())
    }

    /// The signal through jellyfin-ffmpeg's encoder for the codec, in
    /// Matroska.
    fn ffmpeg_encode(
        &self,
        ffmpeg: &Path,
        signal: &PcmBuffer,
        bit_rate: u32,
        scratch: &Path,
    ) -> Result<std::path::PathBuf, String> {
        let input = scratch.join("input.wav");
        std::fs::write(&input, foxden_audio::write_float_wav(signal))
            .map_err(|error| error.to_string())?;
        let output = scratch.join("ffmpeg.mka");
        let status = Command::new(ffmpeg)
            .args(["-v", "error", "-nostdin", "-y", "-i"])
            .arg(&input)
            .args([
                "-c:a",
                ffmpeg_encoder(self.codec),
                "-b:a",
                &bit_rate.to_string(),
            ])
            .arg(&output)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run ffmpeg: {error}"))?;
        if !status.status.success() {
            return Err(format!(
                "ffmpeg's {} encoder failed: {}",
                ffmpeg_encoder(self.codec),
                String::from_utf8_lossy(&status.stderr).trim()
            ));
        }
        Ok(output)
    }
}

/// The CPU time this thread has used, in seconds: unlike the wall clock,
/// not stretched when other tests load the machine.
fn thread_cpu_seconds() -> f64 {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    #[expect(clippy::cast_precision_loss, reason = "seconds of CPU time")]
    let seconds = time.tv_sec as f64 + time.tv_nsec as f64 / 1e9;
    seconds
}

/// The bytes of the audio packets in `file`, without the container.
fn packet_bytes(ffmpeg: &Path, file: &Path) -> Result<usize, String> {
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(file)
        .args(["-map", "0:a:0", "-c", "copy", "-f", "data", "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run ffmpeg: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout.len())
}

/// Every packet for `signal`, the held ones included.
fn encode(
    encoder: &mut dyn AudioEncoder,
    signal: &PcmBuffer,
) -> Result<Vec<EncodedFrame>, AudioError> {
    let mut packets = encoder.encode(signal)?;
    packets.extend(encoder.finish()?);
    Ok(packets)
}

fn shortfall(round_trip: &RoundTrip) -> Option<String> {
    match round_trip {
        RoundTrip::Lossless(comparison) => foxden_audio::lossless_shortfall(comparison),
        RoundTrip::Lossy(lossy) => foxden_audio::lossy_shortfall(lossy),
    }
}

/// The jellyfin-ffmpeg encoder a lossy codec is measured against (the ones
/// Jellyfin's `GetAudioEncoder` picks).
fn ffmpeg_encoder(codec: AudioCodec) -> &'static str {
    match codec {
        AudioCodec::Mp3 => "libmp3lame",
        AudioCodec::Opus => "libopus",
        AudioCodec::Vorbis => "libvorbis",
        other => other.ffmpeg_name(),
    }
}
