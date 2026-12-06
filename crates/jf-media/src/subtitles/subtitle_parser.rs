//! `SubtitleEditParser.Parse`: a subtitle file read by the libse loaders
//! registered for its extension. Implemented: `srt` (P11.5a1); `ass`,
//! `ssa` and `vtt` come with P11.5a2. libse knows more extensions (MicroDVD
//! `.sub`, SAMI, TTML and others); those are not read natively yet.

use crate::subtitles::sub_rip::SubRip;
use crate::subtitles::subtitle_error::SubtitleError;
use crate::subtitles::subtitle_track::SubtitleEvent;
use crate::subtitles::subtitle_track::SubtitleTrack;
use crate::subtitles::text_lines;

/// Whether a loader reads `extension` (`SupportsFileExtension`).
#[must_use]
pub fn supports_extension(extension: &str) -> bool {
    extension.eq_ignore_ascii_case("srt")
}

/// The events of the file `bytes` with the extension `extension`
/// (without the dot).
///
/// # Errors
/// No loader reads the extension, or the file holds no paragraph.
pub fn parse(bytes: &[u8], extension: &str) -> Result<SubtitleTrack, SubtitleError> {
    if !supports_extension(extension) {
        return Err(SubtitleError::UnsupportedExtension(extension.to_owned()));
    }
    let lines = text_lines::read_all_lines(bytes);
    let paragraphs = SubRip::load(&lines).into_paragraphs();
    if paragraphs.is_empty() {
        return Err(SubtitleError::NoParagraphs(extension.to_owned()));
    }
    let mut events = Vec::with_capacity(paragraphs.len());
    for paragraph in paragraphs {
        events.push(SubtitleEvent {
            id: paragraph.number.to_string(),
            text: paragraph.text,
            start_ticks: paragraph.start.to_ticks(),
            end_ticks: paragraph.end.to_ticks(),
        });
    }
    Ok(SubtitleTrack { events })
}
