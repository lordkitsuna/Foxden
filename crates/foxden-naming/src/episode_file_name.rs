//! `EpisodeFileName`: season/episode or air date from a Sonarr episode file
//! name, for files without an NFO.
//!
//! Targets the user's formats (docs/arr-layout.md): `S01E01 Title`,
//! `S01E01-E03 Title`, daily `Series 2013-10-30 Title`; also the other
//! Sonarr multi-episode styles (`S01E01E02`, `S01E01-02`) and the default
//! `Series - S01E01 - Title`.

use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;

static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s._\-\[(])s(?<season>[0-9]{1,4})e(?<episode>[0-9]{1,4})(?<more>(?:-?e[0-9]{1,4}|-[0-9]{1,4})*)(?:$|[\s._\-\])](?<title>.*)$)",
    )
    .expect("built-in pattern compiles")
});

static DAILY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|[\s._\-])(?<year>[12][0-9]{3})[\-. ](?<month>[0-9]{2})[\-. ](?<day>[0-9]{2})(?:$|[\s._\-](?<title>.*)$)",
    )
    .expect("built-in pattern compiles")
});

/// How an episode file is numbered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeNumbering {
    /// `S01E02`, possibly a range `S01E02-E04`.
    Numbered {
        season: u32,
        episode: u32,
        /// Last episode of a multi-episode file.
        ending_episode: Option<u32>,
    },
    /// Daily shows: the air date.
    AirDate(NaiveDate),
}

/// What a Sonarr episode file name says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeFileName {
    /// Season/episode or air date.
    pub numbering: EpisodeNumbering,
    /// Text after the numbering (the episode title in the user's formats).
    pub title: Option<String>,
}

impl EpisodeFileName {
    /// Parses a file stem (no extension); `None` if it has no numbering.
    #[must_use]
    pub fn from_stem(stem: &str) -> Option<Self> {
        if let Some(captures) = NUMBERED.captures(stem) {
            let number = |name: &str| captures.name(name)?.as_str().parse::<u32>().ok();
            let season = number("season")?;
            let episode = number("episode")?;
            let more = captures.name("more").map_or("", |found| found.as_str());
            let ending_episode = last_number(more).filter(|ending| *ending > episode);
            return Some(Self {
                numbering: EpisodeNumbering::Numbered {
                    season,
                    episode,
                    ending_episode,
                },
                title: clean_title(captures.name("title").map(|found| found.as_str())),
            });
        }
        let captures = DAILY.captures(stem)?;
        let number = |name: &str| captures.name(name)?.as_str().parse::<u32>().ok();
        let year = i32::try_from(number("year")?).ok()?;
        let date = NaiveDate::from_ymd_opt(year, number("month")?, number("day")?)?;
        Some(Self {
            numbering: EpisodeNumbering::AirDate(date),
            title: clean_title(captures.name("title").map(|found| found.as_str())),
        })
    }
}

/// The last run of digits in `text`.
fn last_number(text: &str) -> Option<u32> {
    text.rsplit(|character: char| !character.is_ascii_digit())
        .find(|digits| !digits.is_empty())?
        .parse::<u32>()
        .ok()
}

/// Trims separators; empty is `None`.
fn clean_title(title: Option<&str>) -> Option<String> {
    let title = title?.trim_matches(|character: char| {
        character.is_whitespace() || matches!(character, '-' | '.' | '_')
    });
    (!title.is_empty()).then(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(stem: &str) -> (u32, u32, Option<u32>, Option<String>) {
        let parsed = EpisodeFileName::from_stem(stem).unwrap_or_else(|| panic!("{stem}"));
        let EpisodeNumbering::Numbered {
            season,
            episode,
            ending_episode,
        } = parsed.numbering
        else {
            panic!("{stem} is not numbered");
        };
        (season, episode, ending_episode, parsed.title)
    }

    #[test]
    fn users_standard_format() {
        assert_eq!(
            numbered("S01E01 Episode Title (1)"),
            (1, 1, None, Some("Episode Title (1)".to_owned()))
        );
        assert_eq!(
            numbered("S01E01-E03 Episode Title"),
            (1, 1, Some(3), Some("Episode Title".to_owned()))
        );
        assert_eq!(
            numbered("S00E05 Special"),
            (0, 5, None, Some("Special".to_owned()))
        );
        assert_eq!(numbered("s2024e101"), (2024, 101, None, None));
    }

    #[test]
    fn other_sonarr_multi_episode_styles_and_default_format() {
        assert_eq!(numbered("S01E01E02 Title").2, Some(2));
        assert_eq!(numbered("S01E01-02-03 Title").2, Some(3));
        assert_eq!(numbered("S01E01-E02-E03 Title").2, Some(3));
        assert_eq!(
            numbered("The Series - S02E10 - The Title"),
            (2, 10, None, Some("The Title".to_owned()))
        );
    }

    #[test]
    fn users_daily_format() {
        let parsed =
            EpisodeFileName::from_stem("The Series Title's! 2013-10-30 Episode Title (1)").unwrap();
        assert_eq!(
            parsed.numbering,
            EpisodeNumbering::AirDate(NaiveDate::from_ymd_opt(2013, 10, 30).unwrap())
        );
        assert_eq!(parsed.title.as_deref(), Some("Episode Title (1)"));
        assert!(EpisodeFileName::from_stem("Show 2013-02-30 Bad date").is_none());
    }

    #[test]
    fn names_without_numbering() {
        assert!(EpisodeFileName::from_stem("Ant-Man and the Wasp (2018)").is_none());
        assert!(EpisodeFileName::from_stem("Mass Effect S01").is_none());
        assert!(EpisodeFileName::from_stem("CLASSES01E01").is_none());
    }
}
