//! `MatroskaChapter`: the top-level atoms of every edition, as ffmpeg's
//! demuxer reads them (nested atoms are ignored).

use crate::ProbeError;
use crate::matroska::element;
use crate::matroska::ids;

/// One `ChapterAtom`; times in nanoseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatroskaChapter {
    pub uid: u64,
    pub start: Option<u64>,
    pub end: Option<u64>,
    /// The last display's string.
    pub title: Option<String>,
}

impl MatroskaChapter {
    /// The atoms of a `Chapters` element's data, in order.
    ///
    /// # Errors
    /// An element is invalid.
    pub fn parse_all(data: &[u8]) -> Result<Vec<Self>, ProbeError> {
        let mut chapters = Vec::new();
        for edition in element::elements(data)?
            .iter()
            .filter(|found| found.id == ids::EDITION_ENTRY)
        {
            for atom in element::elements(edition.data)?
                .iter()
                .filter(|found| found.id == ids::CHAPTER_ATOM)
            {
                let children = element::elements(atom.data)?;
                let mut title = None;
                for display in children
                    .iter()
                    .filter(|found| found.id == ids::CHAPTER_DISPLAY)
                {
                    if let Some(string) =
                        element::last(&element::elements(display.data)?, ids::CHAP_STRING)
                    {
                        title = Some(element::text(string));
                    }
                }
                chapters.push(Self {
                    uid: element::last(&children, ids::CHAPTER_UID).map_or(0, element::unsigned),
                    start: element::last(&children, ids::CHAPTER_TIME_START).map(element::unsigned),
                    end: element::last(&children, ids::CHAPTER_TIME_END).map(element::unsigned),
                    title,
                });
            }
        }
        Ok(chapters)
    }
}
