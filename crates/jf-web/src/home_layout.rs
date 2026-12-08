//! `HomeLayout`: which sections the home page shows, in which order, as
//! jellyfin-web 10.11.11 keeps them: `homesection0` to `homesection9` in
//! the `CustomPrefs` of the user's `usersettings` display preferences for
//! the client `emby`, each slot falling back to jellyfin-web's default
//! (`DEFAULT_SECTIONS`; `folders` is the first default), so both clients
//! show the same home. Our own setting, one row for Continue Watching and
//! Next Up, sits beside them under an `rs` key (ADR 0037).

use std::collections::BTreeMap;

/// How many sections jellyfin-web keeps.
pub const SLOTS: usize = 10;

/// The display preferences holding the sections, and their client.
pub const PREFERENCES_PATH: &str = "/DisplayPreferences/usersettings?client=emby";

/// Our setting: Continue Watching and Next Up as one row.
pub const MERGE_KEY: &str = "rsmergeresumenextup";

/// A home section (jellyfin-web's `HomeSectionType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HomeSection {
    SmallLibraryTiles,
    LibraryButtons,
    ActiveRecordings,
    Resume,
    ResumeAudio,
    ResumeBook,
    LatestMedia,
    NextUp,
    LiveTv,
    None,
}

/// jellyfin-web's defaults, slot by slot (later slots: none).
const DEFAULTS: [HomeSection; 8] = [
    HomeSection::SmallLibraryTiles,
    HomeSection::Resume,
    HomeSection::ResumeAudio,
    HomeSection::ResumeBook,
    HomeSection::LiveTv,
    HomeSection::NextUp,
    HomeSection::LatestMedia,
    HomeSection::None,
];

impl HomeSection {
    /// Every section the settings offer, in jellyfin-web's list order.
    pub const CHOICES: [Self; 9] = [
        Self::SmallLibraryTiles,
        Self::LibraryButtons,
        Self::ActiveRecordings,
        Self::Resume,
        Self::ResumeAudio,
        Self::ResumeBook,
        Self::LatestMedia,
        Self::NextUp,
        Self::LiveTv,
    ];

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::SmallLibraryTiles => "smalllibrarytiles",
            Self::LibraryButtons => "librarybuttons",
            Self::ActiveRecordings => "activerecordings",
            Self::Resume => "resume",
            Self::ResumeAudio => "resumeaudio",
            Self::ResumeBook => "resumebook",
            Self::LatestMedia => "latestmedia",
            Self::NextUp => "nextup",
            Self::LiveTv => "livetv",
            Self::None => "none",
        }
    }

    /// The section a stored value names (any case).
    pub fn from_key(key: &str) -> Option<Self> {
        let key = key.to_ascii_lowercase();
        Self::CHOICES
            .into_iter()
            .chain([Self::None])
            .find(|section| section.as_key() == key)
    }

    /// The jellyfin-web string naming it in the settings.
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::SmallLibraryTiles => "HeaderMyMedia",
            Self::LibraryButtons => "HeaderMyMediaSmall",
            Self::ActiveRecordings => "HeaderActiveRecordings",
            Self::Resume => "HeaderContinueWatching",
            Self::ResumeAudio => "HeaderContinueListening",
            Self::ResumeBook => "HeaderContinueReading",
            Self::LatestMedia => "HeaderLatestMedia",
            Self::NextUp => "NextUp",
            Self::LiveTv => "LiveTV",
            Self::None => "None",
        }
    }
}

/// The home page's sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeLayout {
    /// In order, `none` left out, each once.
    pub sections: Vec<HomeSection>,
    /// Continue Watching and Next Up as one row.
    pub merged_resume: bool,
}

impl Default for HomeLayout {
    fn default() -> Self {
        Self::from_prefs(&BTreeMap::new())
    }
}

impl HomeLayout {
    /// The layout `CustomPrefs` describe (jellyfin-web's
    /// `getAllSectionsToShow`, outside its TV layout).
    pub fn from_prefs(prefs: &BTreeMap<String, Option<String>>) -> Self {
        let mut sections = Vec::new();
        for slot in 0..SLOTS {
            let stored = prefs
                .get(&format!("homesection{slot}"))
                .and_then(Option::as_deref)
                .filter(|value| !value.is_empty());
            let section = match stored {
                Some(value) if value.eq_ignore_ascii_case("folders") => DEFAULTS[0],
                Some(value) => HomeSection::from_key(value).unwrap_or(HomeSection::None),
                None => DEFAULTS.get(slot).copied().unwrap_or(HomeSection::None),
            };
            if section != HomeSection::None && !sections.contains(&section) {
                sections.push(section);
            }
        }
        let merged_resume = prefs
            .get(MERGE_KEY)
            .and_then(Option::as_deref)
            .is_some_and(|value| value == "true");
        Self {
            sections,
            merged_resume,
        }
    }

    /// The `CustomPrefs` entries storing this layout (every slot).
    pub fn to_prefs(&self) -> Vec<(String, String)> {
        let mut prefs = Vec::new();
        for slot in 0..SLOTS {
            let section = self
                .sections
                .get(slot)
                .copied()
                .unwrap_or(HomeSection::None);
            prefs.push((format!("homesection{slot}"), section.as_key().to_owned()));
        }
        prefs.push((MERGE_KEY.to_owned(), self.merged_resume.to_string()));
        prefs
    }

    pub fn shows(&self, section: HomeSection) -> bool {
        self.sections.contains(&section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(entries: &[(&str, &str)]) -> BTreeMap<String, Option<String>> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), Some((*value).to_owned())))
            .collect()
    }

    #[test]
    fn missing_slots_take_jellyfin_web_defaults() {
        let layout = HomeLayout::default();
        assert_eq!(
            layout.sections,
            [
                HomeSection::SmallLibraryTiles,
                HomeSection::Resume,
                HomeSection::ResumeAudio,
                HomeSection::ResumeBook,
                HomeSection::LiveTv,
                HomeSection::NextUp,
                HomeSection::LatestMedia,
            ]
        );
        assert!(!layout.merged_resume);
    }

    #[test]
    fn stored_slots_win() {
        let layout = HomeLayout::from_prefs(&prefs(&[
            ("homesection0", "NextUp"),
            ("homesection1", "folders"),
            ("homesection2", "none"),
            ("homesection3", "none"),
            ("homesection4", "none"),
            ("homesection5", "nextup"),
            ("homesection6", "bogus"),
            ("homesection7", "none"),
            ("homesection9", "latestmedia"),
            (MERGE_KEY, "true"),
        ]));
        assert_eq!(
            layout.sections,
            [
                HomeSection::NextUp,
                HomeSection::SmallLibraryTiles,
                HomeSection::LatestMedia,
            ],
            "case ignored, folders is My Media, repeats and unknowns dropped"
        );
        assert!(layout.merged_resume);
    }

    #[test]
    fn layouts_round_trip() {
        let layout = HomeLayout {
            sections: vec![HomeSection::LatestMedia, HomeSection::Resume],
            merged_resume: true,
        };
        let stored: BTreeMap<String, Option<String>> = layout
            .to_prefs()
            .into_iter()
            .map(|(key, value)| (key, Some(value)))
            .collect();
        assert_eq!(stored["homesection1"].as_deref(), Some("resume"));
        assert_eq!(stored["homesection9"].as_deref(), Some("none"));
        assert_eq!(HomeLayout::from_prefs(&stored), layout);
    }
}
