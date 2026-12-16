//! `LibraryFilters`: jellyfin-web's filter dialog (`filterdialog`) as a
//! library page's address: a repeated `f=` per fixed choice (played,
//! series status, features, video types), and `genres=`, `ratings=`,
//! `tags=` and `years=` per value from `/Items/Filters`. The address is
//! read from the raw query, as axum's `Query` keeps one value per name,
//! and becomes the `/Items` parameters the dialog sets.

use crate::library_view::Tab;
use crate::library_view::TabKind;

/// Where a fixed choice goes in the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterSection {
    /// Played, unplayed, resumable, favourites (`Filters`).
    Status,
    /// `SeriesStatus`.
    SeriesStatus,
    /// `HasSubtitles`, `HasTrailer`, ...
    Features,
    /// `VideoTypes`, `IsHD`, `Is4K`, `Is3D`.
    VideoTypes,
}

impl FilterSection {
    /// The section's heading key.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Status => "Filters",
            Self::SeriesStatus => "HeaderStatus",
            Self::Features => "Features",
            Self::VideoTypes => "HeaderVideoTypes",
        }
    }
}

/// What a fixed choice asks of the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChoiceQuery {
    /// One of `Filters`.
    Filter(&'static str),
    /// One of `SeriesStatus`.
    SeriesStatus(&'static str),
    /// One of `VideoTypes`.
    VideoType(&'static str),
    /// A parameter set to a value (`HasTrailer=true`, `IsHD=false`).
    Param(&'static str, &'static str),
}

/// A choice's label: a string key, or text no language changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceLabel {
    Key(&'static str),
    Text(&'static str),
}

/// One fixed choice of the dialog.
#[derive(Debug, PartialEq, Eq)]
pub struct FilterChoice {
    /// Its `f=` value.
    pub id: &'static str,
    pub section: FilterSection,
    pub label: ChoiceLabel,
    query: ChoiceQuery,
}

const fn choice(
    id: &'static str,
    section: FilterSection,
    label_key: &'static str,
    query: ChoiceQuery,
) -> FilterChoice {
    FilterChoice {
        id,
        section,
        label: ChoiceLabel::Key(label_key),
        query,
    }
}

/// The fixed choices, in the dialog's order.
pub static CHOICES: [FilterChoice; 20] = [
    choice(
        "played",
        FilterSection::Status,
        "Played",
        ChoiceQuery::Filter("IsPlayed"),
    ),
    choice(
        "unplayed",
        FilterSection::Status,
        "Unplayed",
        ChoiceQuery::Filter("IsUnplayed"),
    ),
    choice(
        "resumable",
        FilterSection::Status,
        "OptionResumable",
        ChoiceQuery::Filter("IsResumable"),
    ),
    choice(
        "favorite",
        FilterSection::Status,
        "Favorites",
        ChoiceQuery::Filter("IsFavorite"),
    ),
    choice(
        "specials",
        FilterSection::Status,
        "OptionSpecialEpisode",
        ChoiceQuery::Param("ParentIndexNumber", "0"),
    ),
    choice(
        "unaired",
        FilterSection::Status,
        "OptionUnairedEpisode",
        ChoiceQuery::Param("IsUnaired", "true"),
    ),
    choice(
        "continuing",
        FilterSection::SeriesStatus,
        "Continuing",
        ChoiceQuery::SeriesStatus("Continuing"),
    ),
    choice(
        "ended",
        FilterSection::SeriesStatus,
        "Ended",
        ChoiceQuery::SeriesStatus("Ended"),
    ),
    choice(
        "unreleased",
        FilterSection::SeriesStatus,
        "Unreleased",
        ChoiceQuery::SeriesStatus("Unreleased"),
    ),
    choice(
        "subtitles",
        FilterSection::Features,
        "Subtitles",
        ChoiceQuery::Param("HasSubtitles", "true"),
    ),
    choice(
        "trailer",
        FilterSection::Features,
        "ButtonTrailer",
        ChoiceQuery::Param("HasTrailer", "true"),
    ),
    choice(
        "special",
        FilterSection::Features,
        "SpecialFeatures",
        ChoiceQuery::Param("HasSpecialFeature", "true"),
    ),
    choice(
        "themesong",
        FilterSection::Features,
        "OptionHasThemeSong",
        ChoiceQuery::Param("HasThemeSong", "true"),
    ),
    choice(
        "themevideo",
        FilterSection::Features,
        "OptionHasThemeVideo",
        ChoiceQuery::Param("HasThemeVideo", "true"),
    ),
    choice(
        "bluray",
        FilterSection::VideoTypes,
        "OptionBluray",
        ChoiceQuery::VideoType("Bluray"),
    ),
    choice(
        "dvd",
        FilterSection::VideoTypes,
        "OptionDvd",
        ChoiceQuery::VideoType("Dvd"),
    ),
    choice(
        "hd",
        FilterSection::VideoTypes,
        "OptionIsHD",
        ChoiceQuery::Param("IsHD", "true"),
    ),
    FilterChoice {
        id: "4k",
        section: FilterSection::VideoTypes,
        label: ChoiceLabel::Text("4K"),
        query: ChoiceQuery::Param("Is4K", "true"),
    },
    choice(
        "sd",
        FilterSection::VideoTypes,
        "OptionIsSD",
        ChoiceQuery::Param("IsHD", "false"),
    ),
    choice(
        "3d",
        FilterSection::VideoTypes,
        "Option3D",
        ChoiceQuery::Param("Is3D", "true"),
    ),
];

/// Whether `tab` has the dialog: item lists of a kind (not a folder's
/// children, genres or artists).
#[must_use]
pub fn has_dialog(tab: &Tab) -> bool {
    matches!(tab.kind, TabKind::Items | TabKind::Songs) && !tab.item_types.is_empty()
}

/// Whether `tab` offers `choice` (jellyfin-web's `setVisibility`):
/// played and resumable where the played status applies, favourites
/// unless the tab is favourites already, series status for shows,
/// features for movies and shows, video types for movies.
#[must_use]
pub fn offers(tab: &Tab, choice: &FilterChoice) -> bool {
    if !has_dialog(tab) {
        return false;
    }
    let types = tab.item_types;
    match choice.section {
        FilterSection::Status if choice.id == "favorite" => !tab.favorites_only,
        // jellyfin-web's `episodeFilter`s (no missing episodes: a scan
        // makes none).
        FilterSection::Status if matches!(choice.id, "specials" | "unaired") => types == "Episode",
        FilterSection::Status => tab.has_status_filter,
        FilterSection::SeriesStatus => types == "Series",
        FilterSection::Features => matches!(types, "Movie" | "Series" | "Episode"),
        FilterSection::VideoTypes => matches!(types, "Movie" | "Episode"),
    }
}

/// The filters a library page's address chose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryFilters {
    /// Fixed choices, in the dialog's order.
    pub chosen: Vec<&'static FilterChoice>,
    pub genres: Vec<String>,
    /// Parental ratings (`OfficialRatings`).
    pub ratings: Vec<String>,
    pub tags: Vec<String>,
    pub years: Vec<i32>,
}

impl LibraryFilters {
    /// The filters in the raw query `raw` that `tab` offers; `legacy` is
    /// the single `filter=` status of older addresses.
    #[must_use]
    pub fn from_query(raw: &str, legacy: Option<&str>, tab: &Tab) -> Self {
        let mut filters = Self::default();
        if !has_dialog(tab) {
            return filters;
        }
        let mut ids: Vec<String> = legacy.map(str::to_owned).into_iter().collect();
        for (name, value) in form_urlencoded::parse(raw.as_bytes()) {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let list = match name.as_ref() {
                "f" => &mut ids,
                "genres" => &mut filters.genres,
                "ratings" => &mut filters.ratings,
                "tags" => &mut filters.tags,
                "years" => {
                    if let Ok(year) = value.parse::<i32>()
                        && !filters.years.contains(&year)
                    {
                        filters.years.push(year);
                    }
                    continue;
                }
                _ => continue,
            };
            if !list.iter().any(|known| known == value) {
                list.push(value.to_owned());
            }
        }
        for choice in &CHOICES {
            if offers(tab, choice) && ids.iter().any(|id| id == choice.id) {
                filters.chosen.push(choice);
            }
        }
        filters
    }

    /// How many filters are chosen.
    #[must_use]
    pub fn count(&self) -> usize {
        self.chosen.len()
            + self.genres.len()
            + self.ratings.len()
            + self.tags.len()
            + self.years.len()
    }

    /// Whether `choice` is chosen.
    #[must_use]
    pub fn is_chosen(&self, choice: &FilterChoice) -> bool {
        self.chosen.iter().any(|chosen| chosen.id == choice.id)
    }

    /// The `Filters` values chosen.
    #[must_use]
    pub fn api_filters(&self) -> Vec<&'static str> {
        let mut found = Vec::new();
        for choice in &self.chosen {
            if let ChoiceQuery::Filter(value) = choice.query {
                found.push(value);
            }
        }
        found
    }

    /// The other `/Items` parameters, each starting with `&`. HD and SD
    /// together ask for neither (jellyfin-web's last one wins; asking
    /// for both means any).
    #[must_use]
    pub fn api_params(&self) -> String {
        let mut params = String::new();
        let mut series = Vec::new();
        let mut video_types = Vec::new();
        let hd_and_sd = ["hd", "sd"]
            .iter()
            .all(|id| self.chosen.iter().any(|chosen| chosen.id == *id));
        for choice in &self.chosen {
            match choice.query {
                ChoiceQuery::Filter(_) => {}
                ChoiceQuery::SeriesStatus(value) => series.push(value),
                ChoiceQuery::VideoType(value) => video_types.push(value),
                ChoiceQuery::Param("IsHD", _) if hd_and_sd => {}
                ChoiceQuery::Param(name, value) => params.push_str(&format!("&{name}={value}")),
            }
        }
        if !series.is_empty() {
            params.push_str(&format!("&SeriesStatus={}", series.join(",")));
        }
        if !video_types.is_empty() {
            params.push_str(&format!("&VideoTypes={}", video_types.join(",")));
        }
        for (name, values) in [
            ("Genres", &self.genres),
            ("OfficialRatings", &self.ratings),
            ("Tags", &self.tags),
        ] {
            if !values.is_empty() {
                params.push_str(&format!("&{name}={}", encode(&values.join("|"))));
            }
        }
        if !self.years.is_empty() {
            let years: Vec<String> = self.years.iter().map(i32::to_string).collect();
            params.push_str(&format!("&Years={}", years.join(",")));
        }
        params
    }

    /// The address fields, by name, values as they are (hidden form
    /// fields).
    #[must_use]
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields: Vec<(&'static str, String)> = self
            .chosen
            .iter()
            .map(|choice| ("f", choice.id.to_owned()))
            .collect();
        for (name, values) in [
            ("genres", &self.genres),
            ("ratings", &self.ratings),
            ("tags", &self.tags),
        ] {
            for value in values {
                fields.push((name, value.clone()));
            }
        }
        for year in &self.years {
            fields.push(("years", year.to_string()));
        }
        fields
    }

    /// The address parameters, `name=value` each, encoded.
    #[must_use]
    pub fn address_params(&self) -> Vec<String> {
        let mut params = Vec::new();
        for (name, value) in self.fields() {
            params.push(format!("{name}={}", encode(&value)));
        }
        params
    }
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_view;
    use foxden_model::generated::enums::CollectionType;

    fn tab(collection: CollectionType, id: &str) -> Tab {
        library_view::tabs(Some(collection))
            .iter()
            .find(|tab| tab.id == id)
            .copied()
            .expect("a tab")
    }

    #[test]
    fn addresses_become_jellyfin_web_parameters() {
        let movies = tab(CollectionType::Movies, "movies");
        let raw = "tab=movies&f=unplayed&f=hd&f=continuing&f=bogus&genres=Science+Fiction&genres=Drama%20%26%20More&years=1995&years=x&tags=&f=unplayed";
        let filters = LibraryFilters::from_query(raw, Some("favorite"), &movies);
        let ids: Vec<&str> = filters.chosen.iter().map(|choice| choice.id).collect();
        assert_eq!(
            ids,
            ["unplayed", "favorite", "hd"],
            "shows' status left out"
        );
        assert_eq!(filters.genres, ["Science Fiction", "Drama & More"]);
        assert_eq!(filters.years, [1995]);
        assert_eq!(filters.count(), 6);
        assert_eq!(filters.api_filters(), ["IsUnplayed", "IsFavorite"]);
        assert_eq!(
            filters.api_params(),
            "&IsHD=true&Genres=Science+Fiction%7CDrama+%26+More&Years=1995"
        );
        assert_eq!(
            filters.address_params(),
            [
                "f=unplayed",
                "f=favorite",
                "f=hd",
                "genres=Science+Fiction",
                "genres=Drama+%26+More",
                "years=1995"
            ]
        );
    }

    #[test]
    fn each_tab_offers_its_own_choices() {
        let shows = tab(CollectionType::Tvshows, "shows");
        let raw = "f=ended&f=continuing&f=bluray&f=trailer&f=hd&f=sd";
        let filters = LibraryFilters::from_query(raw, None, &shows);
        assert_eq!(
            filters.api_params(),
            "&HasTrailer=true&SeriesStatus=Continuing,Ended",
            "no video types for shows"
        );
        let movies = tab(CollectionType::Movies, "movies");
        let both = LibraryFilters::from_query("f=hd&f=sd&f=dvd", None, &movies);
        assert_eq!(both.api_params(), "&VideoTypes=Dvd", "HD and SD: any");
        let favorites = tab(CollectionType::Movies, "favorites");
        assert!(
            LibraryFilters::from_query("f=favorite", None, &favorites)
                .chosen
                .is_empty(),
            "favourites already"
        );
        let collections = tab(CollectionType::Movies, "collections");
        assert!(
            !CHOICES
                .iter()
                .any(|choice| choice.id == "played" && offers(&collections, choice))
        );
        let episodes = tab(CollectionType::Tvshows, "episodes");
        let specials = LibraryFilters::from_query("f=specials&f=unaired&f=dvd", None, &episodes);
        assert_eq!(
            specials.api_params(),
            "&ParentIndexNumber=0&IsUnaired=true&VideoTypes=Dvd"
        );
        assert!(
            LibraryFilters::from_query("f=specials", None, &shows)
                .chosen
                .is_empty(),
            "only episodes are specials"
        );
        let suggestions = tab(CollectionType::Tvshows, "suggestions");
        assert!(!has_dialog(&suggestions), "rows have no filters");
        let genres = tab(CollectionType::Movies, "genres");
        assert!(!has_dialog(&genres), "genre tiles have none");
        assert_eq!(
            LibraryFilters::from_query("genres=Drama", None, &genres),
            LibraryFilters::default()
        );
    }
}
