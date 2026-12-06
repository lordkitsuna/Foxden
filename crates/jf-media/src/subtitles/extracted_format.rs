//! `ExtractedFormat`: what an embedded subtitle track is extracted to
//! (`SubtitleEncoder.GetExtractableSubtitleFormat` and
//! `GetExtractableSubtitleFileExtension`), and where it is cached
//! (`PathManager.GetSubtitlePath`).

use std::path::Path;
use std::path::PathBuf;

use uuid::Uuid;

/// An extracted track's format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractedFormat {
    /// SubRip, copied or (other text codecs) converted.
    Srt,
    Ass,
    Ssa,
    /// PGS, copied (`.sup`).
    PgsSub,
}

impl ExtractedFormat {
    /// The format a track of `codec` is extracted to.
    #[must_use]
    pub fn for_codec(codec: &str) -> Self {
        let lower = codec.to_ascii_lowercase();
        match lower.as_str() {
            "ass" => Self::Ass,
            "ssa" => Self::Ssa,
            "pgssub" => Self::PgsSub,
            _ => Self::Srt,
        }
    }

    /// `IsCodecCopyable`: copied (`-c:s copy`) rather than converted
    /// (`-c:s srt`).
    #[must_use]
    pub fn copies(codec: &str) -> bool {
        let lower = codec.to_ascii_lowercase();
        matches!(lower.as_str(), "ass" | "ssa" | "srt" | "subrip" | "pgssub")
    }

    /// The format name `SubtitleInfo.Format` carries.
    #[must_use]
    pub fn format(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Ass => "ass",
            Self::Ssa => "ssa",
            Self::PgsSub => "pgssub",
        }
    }

    /// The cache file's extension (`sup` for PGS).
    #[must_use]
    pub fn extension(self) -> &'static str {
        match self {
            Self::PgsSub => "sup",
            other => other.format(),
        }
    }
}

/// `<data>/subtitles/<id[..2]>/<id>/<index>.<extension>`, the id in its
/// hyphenated form.
#[must_use]
pub fn cache_path(data_dir: &Path, media_source_id: Uuid, index: i32, extension: &str) -> PathBuf {
    let id = media_source_id.hyphenated().to_string();
    data_dir
        .join("subtitles")
        .join(&id[..2])
        .join(&id)
        .join(format!("{index}.{extension}"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use uuid::Uuid;

    use super::ExtractedFormat;
    use super::cache_path;

    #[test]
    fn formats_and_paths() {
        assert_eq!(ExtractedFormat::for_codec("mov_text"), ExtractedFormat::Srt);
        assert_eq!(ExtractedFormat::for_codec("PGSSUB").extension(), "sup");
        assert!(
            ExtractedFormat::copies("SubRip") && !ExtractedFormat::copies("webvtt"),
            "copies"
        );
        let id = Uuid::from_u128(0x27b4_761e_d47f_42c3_0be9_2677_56a9_d9c1);
        assert_eq!(
            cache_path(Path::new("/data"), id, 3, "srt"),
            Path::new("/data/subtitles/27/27b4761e-d47f-42c3-0be9-267756a9d9c1/3.srt")
        );
    }
}
