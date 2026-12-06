//! `FfmpegBinary`: the jellyfin-ffmpeg executable found and checked at
//! startup as `MediaEncoder.SetFFmpegPath` does: the first of the
//! `--ffmpeg` startup option (`JELLYFIN_FFMPEG`), the `encoding`
//! configuration's `EncoderAppPath`, or `ffmpeg` on `$PATH` is the one
//! tried (a bad one is not passed over), and it must report a version of
//! at least 4.4 (`EncoderValidator.ValidateVersion`). ffprobe is the file
//! beside it.

use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

/// `EncoderValidator.MinVersion`.
const MIN_VERSION: [u32; 2] = [4, 4];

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
    /// `ffmpeg -version`).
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
        let output = Command::new(path)
            .arg("-version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| missing(error.to_string()))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let version = validate(&text).map_err(missing)?;
        Ok(Self {
            ffmpeg: PathBuf::from(path),
            ffprobe: ffprobe_beside(Path::new(path)),
            version,
        })
    }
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
    use std::path::Path;
    use std::path::PathBuf;

    use super::ffprobe_beside;
    use super::validate;
    use super::version_of;

    #[test]
    fn versions() {
        assert_eq!(
            version_of("ffmpeg version 7.1.4-Jellyfin Copyright (c) 2000-2026"),
            Some(vec![7, 1, 4])
        );
        assert_eq!(
            version_of("ffmpeg version n6.0 Copyright"),
            Some(vec![6, 0])
        );
        let libraries = "ffmpeg version git-abc\nlibavutil      59.  8.100\nlibavcodec     61.  3.100\n\
                         libavformat    61.  1.100\nlibavdevice    61.  1.100\nlibavfilter    10.  1.100\n\
                         libswscale      8.  1.100\nlibswresample   5.  1.100\nlibpostproc    58.  1.100\n";
        assert_eq!(
            version_of(libraries),
            Some(vec![4, 4]),
            "the libraries are new enough"
        );
        assert_eq!(
            version_of("ffmpeg version git-abc\nlibavutil 59. 8.100\n"),
            None
        );
        assert!(
            validate("ffmpeg version 4.3.1 Copyright").is_err(),
            "below 4.4"
        );
        assert!(validate("avconv version 12, Copyright (c) the Libav developers").is_err());
        assert!(validate("").is_err());
    }

    #[test]
    fn ffprobe_paths() {
        assert_eq!(
            ffprobe_beside(Path::new("/usr/lib/jellyfin-ffmpeg/ffmpeg")),
            PathBuf::from("/usr/lib/jellyfin-ffmpeg/ffprobe")
        );
        assert_eq!(
            ffprobe_beside(Path::new("ffmpeg")),
            PathBuf::from("ffprobe")
        );
        assert_eq!(
            ffprobe_beside(Path::new("C/ff/ffmpeg.exe")),
            PathBuf::from("C/ff/ffprobe.exe")
        );
    }
}
