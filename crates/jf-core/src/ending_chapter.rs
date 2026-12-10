//! `ending_start`: where a video's end credits begin, from its chapter
//! names (ADR 0027). Fansub and Blu-ray releases name the ending song
//! chapter "ED", "ED1", "Ending", "Ending Theme", "Closing" or "Outro"
//! and the credits "Credits", "End Credits" or "Closing Credits"; a
//! "Preview" of the next episode often follows. A chapter counts when the
//! first word of its name is one of `ending`, `ed` (with an optional
//! number), `closing`, `outro`, `credits` (ignoring case and
//! punctuation), when any word is `credits`, or when it contains
//! "エンディング". Only chapters starting after the middle of the run
//! time count, so an early chapter with such a name cannot end an
//! episode.

use crate::Chapter;

/// The start of the first ending chapter after the middle of
/// `run_time_ticks`; none without a run time or such a chapter.
#[must_use]
pub fn ending_start(chapters: &[Chapter], run_time_ticks: Option<i64>) -> Option<i64> {
    let run_time = run_time_ticks.filter(|ticks| *ticks > 0)?;
    chapters
        .iter()
        .filter(|chapter| chapter.start_position_ticks > run_time / 2)
        .filter(|chapter| chapter.name.as_deref().is_some_and(is_ending_name))
        .map(|chapter| chapter.start_position_ticks)
        .min()
}

/// Whether a chapter name marks the ending song or the credits.
#[must_use]
pub fn is_ending_name(name: &str) -> bool {
    if name.contains("エンディング") {
        return true;
    }
    let lower = name.to_lowercase();
    let mut words = lower
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return false;
    };
    let numbered_ed = first
        .strip_prefix("ed")
        .is_some_and(|number| number.chars().all(|digit| digit.is_ascii_digit()));
    matches!(first, "ending" | "closing" | "outro" | "credits")
        || numbered_ed
        || words.any(|word| word == "credits")
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 600_000_000;

    fn chapter(minutes: i64, name: &str) -> Chapter {
        Chapter {
            start_position_ticks: minutes * MINUTE,
            name: Some(name.to_owned()),
            image: None,
        }
    }

    #[test]
    fn ending_names_from_real_releases() {
        for name in [
            "ED",
            "ED2",
            "Ending",
            "Ending Theme",
            "ED - Kiseki",
            "Closing",
            "Outro",
            "Credits",
            "End Credits",
            "Closing Credits",
            "エンディング",
        ] {
            assert!(is_ending_name(name), "{name}");
        }
        for name in [
            "Opening",
            "OP",
            "Part B",
            "Preview",
            "Next Episode Preview",
            "Edit",
            "Education",
            "End",
            "Chapter 05",
            "",
        ] {
            assert!(!is_ending_name(name), "{name}");
        }
    }

    #[test]
    fn only_endings_after_the_middle_count() {
        let chapters = [
            chapter(0, "Opening"),
            chapter(2, "Credits"),
            chapter(4, "Part A"),
            chapter(21, "Ending"),
            chapter(23, "Preview"),
        ];
        assert_eq!(
            ending_start(&chapters, Some(24 * MINUTE)),
            Some(21 * MINUTE)
        );
        assert_eq!(
            ending_start(&chapters[..3], Some(24 * MINUTE)),
            None,
            "early credits"
        );
        assert_eq!(ending_start(&chapters, None), None, "no run time");
    }
}
