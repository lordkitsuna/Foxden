//! `DisplayPreferences`: how one client shows one view to one user
//! (Jellyfin's `DisplayPreferences`, `ItemDisplayPreferences`, home
//! sections and custom item display preferences, kept together).

use crate::name_enum::name_enum;

name_enum! {
    /// How a view is indexed (`Jellyfin.Database.Implementations.Enums`).
    pub enum IndexingKind {
        PremiereDate,
        ProductionYear,
        CommunityRating,
    }
}

name_enum! {
    /// The Chromecast receiver the client uses.
    pub enum ChromecastVersion {
        Stable,
        Unstable,
    }
}

name_enum! {
    /// A section of the home screen.
    pub enum HomeSectionType {
        None,
        SmallLibraryTiles,
        LibraryButtons,
        ActiveRecordings,
        Resume,
        ResumeAudio,
        LatestMedia,
        NextUp,
        LiveTv,
        ResumeBook,
    }
}

name_enum! {
    /// A landing view (only checked: invalid `landing-*` values are dropped).
    pub enum ViewType {
        Albums,
        AlbumArtists,
        Artists,
        Channels,
        Collections,
        Episodes,
        Favorites,
        Genres,
        Guide,
        Movies,
        Networks,
        Playlists,
        Programs,
        Recordings,
        Schedule,
        Series,
        Shows,
        Songs,
        Suggestions,
        Trailers,
        Upcoming,
    }
}

name_enum! {
    /// The axis a view scrolls along.
    pub enum ScrollDirection {
        Horizontal,
        Vertical,
    }
}

name_enum! {
    /// The order a view sorts in.
    pub enum SortOrder {
        Ascending,
        Descending,
    }
}

/// .NET `Enum.TryParse(text, ignoreCase: true)` for the enums here, whose
/// .NET values are their positions: a name in any case or a number, with
/// white space around. Undefined numbers, which .NET accepts, fail.
pub fn parse_enum<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str, text: &str) -> Option<T> {
    let trimmed = text.trim();
    if let Some(number) = crate::dotnet_text::parse_int(trimmed) {
        return usize::try_from(number)
            .ok()
            .and_then(|index| all.get(index).copied());
    }
    all.iter()
        .copied()
        .find(|variant| name(*variant).eq_ignore_ascii_case(trimmed))
}

/// One home section: its position and what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeSection {
    /// The number in its `homesection<order>` key.
    pub order: i32,
    pub kind: HomeSectionType,
}

/// A client-defined preference: any key, a value or null.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomPreference {
    pub key: String,
    pub value: Option<String>,
}

/// One user's preferences for one view in one client.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent settings Jellyfin stores and sends as flags"
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPreferences {
    pub show_sidebar: bool,
    pub show_backdrop: bool,
    pub scroll_direction: ScrollDirection,
    pub index_by: Option<IndexingKind>,
    /// Milliseconds.
    pub skip_forward_length: i32,
    /// Milliseconds.
    pub skip_backward_length: i32,
    pub chromecast_version: ChromecastVersion,
    pub enable_next_video_info_overlay: bool,
    pub dashboard_theme: Option<String>,
    pub tv_home: Option<String>,
    /// In order of their keys as stored.
    pub home_sections: Vec<HomeSection>,
    pub sort_by: String,
    pub sort_order: SortOrder,
    pub remember_indexing: bool,
    pub remember_sorting: bool,
    pub custom: Vec<CustomPreference>,
}

impl Default for DisplayPreferences {
    /// The constructors' values (`DisplayPreferences`,
    /// `ItemDisplayPreferences`): no sidebar, a backdrop, horizontal,
    /// 30 s forward, 10 s back, stable Chromecast, by sort name ascending.
    fn default() -> Self {
        Self {
            show_sidebar: false,
            show_backdrop: true,
            scroll_direction: ScrollDirection::Horizontal,
            index_by: None,
            skip_forward_length: 30_000,
            skip_backward_length: 10_000,
            chromecast_version: ChromecastVersion::Stable,
            enable_next_video_info_overlay: false,
            dashboard_theme: None,
            tv_home: None,
            home_sections: Vec::new(),
            sort_by: "SortName".to_owned(),
            sort_order: SortOrder::Ascending,
            remember_indexing: false,
            remember_sorting: false,
            custom: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home_section(text: &str) -> Option<HomeSectionType> {
        parse_enum(HomeSectionType::ALL, HomeSectionType::as_str, text)
    }

    #[test]
    fn enums_parse_like_enum_try_parse() {
        assert_eq!(home_section(" nextup "), Some(HomeSectionType::NextUp));
        assert_eq!(home_section("7"), Some(HomeSectionType::NextUp), "a value");
        assert_eq!(home_section("0"), Some(HomeSectionType::None));
        assert_eq!(home_section("10"), None, "undefined value");
        assert_eq!(home_section("-1"), None);
        assert_eq!(home_section("next up"), None);
        assert_eq!(home_section(""), None);
    }
}
