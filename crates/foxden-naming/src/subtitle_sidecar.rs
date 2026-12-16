//! `SubtitleSidecar`: what an external subtitle's file name says about it.

use core::str::FromStr;

/// A subtitle flag in the file name (*arr `LanguageParser` tags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubtitleTag {
    Forced,
    Foreign,
    Default,
    /// `cc`: closed captions.
    ClosedCaptions,
    /// `sdh`: subtitles for the deaf and hard of hearing.
    Sdh,
    /// `psdh`.
    Psdh,
}

/// The text is not a subtitle tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownSubtitleTag;

impl FromStr for SubtitleTag {
    type Err = UnknownSubtitleTag;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const NAMES: &[(&str, SubtitleTag)] = &[
            ("forced", SubtitleTag::Forced),
            ("foreign", SubtitleTag::Foreign),
            ("default", SubtitleTag::Default),
            ("cc", SubtitleTag::ClosedCaptions),
            ("sdh", SubtitleTag::Sdh),
            ("psdh", SubtitleTag::Psdh),
        ];
        for (name, tag) in NAMES {
            if name.eq_ignore_ascii_case(text) {
                return Ok(*tag);
            }
        }
        Err(UnknownSubtitleTag)
    }
}

/// The parts of `<video stem>[.<title>[ - <copy>] | .<copy>][.<lang>][.<tags>].<ext>`
/// after the video stem (Sonarr `SubtitleService.GetSuffix`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleSidecar {
    /// ISO 639 code as written (2 or 3 letters), lowercased.
    pub language: Option<String>,
    /// Free-text title (`Commentary`).
    pub title: Option<String>,
    /// Copy number when several subtitles share language and tags.
    pub copy: Option<u32>,
    /// Flags in file order.
    pub tags: Vec<SubtitleTag>,
}

impl SubtitleSidecar {
    /// Parses the dot-separated middle part, e.g. `en.forced`,
    /// `Commentary - 2.en`, `1.en.sdh`, or `` (no parts).
    #[must_use]
    pub fn from_suffix(suffix: &str) -> Self {
        let mut parsed = Self::default();
        for segment in suffix.split('.').filter(|segment| !segment.is_empty()) {
            if let Ok(tag) = segment.parse::<SubtitleTag>() {
                parsed.tags.push(tag);
            } else if parsed.language.is_none() && is_language_code(segment) {
                parsed.language = Some(segment.to_ascii_lowercase());
            } else if parsed.title.is_none() && parsed.copy.is_none() && is_copy(segment) {
                parsed.copy = segment.parse::<u32>().ok();
            } else if parsed.title.is_none() {
                match segment.rsplit_once(" - ") {
                    Some((title, copy)) if is_copy(copy) => {
                        parsed.title = Some(title.to_owned());
                        parsed.copy = copy.parse::<u32>().ok();
                    }
                    _ => parsed.title = Some(segment.to_owned()),
                }
            }
        }
        parsed
    }

    /// `forced`.
    #[must_use]
    pub fn is_forced(&self) -> bool {
        self.tags.contains(&SubtitleTag::Forced)
    }

    /// `default`.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.tags.contains(&SubtitleTag::Default)
    }

    /// `cc`, `sdh` or `psdh`.
    #[must_use]
    pub fn is_hearing_impaired(&self) -> bool {
        self.tags.iter().any(|tag| {
            matches!(
                tag,
                SubtitleTag::ClosedCaptions | SubtitleTag::Sdh | SubtitleTag::Psdh
            )
        })
    }
}

/// 2 or 3 ASCII letters (*arr `iso_code` = `[a-z]{2,3}`, case-insensitive).
fn is_language_code(segment: &str) -> bool {
    (2..=3).contains(&segment.len()) && segment.bytes().all(|byte| byte.is_ascii_alphabetic())
}

/// 1 to 3 digits (*arr `SubtitleTitleRegex` copy).
fn is_copy(segment: &str) -> bool {
    (1..=3).contains(&segment.len()) && segment.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_and_tags() {
        let parsed = SubtitleSidecar::from_suffix("en.forced");
        assert_eq!(parsed.language.as_deref(), Some("en"));
        assert!(parsed.is_forced());
        assert!(!parsed.is_hearing_impaired());
        let parsed = SubtitleSidecar::from_suffix("ENG.sdh.default");
        assert_eq!(parsed.language.as_deref(), Some("eng"));
        assert!(parsed.is_hearing_impaired() && parsed.is_default());
    }

    #[test]
    fn titles_and_copies() {
        let parsed = SubtitleSidecar::from_suffix("Commentary - 2.en");
        assert_eq!(parsed.title.as_deref(), Some("Commentary"));
        assert_eq!(parsed.copy, Some(2));
        assert_eq!(parsed.language.as_deref(), Some("en"));
        let parsed = SubtitleSidecar::from_suffix("1.en.cc");
        assert_eq!(parsed.copy, Some(1));
        assert_eq!(parsed.title, None);
        assert!(parsed.is_hearing_impaired());
    }

    #[test]
    fn empty_suffix_has_nothing() {
        assert_eq!(SubtitleSidecar::from_suffix(""), SubtitleSidecar::default());
    }
}
