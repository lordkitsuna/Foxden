//! `FfmpegBinary`: the jellyfin-ffmpeg executable found and checked at
//! startup as `MediaEncoder.SetFFmpegPath` does: the first of the
//! `--ffmpeg` startup option (`JELLYFIN_FFMPEG`), the `encoding`
//! configuration's `EncoderAppPath`, or `ffmpeg` on `$PATH` is the one
//! tried (a bad one is not passed over), and it must report a version of
//! at least 4.4 (`EncoderValidator.ValidateVersion`). ffprobe is the file
//! beside it. Whether it pauses on `p` is read from its runtime key help
//! (`CheckSupportedRuntimeKey`).

use std::fmt;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use crate::bitstream_options::BitstreamOptions;

/// `EncoderValidator.MinVersion`.
const MIN_VERSION: [u32; 2] = [4, 4];

/// The server's environment variables a startup probe keeps: what finds
/// ffmpeg and its libraries. The probes read no media and start no
/// hardware, so they need nothing more, and the server's own
/// (`DATABASE_URL` holds the database password) never reach them.
const PROBE_VARIABLES: [&str; 2] = ["PATH", "LD_LIBRARY_PATH"];

/// `_ffmpegMinimumLibraryVersions`: checked when the first line names no
/// version.
const MIN_LIBRARIES: [(&str, [u32; 2]); 8] = [
    ("libavutil", [56, 70]),
    ("libavcodec", [58, 134]),
    ("libavformat", [58, 76]),
    ("libavdevice", [58, 13]),
    ("libavfilter", [7, 110]),
    ("libswscale", [5, 9]),
    ("libswresample", [3, 9]),
    ("libpostproc", [55, 9]),
];

/// Where the path tried came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegSource {
    /// `--ffmpeg` or `JELLYFIN_FFMPEG`.
    StartupOption,
    /// The `encoding` configuration's `EncoderAppPath`.
    EncodingConfig,
    /// `ffmpeg` found through `$PATH`.
    SystemPath,
}

impl fmt::Display for FfmpegSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::StartupOption => "command line or environment variable",
            Self::EncodingConfig => "encoding configuration",
            Self::SystemPath => "system $PATH",
        })
    }
}

/// A checked ffmpeg and the ffprobe beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegBinary {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// The version reported (or 4.4 when only the libraries were checked).
    pub version: Vec<u32>,
    /// `IsPkeyPauseSupported`: its runtime keys include `p`.
    pub pause_key_supported: bool,
    /// The bitstream filter options it has (dynamic HDR metadata removal).
    pub bitstream_options: BitstreamOptions,
    /// It has jellyfin-ffmpeg's `tonemapx` filter (software tone mapping).
    pub tonemapx_supported: bool,
}

/// The keys that pause and resume a running ffmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseKeys {
    pub pause: &'static str,
    pub resume: &'static str,
}

/// No usable ffmpeg.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("FFmpeg: path {path} set by {origin} is invalid: {reason}")]
pub struct FfmpegMissing {
    pub path: String,
    pub origin: FfmpegSource,
    pub reason: String,
}

impl FfmpegBinary {
    /// The ffmpeg chosen and checked as Jellyfin does (blocking: runs
    /// `ffmpeg -version`, then asks a short run for its runtime keys).
    ///
    /// # Errors
    /// The chosen path does not run or reports an unsupported version.
    pub fn find(startup: Option<&str>, configured: Option<&str>) -> Result<Self, FfmpegMissing> {
        let (path, origin) = match (
            startup.filter(|path| !path.is_empty()),
            configured.filter(|path| !path.is_empty()),
        ) {
            (Some(path), _) => (path, FfmpegSource::StartupOption),
            (None, Some(path)) => (path, FfmpegSource::EncodingConfig),
            (None, None) => ("ffmpeg", FfmpegSource::SystemPath),
        };
        let missing = |reason: String| FfmpegMissing {
            path: path.to_owned(),
            origin,
            reason,
        };
        let output = probe_command(path)
            .arg("-version")
            .stderr(Stdio::null())
            .output()
            .map_err(|error| missing(error.to_string()))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let version = validate(&text).map_err(missing)?;
        let pause_key_supported = runtime_key_supported(path, &version, "p      pause transcoding");
        Ok(Self {
            ffmpeg: PathBuf::from(path),
            ffprobe: ffprobe_beside(Path::new(path)),
            version,
            pause_key_supported,
            bitstream_options: BitstreamOptions::probe(path),
            tonemapx_supported: has_filter(path, "tonemapx"),
        })
    }

    /// The throttler's keys (`StartThrottler`): `p` and `u` when
    /// supported, else `c` and a newline on ffmpeg 6.1 or older; `None`
    /// (no throttling) otherwise.
    #[must_use]
    pub fn pause_keys(&self) -> Option<PauseKeys> {
        if self.pause_key_supported {
            Some(PauseKeys {
                pause: "p",
                resume: "u",
            })
        } else if self.version.as_slice() <= [6, 1].as_slice() {
            Some(PauseKeys {
                pause: "c",
                resume: "\n",
            })
        } else {
            None
        }
    }
}

/// Whether `ffmpeg -filters` lists `filter` (`GetFFmpegFilters`;
/// blocking).
fn has_filter(path: &str, filter: &str) -> bool {
    let Ok(output) = probe_command(path)
        .args(["-hide_banner", "-filters"])
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let found = text
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(filter));
    if !found {
        tracing::warn!(filter, "ffmpeg filter not available");
    }
    found
}

/// `CheckSupportedRuntimeKey`: runs a null encode, asks for the key help
/// with `?` and looks for `description`. Jellyfin lets the encode run to
/// its end (seconds); a `q` after the `?` ends it once the help is out.
fn runtime_key_supported(path: &str, version: &[u32], description: &str) -> bool {
    // ffmpeg 7's threaded command line reads keys less often.
    let duration = if version >= [7, 0].as_slice() {
        10_000
    } else {
        1000
    };
    let input = format!("nullsrc=s=1x1:d={duration}");
    let child = probe_command(path)
        .args([
            "-hide_banner",
            "-f",
            "lavfi",
            "-i",
            &input,
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"?q");
    }
    // Bytes, not text: one byte of another encoding would leave nothing.
    let mut output = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_end(&mut output);
    }
    let _ = child.wait();
    String::from_utf8_lossy(&output).contains(description)
}

/// A startup probe of `program` (blocking, not through
/// `foxden_os::Confinement`: it parses no media): no input and only the
/// [`PROBE_VARIABLES`] of the server's environment.
pub(crate) fn probe_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env_clear().stdin(Stdio::null());
    for name in PROBE_VARIABLES {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// `ValidateVersionInternal`: the version, or why it is not accepted.
///
/// # Errors
/// avconv, no version, or one below 4.4.
pub fn validate(output: &str) -> Result<Vec<u32>, String> {
    if output.trim().is_empty() {
        return Err("the process returned no result".to_owned());
    }
    if output.to_ascii_lowercase().contains("libav developers") {
        return Err("avconv instead of ffmpeg is not supported".to_owned());
    }
    let version = version_of(output).ok_or_else(|| {
        format!(
            "unknown version; the minimum is {}.{}",
            MIN_VERSION[0], MIN_VERSION[1]
        )
    })?;
    if version.as_slice() < MIN_VERSION.as_slice() {
        return Err(format!("version {version:?} is below {MIN_VERSION:?}"));
    }
    Ok(version)
}

/// `GetFFmpegVersionInternal`: `ffmpeg version n?X.Y[.Z…]` at the start;
/// else 4.4 when every library meets its minimum.
#[must_use]
pub fn version_of(output: &str) -> Option<Vec<u32>> {
    if let Some(rest) = output.strip_prefix("ffmpeg version ") {
        let rest = rest.strip_prefix('n').unwrap_or(rest);
        let end = rest
            .find(|character: char| !character.is_ascii_digit() && character != '.')
            .unwrap_or(rest.len());
        // `Version.TryParse`: two to four numbers, no empty part.
        let parts: Option<Vec<u32>> = rest[..end]
            .split('.')
            .map(|part| part.parse().ok())
            .collect();
        if let Some(parts) = parts.filter(|parts| (2..=4).contains(&parts.len())) {
            return Some(parts);
        }
    }
    let libraries_ok = MIN_LIBRARIES.iter().all(|(name, minimum)| {
        library_version(output, name).is_some_and(|found| found >= *minimum)
    });
    libraries_ok.then(|| MIN_VERSION.to_vec())
}

/// `lib… major. minor` from the version output.
fn library_version(output: &str, name: &str) -> Option<[u32; 2]> {
    for line in output.lines() {
        let Some(rest) = line.trim_start().strip_prefix(name) else {
            continue;
        };
        let mut numbers = rest
            .split(|character: char| !character.is_ascii_digit())
            .filter(|part| !part.is_empty());
        let major = numbers.next()?.parse().ok()?;
        let minor = numbers.next()?.parse().ok()?;
        return Some([major, minor]);
    }
    None
}

/// The ffprobe beside `ffmpeg`: its file name replaced, the extension
/// kept (`FfprobePathRegex`).
#[must_use]
pub fn ffprobe_beside(ffmpeg: &Path) -> PathBuf {
    let name = match ffmpeg.extension().and_then(|extension| extension.to_str()) {
        Some(extension) => format!("ffprobe.{extension}"),
        None => "ffprobe".to_owned(),
    };
    match ffmpeg
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

#[cfg(test)]
mod tests {
    use crate::bitstream_options::BitstreamOptions;
    use std::path::Path;
    use std::path::PathBuf;

    use super::FfmpegBinary;

    #[test]
    fn versions() {
        assert_eq!(
            super::version_of("ffmpeg version 7.1.4-Jellyfin Copyright (c) 2000-2026"),
            Some(vec![7, 1, 4])
        );
        assert_eq!(
            super::version_of("ffmpeg version n6.0 Copyright"),
            Some(vec![6, 0])
        );
        let libraries = "ffmpeg version git-abc\nlibavutil      59.  8.100\nlibavcodec     61.  3.100\n\
                         libavformat    61.  1.100\nlibavdevice    61.  1.100\nlibavfilter    10.  1.100\n\
                         libswscale      8.  1.100\nlibswresample   5.  1.100\nlibpostproc    58.  1.100\n";
        assert_eq!(
            super::version_of(libraries),
            Some(vec![4, 4]),
            "the libraries are new enough"
        );
        assert_eq!(
            super::version_of("ffmpeg version git-abc\nlibavutil 59. 8.100\n"),
            None
        );
        assert!(
            super::validate("ffmpeg version 4.3.1 Copyright").is_err(),
            "below 4.4"
        );
        assert!(super::validate("avconv version 12, Copyright (c) the Libav developers").is_err());
        assert!(super::validate("").is_err());
    }

    #[test]
    fn pause_keys() {
        let binary = |version: Vec<u32>, pause_key_supported| FfmpegBinary {
            ffmpeg: PathBuf::from("ffmpeg"),
            ffprobe: PathBuf::from("ffprobe"),
            version,
            pause_key_supported,
            bitstream_options: BitstreamOptions::default(),
            tonemapx_supported: false,
        };
        let keys = |found: FfmpegBinary| found.pause_keys().map(|keys| (keys.pause, keys.resume));
        assert_eq!(keys(binary(vec![7, 1, 4], true)), Some(("p", "u")));
        assert_eq!(keys(binary(vec![6, 1], false)), Some(("c", "\n")));
        assert_eq!(
            keys(binary(vec![6, 1, 1], false)),
            None,
            "after 6.1 only p pauses"
        );
    }

    /// The probes see only `PATH` and `LD_LIBRARY_PATH` (`env` prints
    /// what a probe would get; the tests' environment has more).
    #[cfg(unix)]
    #[test]
    fn probes_get_only_the_paths() {
        let Ok(output) = super::probe_command("env").output() else {
            return;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut names = Vec::new();
        for line in text.lines() {
            if let Some((name, _)) = line.split_once('=') {
                names.push(name.to_owned());
            }
        }
        for name in &names {
            assert!(
                super::PROBE_VARIABLES.contains(&name.as_str()),
                "{name} reached the probe: {names:?}"
            );
        }
        if std::env::var_os("PATH").is_some() {
            assert!(names.iter().any(|name| name == "PATH"), "{names:?}");
        }
    }

    #[test]
    fn ffprobe_paths() {
        assert_eq!(
            super::ffprobe_beside(Path::new("/usr/lib/jellyfin-ffmpeg/ffmpeg")),
            PathBuf::from("/usr/lib/jellyfin-ffmpeg/ffprobe")
        );
        assert_eq!(
            super::ffprobe_beside(Path::new("ffmpeg")),
            PathBuf::from("ffprobe")
        );
        assert_eq!(
            super::ffprobe_beside(Path::new("C/ff/ffmpeg.exe")),
            PathBuf::from("C/ff/ffprobe.exe")
        );
    }
}
