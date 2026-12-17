//! `LibraryQuery`: a library page's address (`?tab=&sort=&order=&letter=
//! &start=` and the filters, `LibraryFilters`), checked against the
//! library's tabs and turned into the `/Items` query jellyfin-web sends
//! for that view. Unknown values fall back to the defaults, so a
//! hand-edited address still shows a page.

use serde::Deserialize;

use crate::library_filters::LibraryFilters;
use crate::library_view::SortOption;
use crate::library_view::Tab;
use crate::library_view::TabKind;

/// Items per page (jellyfin-web's default `LibraryPageSize`).
pub const PAGE_SIZE: u32 = 100;

/// The address's raw parameters.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct LibraryParams {
    pub tab: Option<String>,
    pub sort: Option<String>,
    pub order: Option<String>,
    /// One played status, as older addresses gave it (now `f=`).
    pub filter: Option<String>,
    pub letter: Option<String>,
    pub start: Option<u32>,
    /// A genre's id (`GenreIds`).
    pub genre: Option<String>,
    /// An album artist's id (`AlbumArtistIds`).
    pub artist: Option<String>,
    /// A studio's id (`StudioIds`).
    pub studio: Option<String>,
}

/// Ascending or descending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

impl SortOrder {
    #[must_use]
    pub const fn reversed(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    pub const fn api(self) -> &'static str {
        match self {
            Self::Ascending => "Ascending",
            Self::Descending => "Descending",
        }
    }
}

/// A checked library view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryQuery {
    /// The library page's address relative to `<base href>`
    /// (`web/library/{id}`): relative links like `?start=` would resolve
    /// against the base URL instead.
    pub page: String,
    pub tab: Tab,
    pub sort: SortOption,
    pub order: SortOrder,
    pub filters: LibraryFilters,
    /// A first letter (`A`..`Z`), or `#` for names before `A`.
    pub letter: Option<char>,
    pub start: u32,
    /// Items per page (`DisplayChoices`); 0 shows them all.
    pub page_size: u32,
    /// The genre, album artist or studio the items are narrowed to, by id.
    pub genre: Option<String>,
    pub artist: Option<String>,
    pub studio: Option<String>,
}

impl LibraryQuery {
    /// The view `params` ask for among `tabs` (the first tab, by name,
    /// ascending, from the start by default); `raw` is the whole query,
    /// for the filters.
    pub fn from_params(
        library_id: &str,
        params: &LibraryParams,
        raw: &str,
        tabs: &'static [Tab],
    ) -> Self {
        let tab = tabs
            .iter()
            .find(|tab| params.tab.as_deref() == Some(tab.id))
            .or_else(|| tabs.first())
            .copied()
            .expect("every library type has a tab");
        let sort = tab
            .sorts
            .iter()
            .find(|sort| params.sort.as_deref() == Some(sort.value))
            .unwrap_or(&tab.sorts[0]);
        let order = if params.order.as_deref() == Some("Descending") {
            SortOrder::Descending
        } else {
            SortOrder::Ascending
        };
        let filters = LibraryFilters::from_query(raw, params.filter.as_deref(), &tab);
        let letter = params
            .letter
            .as_deref()
            .and_then(|letter| letter.chars().next())
            .map(|letter| letter.to_ascii_uppercase())
            .filter(|letter| letter.is_ascii_uppercase() || *letter == '#');
        Self {
            page: format!("web/library/{library_id}"),
            tab,
            sort: *sort,
            order,
            filters,
            letter,
            start: params.start.unwrap_or(0),
            page_size: PAGE_SIZE,
            genre: params.genre.clone().filter(|id| is_id(id)),
            artist: params.artist.clone().filter(|id| is_id(id)),
            studio: params.studio.clone().filter(|id| is_id(id)),
        }
    }

    /// The same with `page_size` items per page (0: all of them, from
    /// the start).
    #[must_use]
    pub fn with_page_size(self, page_size: u32) -> Self {
        Self {
            page_size,
            start: if page_size == 0 { 0 } else { self.start },
            ..self
        }
    }

    /// The address of tab `tab` of this library.
    pub fn tab_href(&self, tab: &Tab) -> String {
        format!("{}?tab={}", self.page, tab.id)
    }

    /// The `/Items` query for library `parent`.
    pub fn api_path(&self, parent: &str) -> String {
        let endpoint = match self.tab.kind {
            TabKind::Items | TabKind::Songs | TabKind::Suggestions | TabKind::Playlists => "/Items",
            TabKind::Genres => "/Genres",
            TabKind::Studios => "/Studios",
            TabKind::AlbumArtists => "/Artists/AlbumArtists",
            TabKind::Artists => "/Artists",
        };
        // Playlists live outside the libraries: the user's audio ones.
        let scope = if self.tab.kind == TabKind::Playlists {
            "MediaTypes=Audio".to_owned()
        } else {
            format!("ParentId={parent}")
        };
        let mut path = format!(
            "{endpoint}?{scope}&SortBy={}{}&SortOrder={}&StartIndex={}{}\
             &Fields=PrimaryImageAspectRatio,DateCreated,CanDelete,CanDownload&ImageTypeLimit=1&EnableImageTypes=Primary,Backdrop,Thumb",
            self.sort.value,
            if self.sort.value == "SortName" {
                ""
            } else {
                ",SortName"
            },
            self.order.api(),
            self.start,
            if self.page_size == 0 {
                String::new()
            } else {
                format!("&Limit={}", self.page_size)
            },
        );
        if !self.tab.item_types.is_empty() {
            path.push_str(&format!(
                "&IncludeItemTypes={}&Recursive=true",
                self.tab.item_types
            ));
        }
        let mut filters: Vec<&str> = Vec::new();
        if self.tab.favorites_only {
            filters.push("IsFavorite");
        }
        for filter in self.filters.api_filters() {
            if !filters.contains(&filter) {
                filters.push(filter);
            }
        }
        if !filters.is_empty() {
            path.push_str(&format!("&Filters={}", filters.join(",")));
        }
        path.push_str(&self.filters.api_params());
        if let Some(genre) = &self.genre {
            path.push_str(&format!("&GenreIds={genre}"));
        }
        if let Some(artist) = &self.artist {
            path.push_str(&format!("&AlbumArtistIds={artist}"));
        }
        if let Some(studio) = &self.studio {
            path.push_str(&format!("&StudioIds={studio}"));
        }
        match self.letter {
            Some('#') => path.push_str("&NameLessThan=A"),
            Some(letter) => path.push_str(&format!("&NameStartsWith={letter}")),
            None => {}
        }
        path
    }

    /// This page's address sorted by `sort` from the start: the other
    /// order when it is the current sort, else ascending (plays and dates
    /// added: the most and newest first) (the songs table's headers).
    pub fn sorted_by(&self, sort: SortOption) -> String {
        let order = if sort == self.sort {
            self.order.reversed()
        } else if matches!(sort.value, "PlayCount" | "DateCreated") {
            SortOrder::Descending
        } else {
            SortOrder::Ascending
        };
        Self {
            sort,
            order,
            ..self.clone()
        }
        .with_start(0)
    }

    /// This page's address with `start` changed (paging links).
    pub fn with_start(&self, start: u32) -> String {
        let mut parts = vec![
            format!("tab={}", self.tab.id),
            format!("sort={}", self.sort.value),
            format!("order={}", self.order.api()),
        ];
        parts.extend(self.filters.address_params());
        for (name, value) in self.narrowing_fields() {
            let value = if value == "#" {
                "%23".to_owned()
            } else {
                value
            };
            parts.push(format!("{name}={value}"));
        }
        parts.push(format!("start={start}"));
        format!("{}?{}", self.page, parts.join("&"))
    }
}

impl LibraryQuery {
    /// The letter, genre, album artist and studio chosen, by address
    /// name (hidden fields of the page's forms).
    pub fn narrowing_fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = Vec::new();
        if let Some(letter) = self.letter {
            fields.push(("letter", letter.to_string()));
        }
        for (name, id) in [
            ("genre", &self.genre),
            ("artist", &self.artist),
            ("studio", &self.studio),
        ] {
            if let Some(id) = id {
                fields.push((name, id.clone()));
            }
        }
        fields
    }
}

/// A GUID as the API writes it (hex, maybe with dashes).
fn is_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 36
        && text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_view;
    use foxden_model::generated::enums::CollectionType;

    #[test]
    fn name_lists_and_playlists() {
        let query = |collection_type, tab: &str, studio: Option<&str>| {
            let params = LibraryParams {
                tab: Some(tab.to_owned()),
                studio: studio.map(str::to_owned),
                ..LibraryParams::default()
            };
            LibraryQuery::from_params(
                "abc",
                &params,
                "",
                library_view::tabs(Some(collection_type)),
            )
        };
        let networks = query(CollectionType::Tvshows, "networks", None).api_path("abc");
        assert!(
            networks.starts_with("/Studios?ParentId=abc&")
                && networks.contains("&IncludeItemTypes=Series&"),
            "{networks}"
        );
        let narrowed = query(CollectionType::Tvshows, "shows", Some("5f2e"));
        assert!(narrowed.api_path("abc").ends_with("&StudioIds=5f2e"));
        assert!(narrowed.with_start(0).contains("&studio=5f2e&start=0"));
        let artists = query(CollectionType::Music, "artists", None).api_path("abc");
        assert!(
            artists.starts_with("/Artists?ParentId=abc&") && !artists.contains("IncludeItemTypes"),
            "the artists of every item: {artists}"
        );
        let playlists = query(CollectionType::Music, "playlists", None).api_path("abc");
        assert!(
            playlists.starts_with("/Items?MediaTypes=Audio&")
                && playlists.contains("&IncludeItemTypes=Playlist&Recursive=true"),
            "the user's audio playlists: {playlists}"
        );
    }

    #[test]
    fn song_headers_sort_and_reverse() {
        let tabs = library_view::tabs(Some(CollectionType::Music));
        let params = LibraryParams {
            tab: Some("songs".to_owned()),
            ..LibraryParams::default()
        };
        let query = LibraryQuery::from_params("abc", &params, "", tabs);
        assert_eq!(query.tab.kind, TabKind::Songs);
        let header = |value: &str| {
            let sort = library_view::SONG_SORTS
                .iter()
                .find(|sort| sort.value == value)
                .copied()
                .expect("a song column");
            query.sorted_by(sort)
        };
        assert!(
            header("SortName").contains("sort=SortName&order=Descending"),
            "the current one reverses"
        );
        assert!(
            header("Album").contains("sort=Album&order=Ascending"),
            "another ascends"
        );
        assert!(
            header("PlayCount").contains("sort=PlayCount&order=Descending"),
            "most played first"
        );
    }

    #[test]
    fn views_become_jellyfin_web_queries() {
        let tabs = library_view::tabs(Some(CollectionType::Movies));
        let params = LibraryParams {
            tab: Some("favorites".to_owned()),
            sort: Some("PremiereDate".to_owned()),
            order: Some("Descending".to_owned()),
            filter: Some("unplayed".to_owned()),
            letter: Some("b".to_owned()),
            start: Some(100),
            ..LibraryParams::default()
        };
        let query = LibraryQuery::from_params("abc", &params, "", tabs);
        let path = query.api_path("abc");
        assert!(path.starts_with("/Items?ParentId=abc&SortBy=PremiereDate,SortName&SortOrder=Descending&StartIndex=100&Limit=100"), "{path}");
        assert!(
            path.contains("&IncludeItemTypes=Movie&Recursive=true"),
            "{path}"
        );
        assert!(
            path.contains("&Filters=IsFavorite,IsUnplayed") && path.ends_with("&NameStartsWith=B"),
            "{path}"
        );
        assert_eq!(
            query.with_start(200),
            "web/library/abc?tab=favorites&sort=PremiereDate&order=Descending&f=unplayed&letter=B&start=200"
        );

        let odd = LibraryParams {
            tab: Some("collections".to_owned()),
            sort: Some("Bogus".to_owned()),
            filter: Some("played".to_owned()),
            letter: Some("#".to_owned()),
            ..LibraryParams::default()
        };
        let query = LibraryQuery::from_params("abc", &odd, "", tabs);
        let path = query.api_path("abc");
        assert!(
            path.contains("SortBy=SortName&") && !path.contains("Filters="),
            "defaults, no status filter: {path}"
        );
        assert!(
            path.contains("IncludeItemTypes=BoxSet") && path.ends_with("&NameLessThan=A"),
            "{path}"
        );
        let folder = LibraryQuery::from_params(
            "abc",
            &LibraryParams::default(),
            "",
            library_view::tabs(None),
        );
        assert!(
            !folder.api_path("abc").contains("Recursive"),
            "a folder lists its children"
        );
    }
}
