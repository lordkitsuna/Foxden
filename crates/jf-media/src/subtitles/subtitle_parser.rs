//! `SubtitleEditParser.Parse`: a subtitle file read by the libse 4.0.12
//! loaders registered for its extension, in turn, until one reports no
//! errors. They share one subtitle, so a loader that does not clear it
//! adds to what an earlier one read. Implemented: `srt`, `ass`, `ssa`,
//! `vtt`. libse knows more extensions (MicroDVD `.sub`, SAMI, TTML and
//! others); those are not read natively yet.

use crate::subtitles::libse_subtitle::LibseSubtitle;
use crate::subtitles::sub_rip::SubRip;
use crate::subtitles::substation_alpha;
use crate::subtitles::subtitle_error::SubtitleError;
use crate::subtitles::subtitle_track::SubtitleEvent;
use crate::subtitles::subtitle_track::SubtitleTrack;
use crate::subtitles::text_lines;
use crate::subtitles::web_vtt;
use crate::subtitles::web_vtt_numbered;

/// A libse loader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loader {
    SubRip,
    AdvancedSubStationAlpha,
    SubStationAlpha,
    WebVtt,
    WebVttFileWithLineNumber,
}

impl Loader {
    /// `LoadSubtitle`; the error count.
    fn load(self, subtitle: &mut LibseSubtitle, lines: &[String]) -> Result<usize, SubtitleError> {
        Ok(match self {
            Self::SubRip => SubRip::load_into(subtitle, lines),
            Self::AdvancedSubStationAlpha => substation_alpha::load_advanced(subtitle, lines),
            Self::SubStationAlpha => substation_alpha::load_classic(subtitle, lines),
            Self::WebVtt => web_vtt::load(subtitle, lines)
                .map_err(|_| SubtitleError::Unreadable("vtt".to_owned()))?,
            Self::WebVttFileWithLineNumber => web_vtt_numbered::load(subtitle, lines),
        })
    }
}

/// The loaders of an extension, in the order libse's types are listed.
fn loaders(extension: &str) -> &'static [Loader] {
    match extension.to_ascii_lowercase().as_str() {
        "srt" => &[Loader::SubRip],
        "ass" => &[Loader::AdvancedSubStationAlpha],
        "ssa" => &[Loader::SubStationAlpha],
        "vtt" => &[Loader::WebVtt, Loader::WebVttFileWithLineNumber],
        _ => &[],
    }
}

/// Whether a loader reads `extension` (`SupportsFileExtension`).
#[must_use]
pub fn supports_extension(extension: &str) -> bool {
    !loaders(extension).is_empty()
}

/// The events of the file `bytes` with the extension `extension`
/// (without the dot).
///
/// # Errors
/// No loader reads the extension, a loader throws, or the file holds no
/// paragraph.
pub fn parse(bytes: &[u8], extension: &str) -> Result<SubtitleTrack, SubtitleError> {
    let candidates = loaders(extension);
    if candidates.is_empty() {
        return Err(SubtitleError::UnsupportedExtension(extension.to_owned()));
    }
    let lines = text_lines::read_all_lines(bytes);
    let mut subtitle = LibseSubtitle::default();
    for loader in candidates {
        if loader.load(&mut subtitle, &lines)? == 0 {
            break;
        }
    }
    if subtitle.paragraphs.is_empty() {
        return Err(SubtitleError::NoParagraphs(extension.to_owned()));
    }
    let mut events = Vec::with_capacity(subtitle.paragraphs.len());
    for paragraph in subtitle.paragraphs {
        events.push(SubtitleEvent {
            id: paragraph.number.to_string(),
            text: paragraph.text,
            start_ticks: paragraph.start.to_ticks(),
            end_ticks: paragraph.end.to_ticks(),
        });
    }
    Ok(SubtitleTrack { events })
}
