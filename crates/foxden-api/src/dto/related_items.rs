//! What a page of DTOs needs from other items, loaded once per page:
//! episodes' series and seasons, seasons' series, songs' albums, the
//! artist items behind artist names, the items' extras and how many
//! other versions they have.

use std::collections::BTreeSet;
use std::collections::HashMap;

use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_db::Database;
use foxden_model::JfGuid;
use foxden_model::generated::enums::ItemFields;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::NameGuidPair;

use crate::ApiError;
use crate::DtoOptions;

/// An item's extras, counted for the DTO.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ExtraTotals {
    special_features: i64,
    trailers: i64,
}

/// The related data of one page.
#[derive(Debug, Default)]
pub struct RelatedItems {
    /// Series, seasons and parents the page refers to, by id.
    items: HashMap<ItemId, Item>,
    /// The first artist item (by id) for each exact artist name.
    artists: HashMap<String, ItemId>,
    extras: HashMap<ItemId, ExtraTotals>,
    /// How many other versions the videos have (ADR 0080), when asked.
    versions: HashMap<ItemId, i64>,
}

impl RelatedItems {
    /// Loads what `items`' DTOs will need: at most five queries,
    /// whatever the page size.
    ///
    /// # Errors
    /// A query fails.
    pub async fn load(
        database: &Database,
        items: &[Item],
        options: &DtoOptions,
    ) -> Result<Self, ApiError> {
        let repository = database.items();
        let mut related = Self::default();
        let mut ids = related_ids(items);
        if options.enable_images {
            // Display parents at any depth, for inherited images.
            let page: Vec<ItemId> = items.iter().map(|item| item.id).collect();
            let mut more: BTreeSet<ItemId> =
                repository.ancestors_of(&page).await?.into_iter().collect();
            more.extend(items.iter().filter_map(|item| item.links.owner_id));
            more.extend(ids);
            ids = more.into_iter().collect();
        }
        if options.contains_field(ItemFields::People) {
            // The people's own items, for their photos.
            let mut with_people: BTreeSet<ItemId> = ids.into_iter().collect();
            with_people.extend(
                items
                    .iter()
                    .flat_map(|item| item.people.iter().map(|person| person.id)),
            );
            ids = with_people.into_iter().collect();
        }
        if !ids.is_empty() {
            // Names, links and images: not their casts.
            let lists = options.related_item_lists();
            for item in repository.get_many_with(&ids, lists).await? {
                related.items.insert(item.id, item);
            }
        }
        let names = artist_names(items);
        if !names.is_empty() {
            for artist in repository.artists_named(&names).await? {
                related.artists.entry(artist.name).or_insert(artist.id);
            }
        }
        if options.contains_field(ItemFields::SpecialFeatureCount)
            || options.contains_field(ItemFields::LocalTrailerCount)
        {
            let owners: Vec<ItemId> = items.iter().map(|item| item.id).collect();
            for count in repository.extra_counts(&owners).await? {
                let totals = related.extras.entry(count.owner).or_default();
                if count.extra_type == ExtraType::Trailer {
                    totals.trailers += count.count;
                }
                if count.extra_type.is_special_feature() {
                    totals.special_features += count.count;
                }
            }
        }
        if options.contains_field(ItemFields::MediaSourceCount) {
            let videos: Vec<ItemId> = items
                .iter()
                .filter(|item| !item.is_folder && item.media_type == Some(MediaType::Video))
                .map(|item| item.id)
                .collect();
            if !videos.is_empty() {
                for count in repository.version_counts(&videos).await? {
                    related.versions.insert(count.owner, count.versions);
                }
            }
        }
        Ok(related)
    }

    /// `GetImageDisplayParent`: an episode's season, a season's series, an
    /// album's artist (its parent), otherwise the parent or the owner,
    /// when loaded.
    #[must_use]
    pub fn display_parent(&self, item: &Item) -> Option<&Item> {
        let id = match item.kind {
            ItemKind::Episode => item.links.season_id.or(item.links.parent_id),
            ItemKind::Season => item.links.series_id.or(item.links.parent_id),
            _ => item.links.parent_id.or(item.links.owner_id),
        };
        id.and_then(|id| self.items.get(&id))
    }

    /// A loaded related item (series, season or song parent).
    #[must_use]
    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items.get(&id)
    }

    /// Fills `dto`'s fields that come from other items.
    pub fn add_fields(&self, dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
        self.add_tv_fields(dto, item, options);
        if item.kind == ItemKind::Audio
            && let Some(album) = self.parent(item, ItemKind::MusicAlbum)
        {
            dto.album_id = Some(JfGuid::from(album.id.as_uuid()));
        }
        if matches!(
            item.kind,
            ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicVideo
        ) {
            dto.artist_items = Some(self.artist_pairs(&item.values.artists));
        }
        if matches!(item.kind, ItemKind::Audio | ItemKind::MusicAlbum) {
            dto.album_artists = Some(self.artist_pairs(&item.values.album_artists));
        }
        let totals = self.extras.get(&item.id).copied().unwrap_or_default();
        let to_i32 = |count: i64| i32::try_from(count).unwrap_or(i32::MAX);
        if options.contains_field(ItemFields::SpecialFeatureCount) {
            dto.special_feature_count = Some(to_i32(totals.special_features));
        }
        if options.contains_field(ItemFields::LocalTrailerCount) {
            dto.local_trailer_count = Some(to_i32(totals.trailers));
        }
        // `MediaSourceCount`, sent only when it is not 1.
        if let Some(versions) = self
            .versions
            .get(&item.id)
            .filter(|versions| **versions > 0)
        {
            dto.media_source_count = Some(to_i32(versions.saturating_add(1)));
        }
    }

    /// Series and season names, and the series' first studio.
    fn add_tv_fields(&self, dto: &mut BaseItemDto, item: &Item, options: &DtoOptions) {
        if !matches!(item.kind, ItemKind::Episode | ItemKind::Season) {
            return;
        }
        let series = item.links.series_id.and_then(|id| self.items.get(&id));
        dto.series_name = series.map(|series| series.names.name.clone());
        if options.contains_field(ItemFields::SeriesStudio) {
            dto.series_studio = series.and_then(|series| series.values.studios.first().cloned());
        }
        if item.kind == ItemKind::Episode {
            let season = item.links.season_id.and_then(|id| self.items.get(&id));
            dto.season_name = Some(season_name(season, item.parent_index_number));
        }
    }

    /// `item`'s parent when it is of `kind`.
    fn parent(&self, item: &Item, kind: ItemKind) -> Option<&Item> {
        let parent = self.items.get(&item.links.parent_id?)?;
        (parent.kind == kind).then_some(parent)
    }

    /// The names that have an artist item, each once, with its id.
    fn artist_pairs(&self, names: &[String]) -> Vec<NameGuidPair> {
        let mut seen = BTreeSet::new();
        let mut pairs = Vec::new();
        for name in names {
            if name.trim().is_empty() || !seen.insert(name.as_str()) {
                continue;
            }
            if let Some(id) = self.artists.get(name) {
                pairs.push(NameGuidPair {
                    id: JfGuid::from(id.as_uuid()),
                    name: Some(name.clone()),
                });
            }
        }
        pairs
    }
}

/// `Episode.FindSeasonName`: the season's name, else "Season N" from the
/// episode's season number, else "Season Unknown".
fn season_name(season: Option<&Item>, season_number: Option<i32>) -> String {
    match (season, season_number) {
        (Some(season), _) => season.names.name.clone(),
        (None, Some(number)) => format!("Season {number}"),
        (None, None) => "Season Unknown".to_owned(),
    }
}

/// The series, seasons and song parents the page refers to.
fn related_ids(items: &[Item]) -> Vec<ItemId> {
    let mut ids = BTreeSet::new();
    for item in items {
        match item.kind {
            ItemKind::Episode => {
                ids.extend(item.links.series_id);
                ids.extend(item.links.season_id);
            }
            ItemKind::Season => {
                ids.extend(item.links.series_id);
            }
            ItemKind::Audio => {
                ids.extend(item.links.parent_id);
            }
            _ => {}
        }
    }
    ids.into_iter().collect()
}

/// The artist and album artist names of the page's songs, albums and
/// music videos.
fn artist_names(items: &[Item]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for item in items {
        if !matches!(
            item.kind,
            ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicVideo
        ) {
            continue;
        }
        for name in item.values.artists.iter().chain(&item.values.album_artists) {
            if !name.trim().is_empty() {
                names.insert(name.clone());
            }
        }
    }
    names.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use foxden_core::PathCase;
    use serde_json::json;

    use super::*;
    use crate::QueryParams;

    fn item(kind: ItemKind, path: &str, name: &str) -> Item {
        let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("has a type");
        Item::new(id, kind, name)
    }

    #[test]
    fn songs_get_their_album_and_known_artists() {
        let album = item(ItemKind::MusicAlbum, "/music/K/Autobahn", "Autobahn");
        let artist = item(ItemKind::MusicArtist, "/music/K", "Kraftwerk");
        let mut song = item(ItemKind::Audio, "/music/K/Autobahn/1.flac", "Autobahn");
        song.links.parent_id = Some(album.id);
        song.values.artists = vec![
            "Kraftwerk".to_owned(),
            "Kraftwerk".to_owned(),
            "Unknown".to_owned(),
            " ".to_owned(),
        ];
        song.values.album_artists = vec!["Kraftwerk".to_owned()];
        let mut related = RelatedItems::default();
        assert_eq!(related_ids(std::slice::from_ref(&song)), [album.id]);
        assert_eq!(
            artist_names(std::slice::from_ref(&song)),
            ["Kraftwerk", "Unknown"]
        );
        related.items.insert(album.id, album.clone());
        related.artists.insert("Kraftwerk".to_owned(), artist.id);
        let options = DtoOptions::from_query(&QueryParams::from_query(""), None).expect("valid");
        let mut dto = BaseItemDto::default();
        related.add_fields(&mut dto, &song, &options);
        let json = serde_json::to_value(dto).expect("json");
        assert_eq!(json["AlbumId"], album.id.as_uuid().simple().to_string());
        let pair = json!([{"Name": "Kraftwerk", "Id": artist.id.as_uuid().simple().to_string()}]);
        assert_eq!(json["ArtistItems"], pair, "once, known artists only");
        assert_eq!(json["AlbumArtists"], pair);
        assert!(json.get("SpecialFeatureCount").is_none(), "not asked for");
        let mut loose = song.clone();
        loose.links.parent_id = Some(artist.id);
        related.items.insert(artist.id, artist);
        let mut dto = BaseItemDto::default();
        related.add_fields(&mut dto, &loose, &options);
        assert_eq!(dto.album_id, None, "the parent is not an album");
    }

    #[test]
    fn season_names_fall_back_to_the_number() {
        assert_eq!(season_name(None, Some(2)), "Season 2");
        assert_eq!(season_name(None, None), "Season Unknown");
    }
}
