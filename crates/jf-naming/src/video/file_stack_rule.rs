//! `FileStackRule`: a pattern for multi-part files (`cd1`, `part2`, ...).

use fancy_regex::Regex;

/// Whether a stack rule's part number is numeric or a letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartNumbering {
    /// `cd1`, `part 2`, ...
    Numerical,
    /// `a`, `b`, ...
    Alphabetical,
}

/// A stacking pattern with `filename`, optional `parttype` and `number`
/// groups (`Emby.Naming.Video.FileStackRule`), compiled once,
/// case-insensitive.
#[derive(Debug, Clone)]
pub struct FileStackRule {
    regex: Regex,
    /// How the part number is written.
    pub numbering: PartNumbering,
}

/// What a [`FileStackRule`] found in a file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackMatch {
    /// The name shared by all parts (`filename` group).
    pub stack_name: String,
    /// The part kind, e.g. `cd` (`parttype` group, else `unknown`).
    pub part_type: String,
    /// The part number or letter (`number` group).
    pub part_number: String,
}

impl FileStackRule {
    /// Compiles `pattern` (verbatim .NET syntax) case-insensitively.
    ///
    /// # Errors
    /// The pattern does not compile.
    pub fn try_new(pattern: &str, numbering: PartNumbering) -> Result<Self, fancy_regex::Error> {
        Ok(Self {
            regex: Regex::new(&format!("(?i){pattern}"))?,
            numbering,
        })
    }

    /// Whether part numbers are numeric (C# `IsNumerical`).
    #[must_use]
    pub fn is_numerical(&self) -> bool {
        self.numbering == PartNumbering::Numerical
    }

    /// Matches `input` (C# `Match`). A regex that gives up (backtracking
    /// limit) counts as no match.
    #[must_use]
    pub fn matches(&self, input: &str) -> Option<StackMatch> {
        let captures = self.regex.captures(input).ok()??;
        let group = |name: &str| captures.name(name).map(|found| found.as_str().to_owned());
        Some(StackMatch {
            stack_name: group("filename").unwrap_or_default(),
            part_type: group("parttype").unwrap_or_else(|| "unknown".to_owned()),
            part_number: group("number").unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The first stacking rule from NamingOptions.cs.
    const CD_RULE: &str = r"^(?<filename>.*?)(?:(?<=[\]\)\}])|[ _.-]+)[\(\[]?(?<parttype>cd|dvd|part|pt|dis[ck])[ _.-]*(?<number>[0-9]+)[\)\]]?(?:\.[^.]+)?$";

    #[test]
    fn matches_groups_case_insensitively() {
        let rule = FileStackRule::try_new(CD_RULE, PartNumbering::Numerical).unwrap();
        assert!(rule.is_numerical());
        let found = rule.matches("Movie (2020) CD2.mkv").unwrap();
        assert_eq!(
            found,
            StackMatch {
                stack_name: "Movie (2020)".to_owned(),
                part_type: "CD".to_owned(),
                part_number: "2".to_owned(),
            }
        );
        assert_eq!(rule.matches("Movie (2020).mkv"), None);
    }

    #[test]
    fn missing_part_type_is_unknown() {
        let rule = FileStackRule::try_new(
            r"^(?<filename>.*?)(?<number>[a-d])$",
            PartNumbering::Alphabetical,
        )
        .unwrap();
        assert!(!rule.is_numerical());
        let found = rule.matches("Movie b").unwrap();
        assert_eq!(found.part_type, "unknown");
        assert_eq!(found.part_number, "b");
    }
}
