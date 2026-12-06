//! Text and picture subtitle formats (`MediaStream.IsTextFormat`,
//! `IsTextSubtitleStream`, `SupportsSubtitleConversionTo`).

use jf_core::MediaStream;
use jf_core::MediaStreamType;

/// `IsTextFormat`: everything but PGS, DVD and DVB pictures (`sup`,
/// `sub`). No format counts as text. (Jellyfin also lets any name with
/// `microdvd` through; none of the picture names contains it.)
#[must_use]
pub fn is_text_format(format: Option<&str>) -> bool {
    let codec = format.unwrap_or_default().to_ascii_lowercase();
    !(codec.contains("pgs")
        || codec.contains("dvdsub")
        || codec.contains("dvbsub")
        || codec == "sup"
        || codec == "sub")
}

/// `IsPgsFormat`.
#[must_use]
pub fn is_pgs_format(format: Option<&str>) -> bool {
    let codec = format.unwrap_or_default();
    codec.to_ascii_lowercase().contains("pgs") || codec.eq_ignore_ascii_case("sup")
}

/// Whether `stream` is a subtitle stream whose format is known (or that
/// is external).
fn is_known_subtitle(stream: &MediaStream) -> bool {
    stream.kind == MediaStreamType::Subtitle
        && (stream.is_external
            || stream
                .codec
                .as_deref()
                .is_some_and(|codec| !codec.is_empty()))
}

/// `IsTextSubtitleStream`.
#[must_use]
pub fn is_text_subtitle_stream(stream: &MediaStream) -> bool {
    is_known_subtitle(stream) && is_text_format(stream.codec.as_deref())
}

/// `IsPgsSubtitleStream`.
#[must_use]
pub fn is_pgs_subtitle_stream(stream: &MediaStream) -> bool {
    is_known_subtitle(stream) && is_pgs_format(stream.codec.as_deref())
}

/// `SupportsSubtitleConversionTo`: text subtitles convert, except from or
/// to ASS/SSA.
#[must_use]
pub fn supports_conversion_to(stream: &MediaStream, to_codec: Option<&str>) -> bool {
    let is_ass = |codec: Option<&str>| {
        codec.is_some_and(|codec| {
            codec.eq_ignore_ascii_case("ass") || codec.eq_ignore_ascii_case("ssa")
        })
    };
    is_text_subtitle_stream(stream) && !is_ass(stream.codec.as_deref()) && !is_ass(to_codec)
}

#[cfg(test)]
mod tests {
    use jf_core::MediaStream;
    use jf_core::MediaStreamType;

    use super::is_pgs_subtitle_stream;
    use super::is_text_format;
    use super::is_text_subtitle_stream;
    use super::supports_conversion_to;

    fn subtitle(codec: Option<&str>) -> MediaStream {
        let mut stream = MediaStream::new(2, MediaStreamType::Subtitle);
        stream.codec = codec.map(str::to_owned);
        stream
    }

    #[test]
    fn formats() {
        assert!(is_text_format(Some("subrip")));
        assert!(is_text_format(None));
        assert!(is_text_format(Some("MicroDVD")));
        for picture in [
            "hdmv_pgs_subtitle",
            "dvd_subtitle",
            "DVDSUB",
            "dvb_subtitle",
            "dvbsub",
            "SUP",
            "sub",
        ] {
            let expected = picture == "dvd_subtitle" || picture == "dvb_subtitle";
            assert_eq!(is_text_format(Some(picture)), expected, "{picture}");
        }
    }

    #[test]
    fn streams() {
        assert!(is_text_subtitle_stream(&subtitle(Some("srt"))));
        assert!(!is_text_subtitle_stream(&subtitle(None)), "unknown codec");
        assert!(!is_text_subtitle_stream(&subtitle(Some(""))));
        let mut external = subtitle(None);
        external.is_external = true;
        assert!(is_text_subtitle_stream(&external));
        let mut audio = subtitle(Some("srt"));
        audio.kind = MediaStreamType::Audio;
        assert!(!is_text_subtitle_stream(&audio));
        assert!(!is_pgs_subtitle_stream(&audio));
        assert!(is_pgs_subtitle_stream(&subtitle(Some("PGSSUB"))));
        assert!(is_pgs_subtitle_stream(&subtitle(Some("sup"))));
        assert!(!is_pgs_subtitle_stream(&subtitle(Some("srt"))));
        assert!(!is_pgs_subtitle_stream(&subtitle(None)));
    }

    #[test]
    fn conversions() {
        let srt = subtitle(Some("srt"));
        assert!(supports_conversion_to(&srt, Some("vtt")));
        assert!(supports_conversion_to(&srt, None));
        assert!(!supports_conversion_to(&srt, Some("ASS")));
        assert!(!supports_conversion_to(&srt, Some("ssa")));
        assert!(!supports_conversion_to(&subtitle(Some("SSA")), Some("vtt")));
        assert!(!supports_conversion_to(&subtitle(Some("ass")), Some("vtt")));
        assert!(!supports_conversion_to(
            &subtitle(Some("pgssub")),
            Some("vtt")
        ));
    }
}
