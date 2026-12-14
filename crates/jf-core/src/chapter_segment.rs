//! `ChapterSegment`: skippable parts of a video read from its chapter
//! names (ADR 0031): the opening, the ending and credits, a recap and a
//! preview of the next episode, as anime fansub and Blu-ray releases name
//! them. A segment runs from its chapter's start to the next chapter's
//! start (or the end); neighbouring chapters of one kind join ("ED" then
//! "Credits"). Openings and recaps count only when they start in the first
//! half of the run time, endings and previews only in the second half, so
//! a stray name cannot hide the middle of an episode. A chapter starting
//! where another one starts gives no segment: ordered-chapter Matroska
//! files list the opening and ending kept in other files at the start of
//! the main part ("OP", "Main" and "ED" all at 0:00), and only start
//! times are kept, so its extent is unknown. An opening or recap longer
//! than a quarter of the run time is not one either.

use crate::Chapter;
use crate::ending_chapter;

/// What a segment is (Jellyfin's `MediaSegmentType` values used here).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SegmentKind {
    Intro,
    Outro,
    Recap,
    Preview,
}

impl SegmentKind {
    /// Jellyfin's name for the kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Intro => "Intro",
            Self::Outro => "Outro",
            Self::Recap => "Recap",
            Self::Preview => "Preview",
        }
    }

    /// The kind Jellyfin names `name`, if it is one of these.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Intro, Self::Outro, Self::Recap, Self::Preview]
            .into_iter()
            .find(|kind| kind.as_str() == name)
    }

    const fn belongs_in_first_half(self) -> bool {
        matches!(self, Self::Intro | Self::Recap)
    }
}

/// One skippable part, in 100 ns ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChapterSegment {
    pub kind: SegmentKind,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

/// The segments `chapters` name, in order; none without a run time.
#[must_use]
pub fn chapter_segments(chapters: &[Chapter], run_time_ticks: Option<i64>) -> Vec<ChapterSegment> {
    let Some(run_time) = run_time_ticks.filter(|ticks| *ticks > 0) else {
        return Vec::new();
    };
    let mut ordered: Vec<&Chapter> = chapters.iter().collect();
    ordered.sort_by_key(|chapter| chapter.start_position_ticks);
    let mut segments: Vec<ChapterSegment> = Vec::new();
    for (index, chapter) in ordered.iter().enumerate() {
        let Some(kind) = chapter.name.as_deref().and_then(kind_of) else {
            continue;
        };
        let start = chapter.start_position_ticks;
        let in_first_half = start < run_time / 2;
        if start < 0 || start >= run_time || kind.belongs_in_first_half() != in_first_half {
            continue;
        }
        let shares_its_start = ordered
            .iter()
            .enumerate()
            .any(|(other, chapter)| other != index && chapter.start_position_ticks == start);
        if shares_its_start {
            continue;
        }
        let end = ordered[index + 1..]
            .iter()
            .map(|next| next.start_position_ticks)
            .find(|next| *next > start)
            .unwrap_or(run_time)
            .min(run_time);
        if kind.belongs_in_first_half() && end - start > run_time / 4 {
            continue;
        }
        match segments.last_mut() {
            Some(last) if last.kind == kind && last.end_ticks == start => last.end_ticks = end,
            _ => segments.push(ChapterSegment {
                kind,
                start_ticks: start,
                end_ticks: end,
            }),
        }
    }
    segments
}

/// The kind a chapter name marks, if any.
#[must_use]
pub fn kind_of(name: &str) -> Option<SegmentKind> {
    if name.contains("オープニング") {
        return Some(SegmentKind::Intro);
    }
    if name.contains("予告") {
        return Some(SegmentKind::Preview);
    }
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let first = *words.first()?;
    let numbered = |prefix: &str| {
        first
            .strip_prefix(prefix)
            .is_some_and(|number| number.chars().all(|digit| digit.is_ascii_digit()))
    };
    // "Opening Credits" opens; other credits end.
    if matches!(first, "opening" | "intro") || numbered("op") {
        return Some(SegmentKind::Intro);
    }
    if ending_chapter::is_ending_name(name) {
        return Some(SegmentKind::Outro);
    }
    if matches!(first, "recap" | "previously") {
        return Some(SegmentKind::Recap);
    }
    let next_episode = first == "next"
        && words
            .get(1)
            .is_some_and(|word| matches!(*word, "episode" | "time"));
    if first == "preview" || next_episode || (words.len() > 1 && words.last() == Some(&"preview")) {
        return Some(SegmentKind::Preview);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 600_000_000;

    fn chapter(minutes: f64, name: &str) -> Chapter {
        Chapter {
            #[expect(clippy::cast_possible_truncation, reason = "test minutes are small")]
            start_position_ticks: (minutes * 600_000_000.0) as i64,
            name: Some(name.to_owned()),
            image: None,
        }
    }

    #[test]
    fn names_from_real_releases() {
        for (name, kind) in [
            ("Opening", Some(SegmentKind::Intro)),
            ("OP", Some(SegmentKind::Intro)),
            ("OP2", Some(SegmentKind::Intro)),
            ("Intro", Some(SegmentKind::Intro)),
            ("Opening Credits", Some(SegmentKind::Intro)),
            ("オープニング", Some(SegmentKind::Intro)),
            ("ED", Some(SegmentKind::Outro)),
            ("Ending Theme", Some(SegmentKind::Outro)),
            ("Recap", Some(SegmentKind::Recap)),
            ("Previously on", Some(SegmentKind::Recap)),
            ("Preview", Some(SegmentKind::Preview)),
            ("Next Episode Preview", Some(SegmentKind::Preview)),
            ("Next Time", Some(SegmentKind::Preview)),
            ("次回予告", Some(SegmentKind::Preview)),
            ("Part A", None),
            ("Prologue", None),
            ("Optional", None),
            ("Operation", None),
            ("Chapter 01", None),
            ("", None),
        ] {
            assert_eq!(kind_of(name), kind, "{name}");
        }
    }

    #[test]
    fn a_typical_episode() {
        let chapters = [
            chapter(0.0, "Prologue"),
            chapter(1.5, "Opening"),
            chapter(3.0, "Part A"),
            chapter(12.0, "Part B"),
            chapter(21.5, "ED"),
            chapter(23.0, "Credits"),
            chapter(23.5, "Preview"),
        ];
        let segments = chapter_segments(&chapters, Some(24 * MINUTE));
        let spans: Vec<(SegmentKind, i64, i64)> = segments
            .iter()
            .map(|segment| (segment.kind, segment.start_ticks, segment.end_ticks))
            .collect();
        assert_eq!(
            spans,
            [
                (SegmentKind::Intro, 15 * MINUTE / 10, 3 * MINUTE),
                (SegmentKind::Outro, 215 * MINUTE / 10, 235 * MINUTE / 10),
                (SegmentKind::Preview, 235 * MINUTE / 10, 24 * MINUTE),
            ],
            "the ending and the credits join"
        );
    }

    #[test]
    fn ordered_chapters_starting_together_give_no_segment() {
        // An ordered-chapter release: the opening and ending live in other
        // files, listed at the start of the main part.
        let chapters = [
            chapter(0.0, "OP"),
            chapter(0.0, "Main"),
            chapter(0.0, "ED"),
            chapter(20.666, "Next ep. preview"),
            chapter(20.75, "Next ep. preview"),
        ];
        let segments = chapter_segments(&chapters, Some(21 * MINUTE));
        assert_eq!(segments.len(), 1, "{segments:?}");
        assert_eq!(segments[0].kind, SegmentKind::Preview);
        assert_eq!(segments[0].end_ticks, 21 * MINUTE, "both previews");
    }

    #[test]
    fn an_opening_longer_than_a_quarter_is_not_one() {
        let chapters = [chapter(0.0, "Opening"), chapter(12.0, "Ending")];
        let segments = chapter_segments(&chapters, Some(24 * MINUTE));
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.kind)
                .collect::<Vec<_>>(),
            [SegmentKind::Outro]
        );
        let short = [chapter(0.0, "Opening"), chapter(1.5, "Part A")];
        assert_eq!(chapter_segments(&short, Some(24 * MINUTE)).len(), 1);
    }

    #[test]
    fn names_out_of_place_and_missing_run_times() {
        let chapters = [
            chapter(0.0, "Part A"),
            chapter(2.0, "Ending"),
            chapter(20.0, "Opening"),
        ];
        assert!(
            chapter_segments(&chapters, Some(24 * MINUTE)).is_empty(),
            "an early ending, a late opening"
        );
        assert!(
            chapter_segments(&[chapter(1.0, "OP")], None).is_empty(),
            "no run time"
        );
    }
}
