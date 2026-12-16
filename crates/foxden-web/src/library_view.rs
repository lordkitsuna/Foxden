//! `LibraryView`: what a library page can show, by library type, as
//! jellyfin-web's library pages do: the tabs (movies, suggestions,
//! favourites, collections; shows, episodes; albums, songs; a plain
//! folder's contents), the item kinds each tab lists and its sort options
//! (`SortButton.tsx`).

use foxden_model::generated::enums::CollectionType;

/// A sort option: the API's `SortBy` value and its string key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortOption {
    pub value: &'static str,
    pub label_key: &'static str,
}

const fn sort(value: &'static str, label_key: &'static str) -> SortOption {
    SortOption { value, label_key }
}

const NAME_SORTS: &[SortOption] = &[sort("SortName", "Name")];
const MOVIE_SORTS: &[SortOption] = &[
    sort("SortName", "Name"),
    sort("Random", "OptionRandom"),
    sort("CommunityRating", "OptionCommunityRating"),
    sort("CriticRating", "OptionCriticRating"),
    sort("DateCreated", "OptionDateAdded"),
    sort("DatePlayed", "OptionDatePlayed"),
    sort("OfficialRating", "OptionParentalRating"),
    sort("PlayCount", "OptionPlayCount"),
    sort("PremiereDate", "OptionReleaseDate"),
    sort("Runtime", "Runtime"),
];
const COLLECTION_SORTS: &[SortOption] = &[
    sort("SortName", "Name"),
    sort("CommunityRating", "OptionCommunityRating"),
    sort("DateCreated", "OptionDateAdded"),
    sort("OfficialRating", "OptionParentalRating"),
    sort("PremiereDate", "OptionReleaseDate"),
];
const SERIES_SORTS: &[SortOption] = &[
    sort("SortName", "Name"),
    sort("Random", "OptionRandom"),
    sort("CommunityRating", "OptionCommunityRating"),
    sort("DateCreated", "OptionDateShowAdded"),
    sort("DateLastContentAdded", "OptionDateEpisodeAdded"),
    sort("SeriesDatePlayed", "OptionDatePlayed"),
    sort("OfficialRating", "OptionParentalRating"),
    sort("PremiereDate", "OptionReleaseDate"),
];
const EPISODE_SORTS: &[SortOption] = &[
    sort("SeriesSortName", "Name"),
    sort("CommunityRating", "OptionCommunityRating"),
    sort("DateCreated", "OptionDateAdded"),
    sort("PremiereDate", "OptionReleaseDate"),
    sort("DatePlayed", "OptionDatePlayed"),
    sort("OfficialRating", "OptionParentalRating"),
    sort("PlayCount", "OptionPlayCount"),
    sort("Runtime", "Runtime"),
    sort("Random", "OptionRandom"),
];
const ALBUM_SORTS: &[SortOption] = &[
    sort("SortName", "Name"),
    sort("Random", "OptionRandom"),
    sort("AlbumArtist", "AlbumArtist"),
    sort("CommunityRating", "OptionCommunityRating"),
    sort("CriticRating", "OptionCriticRating"),
    sort("ProductionYear", "OptionReleaseDate"),
    sort("DateCreated", "OptionDateAdded"),
];
/// The songs table's columns, in its order.
pub const SONG_SORTS: &[SortOption] = &[
    sort("SortName", "LabelTitle"),
    sort("Artist", "Artist"),
    sort("Album", "Album"),
    sort("Runtime", "Runtime"),
    sort("PlayCount", "PlayCount"),
    sort("DateCreated", "DateAdded"),
];
const FOLDER_SORTS: &[SortOption] = &[
    sort("SortName", "Name"),
    sort("DateCreated", "OptionDateAdded"),
    sort("DatePlayed", "OptionDatePlayed"),
    sort("PlayCount", "OptionPlayCount"),
    sort("Runtime", "Runtime"),
    sort("Random", "OptionRandom"),
];

/// What a tab lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    /// Items (`/Items`).
    Items,
    /// The genres of the library's main items (`/Genres`).
    Genres,
    /// The studios of the library's shows (`/Studios`), jellyfin-web's
    /// Networks.
    Studios,
    /// Album artists (`/Artists/AlbumArtists`).
    AlbumArtists,
    /// Every artist, of albums or songs (`/Artists`).
    Artists,
    /// The user's audio playlists, wherever they are (`/Items`).
    Playlists,
    /// Songs, as a table sorted by its column headers (`/Items`).
    Songs,
    /// Rows of what to watch or hear next (`LibrarySuggestions`).
    Suggestions,
}

/// One tab of a library page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tab {
    /// Its `tab=` value.
    pub id: &'static str,
    pub kind: TabKind,
    pub label_key: &'static str,
    /// `IncludeItemTypes`; empty: the folder's own children. For lists of
    /// names (genres, studios), the kinds of items whose names count; the
    /// artist lists send none (their own kind would count nothing).
    pub item_types: &'static str,
    /// `Filters=IsFavorite` fixed by the tab.
    pub favorites_only: bool,
    pub sorts: &'static [SortOption],
    /// Whether the played-status filter applies (not to collections).
    pub has_status_filter: bool,
}

const fn tab(
    id: &'static str,
    label_key: &'static str,
    item_types: &'static str,
    sorts: &'static [SortOption],
) -> Tab {
    Tab {
        id,
        kind: TabKind::Items,
        label_key,
        item_types,
        favorites_only: false,
        sorts,
        has_status_filter: true,
    }
}

/// The genres of `item_types` (each opens the first tab filtered by it).
const fn genres_tab(item_types: &'static str) -> Tab {
    Tab {
        kind: TabKind::Genres,
        has_status_filter: false,
        ..tab("genres", "Genres", item_types, NAME_SORTS)
    }
}

/// The Suggestions rows (no list, so no sorts or filters).
const SUGGESTIONS_TAB: Tab = Tab {
    kind: TabKind::Suggestions,
    has_status_filter: false,
    ..tab("suggestions", "Suggestions", "", NAME_SORTS)
};

const MOVIE_TABS: &[Tab] = &[
    tab("movies", "Movies", "Movie", MOVIE_SORTS),
    SUGGESTIONS_TAB,
    Tab {
        favorites_only: true,
        ..tab("favorites", "Favorites", "Movie", MOVIE_SORTS)
    },
    Tab {
        has_status_filter: false,
        ..tab("collections", "Collections", "BoxSet", COLLECTION_SORTS)
    },
    genres_tab("Movie"),
];
const SHOW_TABS: &[Tab] = &[
    tab("shows", "Shows", "Series", SERIES_SORTS),
    SUGGESTIONS_TAB,
    Tab {
        favorites_only: true,
        ..tab("favorites", "Favorites", "Series", SERIES_SORTS)
    },
    genres_tab("Series"),
    Tab {
        kind: TabKind::Studios,
        has_status_filter: false,
        ..tab("networks", "TabNetworks", "Series", NAME_SORTS)
    },
    tab("episodes", "Episodes", "Episode", EPISODE_SORTS),
];
const MUSIC_TABS: &[Tab] = &[
    Tab {
        has_status_filter: false,
        ..tab("albums", "Albums", "MusicAlbum", ALBUM_SORTS)
    },
    SUGGESTIONS_TAB,
    Tab {
        favorites_only: true,
        has_status_filter: false,
        ..tab("favorites", "Favorites", "MusicAlbum", ALBUM_SORTS)
    },
    Tab {
        kind: TabKind::AlbumArtists,
        has_status_filter: false,
        ..tab("albumartists", "HeaderAlbumArtists", "", NAME_SORTS)
    },
    Tab {
        kind: TabKind::Artists,
        has_status_filter: false,
        ..tab("artists", "Artists", "", NAME_SORTS)
    },
    Tab {
        kind: TabKind::Playlists,
        has_status_filter: false,
        ..tab("playlists", "Playlists", "Playlist", NAME_SORTS)
    },
    Tab {
        kind: TabKind::Songs,
        ..tab("songs", "Songs", "Audio", SONG_SORTS)
    },
    genres_tab("MusicAlbum"),
];
const FOLDER_TABS: &[Tab] = &[tab("items", "Folders", "", FOLDER_SORTS)];

/// The tabs of a library of `collection_type` (a plain folder for
/// anything else).
pub fn tabs(collection_type: Option<CollectionType>) -> &'static [Tab] {
    match collection_type {
        Some(CollectionType::Movies) => MOVIE_TABS,
        Some(CollectionType::Tvshows) => SHOW_TABS,
        Some(CollectionType::Music) => MUSIC_TABS,
        _ => FOLDER_TABS,
    }
}
