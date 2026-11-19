//! `TitleYear`: `Title (Year) {ids}`, the shape of Radarr movie files and
//! folders and of series folders.

use std::sync::LazyLock;

use regex::Regex;

use crate::provider_id::ProviderId;
use crate::provider_id::split_provider_ids;

/// `Title (2018)` at the end of a name.
static WITH_YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?<title>.*?)\s*\((?<year>[12][0-9]{3})\)$").expect("built-in pattern compiles")
});

/// A title with an optional year and provider IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleYear {
    /// The title as written (colons may have been replaced).
    pub title: String,
    /// The year in parentheses, if any.
    pub year: Option<i32>,
    /// `{tvdb-...}` / `[imdbid-...]` tags.
    pub provider_ids: Vec<ProviderId>,
}

impl TitleYear {
    /// Parses a movie file stem, a movie folder or a series folder name.
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        let (rest, provider_ids) = split_provider_ids(name);
        if let Some(captures) = WITH_YEAR.captures(&rest) {
            let title = captures.name("title").map_or("", |found| found.as_str());
            if !title.is_empty() {
                return Self {
                    title: title.to_owned(),
                    year: captures
                        .name("year")
                        .and_then(|year| year.as_str().parse::<i32>().ok()),
                    provider_ids,
                };
            }
        }
        Self {
            title: rest,
            year: None,
            provider_ids,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radarr_names() {
        let parsed = TitleYear::from_name("Ant-Man and the Wasp (2018)");
        assert_eq!(parsed.title, "Ant-Man and the Wasp");
        assert_eq!(parsed.year, Some(2018));
        let parsed =
            TitleYear::from_name("Ant-Man and the Wasp - Quantumania (2023) {tmdb-640146}");
        assert_eq!(parsed.title, "Ant-Man and the Wasp - Quantumania");
        assert_eq!(parsed.year, Some(2023));
        assert_eq!(parsed.provider_ids.len(), 1);
    }

    #[test]
    fn no_year() {
        let parsed = TitleYear::from_name("The Series Title's!");
        assert_eq!(parsed.title, "The Series Title's!");
        assert_eq!(parsed.year, None);
        // A year-only name is a title, not an empty title.
        assert_eq!(TitleYear::from_name("(2019)").title, "(2019)");
        assert_eq!(TitleYear::from_name("1917").title, "1917");
    }
}
