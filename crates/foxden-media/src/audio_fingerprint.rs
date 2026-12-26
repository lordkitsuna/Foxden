//! `AudioFingerprint`: a chromaprint fingerprint of part of a file's audio,
//! made by ffmpeg's chromaprint muxer (ADR 0031, as Jellyfin's Intro
//! Skipper plugin makes them): raw little-endian 32-bit points, one per
//! `fingerprint_match::SECONDS_PER_POINT`.

use std::path::Path;
use std::process::Stdio;

use foxden_os::Confinement;
use foxden_os::Priority;
use tokio::process::Command;

use crate::ffmpeg_input;

/// Which part of the audio to fingerprint, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioPart {
    /// From the start, this long.
    Start { seconds: f64 },
    /// The last this many seconds.
    End { seconds: f64 },
}

/// Why no fingerprint was made.
#[derive(Debug, thiserror::Error)]
pub enum FingerprintError {
    #[error("cannot run ffmpeg: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("ffmpeg failed: {0}")]
    Failed(String),
}

/// The fingerprint of `part` of `file`'s first audio stream.
///
/// # Errors
/// ffmpeg cannot run or fails (no audio, unreadable file).
pub async fn fingerprint(
    ffmpeg: &Path,
    file: &Path,
    part: AudioPart,
) -> Result<Vec<u32>, FingerprintError> {
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    match part {
        AudioPart::Start { seconds } => {
            command
                .arg("-i")
                .arg(ffmpeg_input::local_file(file))
                .args(["-t", &format!("{seconds:.3}")]);
        }
        AudioPart::End { seconds } => {
            command
                .args(["-sseof", &format!("-{seconds:.3}")])
                .arg("-i")
                .arg(ffmpeg_input::local_file(file));
        }
    }
    command
        .args([
            "-map",
            "0:a:0",
            "-ac",
            "2",
            "-f",
            "chromaprint",
            "-fp_format",
            "raw",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // At background priority (intro detection waits on no one), reading
    // only the media's folder.
    let output = Confinement::for_program(ffmpeg, Priority::Background)
        .read_folder_of(file)
        .spawn(&mut command)
        .map_err(FingerprintError::Spawn)?
        .wait_with_output()
        .await
        .map_err(FingerprintError::Spawn)?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(FingerprintError::Failed(message));
    }
    Ok(parse_raw(&output.stdout))
}

/// Raw fingerprint bytes as points (a trailing partial point is dropped).
#[must_use]
pub fn parse_raw(bytes: &[u8]) -> Vec<u32> {
    let (chunks, _rest) = bytes.as_chunks::<4>();
    chunks
        .iter()
        .map(|chunk| u32::from_le_bytes(*chunk))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_points_are_little_endian() {
        assert_eq!(parse_raw(&[1, 0, 0, 0, 0, 0, 0, 0x80, 9]), [1, 0x8000_0000]);
    }
}
