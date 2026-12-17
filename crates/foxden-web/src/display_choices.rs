//! `DisplayChoices`: jellyfin-web 10.11.11's display settings our pages
//! act on, under its keys and with its defaults: the library page size,
//! the item page's banner, and how Next Up and Continue Watching look.
//! jellyfin-web keeps most of them in the browser; we keep them with the
//! user's display preferences, as the server renders the pages they
//! change (`useEpisodeImagesInNextUpAndResume` is kept there by
//! jellyfin-web too). One is ours: square music cards.

use crate::library_query;

/// The `CustomPrefs` keys jellyfin-web names the settings by.
pub const PAGE_SIZE_KEY: &str = "libraryPageSize";
pub const BANNER_KEY: &str = "detailsBanner";
pub const NEXT_UP_DAYS_KEY: &str = "maxDaysForNextUp";
pub const REWATCHING_KEY: &str = "enableRewatchingInNextUp";
pub const EPISODE_IMAGES_KEY: &str = "useEpisodeImagesInNextUpAndResume";
/// Ours: whether music cards are all square.
pub const SQUARE_MUSIC_KEY: &str = "foxdenSquareMusicCards";

/// The largest page size and Next Up age jellyfin-web's fields accept.
pub const LARGEST: u32 = 1000;
const NEXT_UP_DAYS_DEFAULT: u32 = 365;

/// The user's choices.
#[expect(clippy::struct_excessive_bools, reason = "one per display switch")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayChoices {
    /// Items on a library page; 0 shows them all.
    pub page_size: u32,
    /// Whether item pages show their backdrop at the top.
    pub details_banner: bool,
    /// How many days a series stays in Next Up unwatched; 0 keeps none.
    pub next_up_days: u32,
    /// Whether Next Up offers series watched to the end again.
    pub rewatching: bool,
    /// Whether the home page's wide cards show an episode's own still
    /// instead of its series' picture.
    pub episode_images: bool,
    /// Whether albums, tracks and artists show as square cards whatever
    /// their pictures' shape.
    pub square_music: bool,
}

impl Default for DisplayChoices {
    fn default() -> Self {
        Self {
            page_size: library_query::PAGE_SIZE,
            details_banner: true,
            next_up_days: NEXT_UP_DAYS_DEFAULT,
            rewatching: false,
            episode_images: false,
            square_music: true,
        }
    }
}

impl DisplayChoices {
    /// The choices kept in `prefs`, read as jellyfin-web reads them
    /// (`toBoolean`: only "true" and "false" count; a number that is not
    /// one, or is 0 where 0 is not allowed, is the default).
    pub fn from_prefs<'a>(prefs: impl Fn(&str) -> Option<&'a str>) -> Self {
        let defaults = Self::default();
        let flag = |key: &str, default: bool| match prefs(key) {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        };
        let number = |key: &str, default: u32| {
            prefs(key)
                .and_then(|value| value.trim().parse::<u32>().ok())
                .map_or(default, |value| value.min(LARGEST))
        };
        Self {
            page_size: number(PAGE_SIZE_KEY, defaults.page_size),
            details_banner: flag(BANNER_KEY, defaults.details_banner),
            next_up_days: number(NEXT_UP_DAYS_KEY, defaults.next_up_days),
            rewatching: flag(REWATCHING_KEY, defaults.rewatching),
            episode_images: flag(EPISODE_IMAGES_KEY, defaults.episode_images),
            square_music: flag(SQUARE_MUSIC_KEY, defaults.square_music),
        }
    }

    /// The choices as `CustomPrefs` entries.
    pub fn to_prefs(self) -> [(&'static str, String); 6] {
        [
            (PAGE_SIZE_KEY, self.page_size.to_string()),
            (BANNER_KEY, self.details_banner.to_string()),
            (NEXT_UP_DAYS_KEY, self.next_up_days.to_string()),
            (REWATCHING_KEY, self.rewatching.to_string()),
            (EPISODE_IMAGES_KEY, self.episode_images.to_string()),
            (SQUARE_MUSIC_KEY, self.square_music.to_string()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;

    #[test]
    fn stored_choices_read_back_and_odd_values_fall_back() {
        let choices = DisplayChoices {
            page_size: 0,
            details_banner: false,
            next_up_days: 30,
            rewatching: true,
            episode_images: true,
            square_music: false,
        };
        let stored: HashMap<&str, String> = choices.to_prefs().into_iter().collect();
        let read = DisplayChoices::from_prefs(|key| stored.get(key).map(String::as_str));
        assert_eq!(read, choices);
        let odd = DisplayChoices::from_prefs(|key| match key {
            PAGE_SIZE_KEY => Some("lots"),
            NEXT_UP_DAYS_KEY => Some("5000"),
            BANNER_KEY => Some("False"),
            _ => None,
        });
        assert_eq!(
            odd,
            DisplayChoices {
                next_up_days: LARGEST,
                ..DisplayChoices::default()
            }
        );
    }
}
