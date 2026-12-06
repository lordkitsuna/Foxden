//! `ExtractedFormat`: what an embedded subtitle track is extracted to
//! (`SubtitleEncoder.GetExtractableSubtitleFormat` and
//! `GetExtractableSubtitleFileExtension`).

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
            "pgssub" | "hdmv_pgs_subtitle" => Self::PgsSub,
            _ => Self::Srt,
        }
    }

    /// `IsCodecCopyable`: copied (`-c:s copy`) rather than converted
    /// (`-c:s srt`).
    #[must_use]
    pub fn copies(codec: &str) -> bool {
        let lower = codec.to_ascii_lowercase();
        matches!(
            lower.as_str(),
            "ass" | "ssa" | "srt" | "subrip" | "pgssub" | "hdmv_pgs_subtitle"
        )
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

#[cfg(test)]
mod tests {
    use super::ExtractedFormat;

    #[test]
    fn formats() {
        assert_eq!(ExtractedFormat::for_codec("mov_text"), ExtractedFormat::Srt);
        assert_eq!(ExtractedFormat::for_codec("PGSSUB").extension(), "sup");
        assert!(
            ExtractedFormat::copies("SubRip") && !ExtractedFormat::copies("webvtt"),
            "copies"
        );
    }
}
