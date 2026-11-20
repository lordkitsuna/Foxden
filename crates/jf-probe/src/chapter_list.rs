//! `ChapterList`: chapters as ffmpeg's demuxers add them
//! (`avpriv_new_chapter`) and as `compute_chapters_end` closes them.

use std::cmp::Ordering;

use crate::ChapterInfo;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::metadata::Metadata;
use crate::probe_result;
use crate::rational;
use crate::rational::Rational;

/// One chapter; `end` is `None` until closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub id: i64,
    pub time_base: Rational,
    pub start: i64,
    pub end: Option<i64>,
    pub tags: Metadata,
}

/// The file's chapters in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChapterList {
    pub chapters: Vec<Chapter>,
    ids_increase: bool,
}

impl ChapterList {
    /// `avpriv_new_chapter`: a chapter whose id is already present
    /// (checked once ids stop increasing) is replaced in place. An end
    /// before the start is refused. Returns the chapter's index.
    pub fn add(
        &mut self,
        id: i64,
        time_base: Rational,
        start: i64,
        end: Option<i64>,
        title: Option<&str>,
    ) -> Option<usize> {
        if end.is_some_and(|end| start > end) {
            return None;
        }
        let mut found = None;
        if self.chapters.is_empty() {
            self.ids_increase = true;
        } else if !self.ids_increase || self.chapters.last().is_some_and(|last| last.id >= id) {
            found = self.chapters.iter().rposition(|chapter| chapter.id == id);
            if found.is_none() {
                self.ids_increase = false;
            }
        }
        let index = found.unwrap_or_else(|| {
            self.chapters.push(Chapter {
                id,
                time_base,
                start,
                end,
                tags: Metadata::default(),
            });
            self.chapters.len() - 1
        });
        let chapter = &mut self.chapters[index];
        chapter.tags.set("title", title);
        (chapter.id, chapter.time_base, chapter.start, chapter.end) = (id, time_base, start, end);
        Some(index)
    }

    /// The index of the chapter with `id`.
    #[must_use]
    pub fn find(&self, id: i64) -> Option<usize> {
        self.chapters.iter().position(|chapter| chapter.id == id)
    }

    /// `compute_chapters_end`, then the chapters as ffprobe prints them.
    #[must_use]
    pub fn finish(mut self, format: &FormatTiming) -> Vec<ChapterInfo> {
        let file_end = format
            .duration
            .filter(|duration| *duration > 0)
            .map(|duration| duration + format.start.unwrap_or(0));
        let mut order: Vec<usize> = (0..self.chapters.len()).collect();
        order.sort_by(|left, right| compare_starts(&self.chapters[*left], &self.chapters[*right]));
        for (position, index) in order.iter().enumerate() {
            let chapter = &self.chapters[*index];
            if chapter.end.is_some() {
                continue;
            }
            let base = chapter.time_base;
            let mut end = file_end.map(|end| rational::rescale(end, base.den, base.num * MICROS));
            if let Some(next) = order.get(position + 1).map(|next| &self.chapters[*next]) {
                let next_start = rational::rescale(
                    next.start,
                    next.time_base.num * base.den,
                    next.time_base.den * base.num,
                );
                if next_start > chapter.start && end.is_none_or(|end| next_start < end) {
                    end = Some(next_start);
                }
            }
            let start = chapter.start;
            self.chapters[*index].end = Some(end.filter(|end| *end >= start).unwrap_or(start));
        }
        self.chapters
            .into_iter()
            .map(|chapter| {
                let (num, den) = (chapter.time_base.num, chapter.time_base.den);
                let end = chapter.end.unwrap_or(chapter.start);
                ChapterInfo {
                    id: chapter.id,
                    time_base: chapter.time_base.to_string(),
                    start: chapter.start,
                    start_time: probe_result::seconds_text(chapter.start, num, den),
                    end,
                    end_time: probe_result::seconds_text(end, num, den),
                    tags: chapter.tags.into_map(),
                }
            })
            .collect()
    }
}

/// `av_compare_ts` of two chapter starts.
fn compare_starts(left: &Chapter, right: &Chapter) -> Ordering {
    let left_value =
        i128::from(left.start) * i128::from(left.time_base.num) * i128::from(right.time_base.den);
    let right_value =
        i128::from(right.start) * i128::from(right.time_base.num) * i128::from(left.time_base.den);
    left_value.cmp(&right_value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLIS: Rational = Rational { num: 1, den: 1000 };

    #[test]
    fn open_ends_reuse_and_mixed_time_bases() {
        let mut list = ChapterList::default();
        list.add(2, MILLIS, 1000, None, Some("Second"));
        list.add(
            1,
            Rational {
                num: 1,
                den: 48_000,
            },
            0,
            None,
            Some("First"),
        );
        // Ids no longer increase, so an existing id is replaced.
        list.add(2, MILLIS, 1500, None, None);
        assert_eq!(
            list.add(3, MILLIS, 2000, Some(1000), None),
            None,
            "end before start"
        );
        let format = FormatTiming {
            start: Some(0),
            duration: Some(3_000_000),
            bit_rate: None,
        };
        let chapters = list.finish(&format);
        assert_eq!(chapters.len(), 2);
        assert_eq!((chapters[0].start, chapters[0].end), (1500, 3000));
        assert!(
            chapters[0].tags.is_empty(),
            "the title was replaced by none"
        );
        assert_eq!(
            (chapters[1].start, chapters[1].end),
            (0, 72_000),
            "ends where 1.5 s begins"
        );
    }
}
