//! `Subtitle` and `Paragraph` of libse: what its loaders fill. One
//! `LibseSubtitle` is shared by every loader `SubtitleEditParser` tries for
//! an extension, so a loader that does not clear it adds to what an
//! earlier one left.

use crate::subtitles::time_code::TimeCode;

/// A libse paragraph (the fields Jellyfin reads).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Paragraph {
    pub number: i32,
    pub text: String,
    pub start: TimeCode,
    pub end: TimeCode,
}

impl Paragraph {
    /// `Paragraph.IsDefault`.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.start.total_milliseconds.abs() < 0.01
            && self.end.total_milliseconds.abs() < 0.01
            && self.text.is_empty()
    }
}

/// A libse subtitle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibseSubtitle {
    pub paragraphs: Vec<Paragraph>,
    /// `Subtitle.Header`; only whether it is set matters here.
    pub header: Option<String>,
}

impl LibseSubtitle {
    /// `Renumber()`: 1, 2, 3, ….
    pub fn renumber(&mut self) {
        for (position, paragraph) in self.paragraphs.iter_mut().enumerate() {
            paragraph.number = i32::try_from(position + 1).unwrap_or(i32::MAX);
        }
    }
}
