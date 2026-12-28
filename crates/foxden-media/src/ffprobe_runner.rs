//! `FfprobeRunner`: jellyfin-ffmpeg's ffprobe (the program beside the
//! ffmpeg found at startup, `FfmpegBinary::ffprobe`) run on a media file
//! the native probe does not read (`ProbeError::Unsupported`, ADR 0009).
//! It runs as Jellyfin's `MediaEncoder.GetMediaInfoInternal` runs it on
//! every file: `-analyzeduration 200M -probesize 1G` (Jellyfin's startup
//! defaults, which the transcode command lines use too), the file as a
//! `file:` input, and `-print_format json -show_streams -show_chapters
//! -show_format`, whose answer `ProbeResult::from_ffprobe_json` reads.
//! Jellyfin also asks for the first video frame (`-show_frames
//! -only_first_vframe`) to see HDR10+; a `ProbeResult` carries no frames
//! and native probes do not report HDR10+ either, so that is left out.
//!
//! ffprobe parses files no one vetted: it runs confined as ffmpeg's
//! background work does (`foxden_os::Confinement`: background priority,
//! reading only the media's folder, writing nothing, no network), and is
//! killed when it runs past its time limit (a stalled network share, a
//! pipe) or prints more than [`ANSWER_LIMIT`].

use std::io;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use foxden_os::Confinement;
use foxden_os::Priority;
use foxden_probe::ProbeError;
use foxden_probe::ProbeResult;

use crate::ffmpeg_input;

/// How long one probe may take by default: ffprobe reads a few
/// megabytes of a file and its end, seconds even on network storage.
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// The most bytes of JSON read from ffprobe.
pub const ANSWER_LIMIT: usize = 64 * 1024 * 1024;

/// The most bytes of ffprobe's error output kept for the log.
const ERROR_LIMIT: usize = 4096;

/// Jellyfin's startup defaults `FFmpeg:analyzeduration` and
/// `FFmpeg:probesize` (as `TranscodeSettings::default`).
const ANALYZE_DURATION: &str = "200M";
const PROBE_SIZE: &str = "1G";

/// An ffprobe that runs, and its time limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfprobeRunner {
    program: PathBuf,
    timeout: Duration,
}

/// Why ffprobe gave no probe.
#[derive(Debug, thiserror::Error)]
pub enum FfprobeError {
    #[error("cannot run ffprobe: {0}")]
    Spawn(#[source] io::Error),
    #[error("cannot read ffprobe's answer: {0}")]
    Read(#[source] io::Error),
    #[error("ffprobe did not answer within {0:?}")]
    TimedOut(Duration),
    #[error("ffprobe's answer is longer than {ANSWER_LIMIT} bytes")]
    TooLarge,
    #[error("ffprobe failed ({status}): {message}")]
    Failed { status: ExitStatus, message: String },
    #[error(transparent)]
    Answer(ProbeError),
}

/// What an ffprobe that ended printed.
struct Finished {
    status: ExitStatus,
    answer: Vec<u8>,
    errors: Vec<u8>,
}

impl FfprobeRunner {
    /// The ffprobe at `program`, once `ffprobe -version` runs there
    /// (blocking), with the default time limit.
    ///
    /// # Errors
    /// It does not start, or fails.
    pub fn try_new(program: &Path) -> Result<Self, FfprobeError> {
        let output = Command::new(program)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(FfprobeError::Spawn)?;
        if !output.status.success() {
            return Err(FfprobeError::Failed {
                status: output.status,
                message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        Ok(Self {
            program: program.to_path_buf(),
            timeout: TIMEOUT,
        })
    }

    /// This runner with the time limit `timeout`.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// ffprobe's probe of `file`. Blocking: call it from a blocking
    /// thread.
    ///
    /// # Errors
    /// ffprobe does not start, fails (an unreadable or broken file), runs
    /// past the time limit, or answers with too much or no valid JSON.
    pub fn probe(&self, file: &Path) -> Result<ProbeResult, FfprobeError> {
        let mut command = self.command(file);
        let mut child = Confinement::for_program(&self.program, Priority::Background)
            .read_folder_of(file)
            .spawn_std(&mut command)
            .map_err(FfprobeError::Spawn)?;
        let finished = collect(&mut child, self.timeout)?;
        if !finished.status.success() {
            return Err(FfprobeError::Failed {
                status: finished.status,
                message: String::from_utf8_lossy(&finished.errors).trim().to_owned(),
            });
        }
        ProbeResult::from_ffprobe_json(&finished.answer).map_err(FfprobeError::Answer)
    }

    /// The command line, Jellyfin's but for the frames.
    fn command(&self, file: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args([
                "-hide_banner",
                "-v",
                "error",
                "-analyzeduration",
                ANALYZE_DURATION,
                "-probesize",
                PROBE_SIZE,
                "-i",
            ])
            .arg(ffmpeg_input::local_file(file))
            .args([
                "-print_format",
                "json",
                "-show_streams",
                "-show_chapters",
                "-show_format",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

/// Reads what `child` prints until it ends and waits for it; kills it
/// first when it runs past `timeout` or its answer past [`ANSWER_LIMIT`].
fn collect(child: &mut Child, timeout: Duration) -> Result<Finished, FfprobeError> {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    thread::scope(|scope| -> Result<Finished, FfprobeError> {
        let (sender, receiver) = mpsc::channel();
        scope.spawn(move || {
            let answer = match stdout {
                Some(stdout) => read_at_most(stdout, ANSWER_LIMIT),
                None => Ok(Some(Vec::new())),
            };
            // The receiver is gone once the time ran out.
            let _ = sender.send(answer);
        });
        // Read all the while, so a full pipe never holds ffprobe up.
        let errors = scope.spawn(move || match stderr {
            Some(stderr) => read_head(stderr, ERROR_LIMIT),
            None => Vec::new(),
        });
        let answer = receiver.recv_timeout(timeout);
        if !matches!(answer, Ok(Ok(Some(_)))) {
            // Over time, over the limit or unreadable: not worth waiting for.
            let _ = child.kill();
        }
        let status = child.wait().map_err(FfprobeError::Spawn)?;
        let errors = errors.join().unwrap_or_default();
        let answer = match answer {
            Ok(Ok(Some(answer))) => answer,
            Ok(Ok(None)) => return Err(FfprobeError::TooLarge),
            Ok(Err(error)) => return Err(FfprobeError::Read(error)),
            Err(_) => return Err(FfprobeError::TimedOut(timeout)),
        };
        Ok(Finished {
            status,
            answer,
            errors,
        })
    })
}

/// All of `reader` when it holds at most `limit` bytes; `None` (the rest
/// left unread) when it holds more.
fn read_at_most(reader: impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let most = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    reader.take(most).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= limit).then_some(bytes))
}

/// The first `limit` bytes of `reader`, which is read to its end.
fn read_head(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut head = Vec::new();
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    let _ = reader.by_ref().take(limit).read_to_end(&mut head);
    let _ = io::copy(&mut reader, &mut io::sink());
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_past_the_limit_are_refused() {
        let read = |text: &'static [u8]| read_at_most(text, 4).expect("reads");
        assert_eq!(read(&b"{}"[..]), Some(b"{}".to_vec()));
        assert_eq!(
            read(&b"{ }\n"[..]),
            Some(b"{ }\n".to_vec()),
            "the limit itself"
        );
        assert_eq!(read(&b"{  }\n"[..]), None, "one byte more");
    }

    #[test]
    fn error_output_keeps_its_start() {
        assert_eq!(read_head(&b"Invalid data found"[..], 7), b"Invalid");
        assert_eq!(read_head(&b"short"[..], 64), b"short");
    }

    #[test]
    fn the_file_is_a_file_input_after_the_probe_limits() {
        let runner = FfprobeRunner {
            program: PathBuf::from("ffprobe"),
            timeout: TIMEOUT,
        };
        let command = runner.command(Path::new("/media/Show/concat:a.ts"));
        let arguments: Vec<String> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            arguments.join(" "),
            "-hide_banner -v error -analyzeduration 200M -probesize 1G \
             -i file:/media/Show/concat:a.ts -print_format json -show_streams \
             -show_chapters -show_format"
        );
    }
}
