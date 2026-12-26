//! `Loudness`: the EBU R128 integrated loudness of a file's first audio
//! stream, for Jellyfin's `AudioNormalizationTask`. Jellyfin runs ffmpeg's
//! `ebur128` filter over every track and again over each album's tracks
//! joined; here ffmpeg only decodes, to raw 32-bit float samples, and the
//! measuring runs in-process, so the tracks' gating blocks also give the
//! album's loudness without decoding the album a second time.

use std::io::Read;
use std::path::Path;
use std::process::Command;

use foxden_os::Confinement;
use foxden_os::Priority;
use std::process::Stdio;

use ebur128::EbuR128;
use ebur128::Mode;

use crate::ffmpeg_input;

/// What ffmpeg reports when no block passes the gate (silence).
const FLOOR_LUFS: f64 = -70.0;

/// How many bytes of samples are read at a time.
const CHUNK: usize = 1 << 16;

/// Why a file was not measured.
#[derive(Debug, thiserror::Error)]
pub enum LoudnessError {
    #[error("cannot run ffmpeg: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("ffmpeg failed: {0}")]
    Failed(String),
    #[error("cannot measure {channels} channels at {sample_rate} Hz: {message}")]
    Format {
        channels: u32,
        sample_rate: u32,
        message: String,
    },
}

/// One file's gating blocks (a histogram, so a few kilobytes whatever the
/// length).
pub struct Loudness {
    meter: EbuR128,
}

impl Loudness {
    /// Decodes `file`'s first audio stream with `ffmpeg` as `channels`
    /// channels at `sample_rate` (the stream's own, so nothing is mixed
    /// or resampled) and measures it. Blocks until ffmpeg is done.
    ///
    /// # Errors
    /// ffmpeg cannot run or fails, or the format cannot be measured.
    pub fn measure(
        ffmpeg: &Path,
        file: &Path,
        channels: u32,
        sample_rate: u32,
    ) -> Result<Self, LoudnessError> {
        let format_error = |error: ebur128::Error| LoudnessError::Format {
            channels,
            sample_rate,
            message: error.to_string(),
        };
        let mut meter =
            EbuR128::new(channels, sample_rate, Mode::I | Mode::HISTOGRAM).map_err(format_error)?;
        let mut command = Command::new(ffmpeg);
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
            .arg(ffmpeg_input::local_file(file))
            .args(["-map", "0:a:0", "-vn", "-sn", "-dn"])
            .args([
                "-ac",
                &channels.to_string(),
                "-ar",
                &sample_rate.to_string(),
            ])
            .args(["-f", "f32le", "-acodec", "pcm_f32le", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Lowered (a scheduled task) and reading only the track's folder.
        let mut child = Confinement::for_program(ffmpeg, Priority::Background)
            .read_folder_of(file)
            .spawn_std(&mut command)
            .map_err(LoudnessError::Spawn)?;
        // Drained alongside, so a file full of decode errors cannot fill
        // the pipe and stall ffmpeg.
        let errors = child.stderr.take().map(|mut stderr| {
            std::thread::spawn(move || {
                // Bytes, not text: one byte of another encoding (a path,
                // a tag) would otherwise lose the whole message.
                let mut bytes = Vec::new();
                stderr.read_to_end(&mut bytes).ok();
                String::from_utf8_lossy(&bytes).into_owned()
            })
        });
        let fed = match child.stdout.take() {
            Some(stdout) => feed(&mut meter, stdout, channels).map_err(format_error),
            None => Ok(()),
        };
        let status = child.wait().map_err(LoudnessError::Spawn)?;
        let errors = errors
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default();
        if !status.success() {
            return Err(LoudnessError::Failed(errors.trim().to_owned()));
        }
        fed?;
        Ok(Self { meter })
    }

    /// The integrated loudness in LUFS; -70 for silence, as ffmpeg says.
    #[must_use]
    pub fn lufs(&self) -> f64 {
        Self::combined_lufs(std::slice::from_ref(self))
    }

    /// The integrated loudness of `parts` played one after another (an
    /// album's tracks): their gating blocks gated together.
    #[must_use]
    pub fn combined_lufs(parts: &[Self]) -> f64 {
        EbuR128::loudness_global_multiple(parts.iter().map(|part| &part.meter))
            .ok()
            .filter(|lufs| lufs.is_finite())
            .map_or(FLOOR_LUFS, |lufs| lufs.max(FLOOR_LUFS))
    }
}

/// Feeds the samples `reader` yields, whole frames at a time.
fn feed(meter: &mut EbuR128, mut reader: impl Read, channels: u32) -> Result<(), ebur128::Error> {
    let frame_bytes = 4 * usize::try_from(channels).unwrap_or(1);
    let mut buffer = vec![0_u8; CHUNK];
    let mut filled = 0;
    let mut samples = Vec::with_capacity(CHUNK / 4);
    loop {
        let read = match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // ffmpeg's exit status tells what went wrong.
            Err(_) => break,
        };
        filled += read;
        let whole = filled - filled % frame_bytes;
        let (chunks, _) = buffer[..whole].as_chunks::<4>();
        samples.clear();
        samples.extend(chunks.iter().map(|chunk| f32::from_le_bytes(*chunk)));
        meter.add_frames_f32(&samples)?;
        buffer.copy_within(whole..filled, 0);
        filled -= whole;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1 kHz sine at `amplitude`, stereo at 48 kHz, as f32le bytes.
    fn sine(seconds: f64, amplitude: f32) -> Vec<u8> {
        let rate = 48_000_f64;
        let mut bytes = Vec::new();
        #[expect(clippy::cast_possible_truncation, reason = "a short test signal")]
        #[expect(clippy::cast_sign_loss, reason = "positive")]
        let count = (seconds * rate) as usize;
        for index in 0..count {
            #[expect(clippy::cast_precision_loss, reason = "a short test signal")]
            let time = index as f64 / rate;
            #[expect(clippy::cast_possible_truncation, reason = "a sample")]
            let sample =
                (amplitude as f64 * (2.0 * std::f64::consts::PI * 1000.0 * time).sin()) as f32;
            for _ in 0..2 {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
        bytes
    }

    fn measured(bytes: &[u8]) -> Loudness {
        let mut meter = EbuR128::new(2, 48_000, Mode::I | Mode::HISTOGRAM).expect("a meter");
        // Odd reads split frames between chunks.
        let reader = std::io::Read::chain(&bytes[..5], &bytes[5..]);
        feed(&mut meter, reader, 2).expect("fed");
        Loudness { meter }
    }

    #[test]
    fn a_sine_reads_its_level() {
        // EBU Tech 3341: a 1 kHz stereo sine reads its level in dBFS as
        // LUFS (0.1 is -20 dBFS).
        let lufs = measured(&sine(5.0, 0.1)).lufs();
        assert!((lufs + 20.0).abs() < 0.1, "{lufs}");
    }

    #[test]
    fn silence_reads_as_the_floor_and_albums_gate_together() {
        assert!((measured(&sine(2.0, 0.0)).lufs() - FLOOR_LUFS).abs() < f64::EPSILON);
        let loud = measured(&sine(4.0, 0.1));
        let quiet = measured(&sine(4.0, 0.01));
        let album = Loudness::combined_lufs(&[loud, quiet]);
        // Equal lengths at -20 and -40: the quiet half falls under the
        // relative gate, so the album reads as the loud half.
        assert!((album + 20.0).abs() < 0.2, "{album}");
    }
}
