//! `EpisodeExpression`: one episode/season filename pattern and how to read
//! its matches.

use fancy_regex::Regex;

/// How an expression's captures identify the parts of a match.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CaptureStyle {
    /// Positional groups: 1 = season, 2 = episode (C# `IsNamed = false`).
    #[default]
    Positional,
    /// Named groups: `seriesname`, `seasonnumber`, `epnumber`,
    /// `endingepnumber`, `year`, `month`, `day` (C# `IsNamed = true`).
    Named,
}

/// An episode pattern (`Emby.Naming.Common.EpisodeExpression`), compiled
/// once, case-insensitive.
#[derive(Debug, Clone)]
pub struct EpisodeExpression {
    regex: Regex,
    /// How to read the captures.
    pub captures: CaptureStyle,
    /// For by-date expressions, the chrono formats to parse the date with
    /// (C# `IsByDate` + `DateTimeFormats`); `None` for episode numbers.
    pub date_formats: Option<&'static [&'static str]>,
    /// A loose pattern, only tried when the strict ones fail.
    pub is_optimistic: bool,
    /// Whether the pattern also matches absolute episode numbers.
    pub supports_absolute_episode_numbers: bool,
}

impl EpisodeExpression {
    /// Compiles `pattern` (verbatim .NET syntax) case-insensitively, with
    /// the C# defaults: positional captures, not by date, not optimistic,
    /// absolute episode numbers supported.
    ///
    /// # Errors
    /// The pattern does not compile.
    pub fn try_new(pattern: &str) -> Result<Self, fancy_regex::Error> {
        Ok(Self {
            regex: Regex::new(&format!("(?i){pattern}"))?,
            captures: CaptureStyle::Positional,
            date_formats: None,
            is_optimistic: false,
            supports_absolute_episode_numbers: true,
        })
    }

    /// Named captures (C# `IsNamed = true`).
    #[must_use]
    pub const fn named(mut self) -> Self {
        self.captures = CaptureStyle::Named;
        self
    }

    /// A by-date expression parsed with `formats` (chrono syntax).
    #[must_use]
    pub const fn by_date(mut self, formats: &'static [&'static str]) -> Self {
        self.date_formats = Some(formats);
        self
    }

    /// Only tried when the strict expressions fail (C# `IsOptimistic`).
    #[must_use]
    pub const fn optimistic(mut self) -> Self {
        self.is_optimistic = true;
        self
    }

    /// Does not match absolute episode numbers.
    #[must_use]
    pub const fn without_absolute_episode_numbers(mut self) -> Self {
        self.supports_absolute_episode_numbers = false;
        self
    }

    /// The compiled pattern.
    #[must_use]
    pub const fn regex(&self) -> &Regex {
        &self.regex
    }

    /// Whether this is a by-date expression (C# `IsByDate`).
    #[must_use]
    pub const fn is_by_date(&self) -> bool {
        self.date_formats.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_csharp_constructor() {
        let expression = EpisodeExpression::try_new("([0-9]+)-([0-9]+)").unwrap();
        assert_eq!(expression.captures, CaptureStyle::Positional);
        assert!(!expression.is_by_date());
        assert!(!expression.is_optimistic);
        assert!(expression.supports_absolute_episode_numbers);
    }

    #[test]
    fn builders_set_flags_and_matching_ignores_case() {
        const FORMATS: &[&str] = &["%Y.%m.%d"];
        let expression = EpisodeExpression::try_new(r"[Ee]pisode (?<epnumber>[0-9]+)")
            .unwrap()
            .named()
            .optimistic()
            .without_absolute_episode_numbers()
            .by_date(FORMATS);
        assert_eq!(expression.captures, CaptureStyle::Named);
        assert!(expression.is_optimistic);
        assert!(!expression.supports_absolute_episode_numbers);
        assert_eq!(expression.date_formats, Some(FORMATS));
        let captures = expression.regex().captures("EPISODE 12").unwrap().unwrap();
        assert_eq!(captures.name("epnumber").unwrap().as_str(), "12");
    }

    #[test]
    fn invalid_patterns_are_errors() {
        assert!(EpisodeExpression::try_new("(").is_err());
    }
}
