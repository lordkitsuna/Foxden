//! `ItemUpdateController.UpdateItem`'s field mapping: the metadata
//! editor's `BaseItemDto` onto the stored item. Only the database is
//! written (ADR 0018); a later scan merges a changed NFO around the
//! edits, sparing locked fields.
//!
//! Where Jellyfin assigns a field from the request, absent means cleared;
//! fields it only takes when sent (taglines, studios, production
//! locations, locked fields, artists, air days, people) stay when absent.
//! Values Jellyfin cannot take absent (a null `Name`, `Tags` or
//! `ProviderIds` makes it fail or store a nameless item) keep the stored
//! ones. `Video3DFormat` is not stored (and never sent), so it is
//! ignored. A blank `AspectRatio` (the editor sends its empty text box)
//! is stored as none, where Jellyfin keeps the empty text.

use std::path::Path;

use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::PathCase;
use foxden_core::ProviderIds;
use foxden_core::SeriesStatus;
use foxden_core::SortInput;
use foxden_core::SortOptions;
use foxden_model::JfDateTime;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemPerson;
use foxden_model::generated::objects::NameGuidPair;

use crate::ApiError;
use crate::dto::dto_fields;

/// What an edit needs besides the request.
#[derive(Debug, Clone, Copy)]
pub struct EditContext<'a> {
    /// Jellyfin's `DataPath`, for person ids.
    pub data_dir: &'a Path,
    /// `EnableNormalizedItemByNameIds` as a path case.
    pub person_case: PathCase,
    pub sort: SortOptions<'a>,
}

/// `GetSeriesStatus`: the request's `Status` for a series (`Enum.Parse`,
/// ignoring case; empty is none).
///
/// # Errors
/// An unknown status: Jellyfin's `ArgumentException`, a 400.
pub fn series_status(dto: &BaseItemDto) -> Result<Option<SeriesStatus>, ApiError> {
    let Some(text) = dto.status.as_deref().filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    for status in SeriesStatus::ALL {
        if status.as_str().eq_ignore_ascii_case(text.trim()) {
            return Ok(Some(*status));
        }
    }
    Err(ApiError::Exception(axum::http::StatusCode::BAD_REQUEST))
}

/// Applies the request to `item` (`UpdateItem`, then the people and the
/// sort name the edited names give).
pub fn apply_edit(
    item: &mut Item,
    dto: &BaseItemDto,
    status: Option<SeriesStatus>,
    context: &EditContext<'_>,
) {
    apply_text(item, dto);
    apply_lists(item, dto);
    apply_dates_and_ratings(item, dto);
    apply_settings(item, dto);
    apply_kind_fields(item, dto, status);
    if let Some(people) = &dto.people {
        item.people = edited_people(&item.people, people, context);
    }
    let input = SortInput {
        kind: item.kind,
        name: &item.names.name,
        forced: item.names.forced_sort_name.as_deref(),
        parent_index_number: item.parent_index_number,
        index_number: item.index_number,
    };
    item.names.sort_name = foxden_core::sort_name(&input, &context.sort);
}

fn apply_text(item: &mut Item, dto: &BaseItemDto) {
    if let Some(name) = &dto.name {
        item.names.name.clone_from(name);
    }
    item.names
        .forced_sort_name
        .clone_from(&dto.forced_sort_name);
    item.names.original_title = non_blank(dto.original_title.as_deref());
    item.overview.clone_from(&dto.overview);
    item.index_number = dto.index_number;
    item.parent_index_number = dto.parent_index_number;
    if let Some(taglines) = &dto.taglines {
        item.tagline = taglines.first().cloned();
    }
}

fn apply_lists(item: &mut Item, dto: &BaseItemDto) {
    item.values.genres = dto.genres.clone().unwrap_or_default();
    if let Some(tags) = &dto.tags {
        item.values.tags.clone_from(tags);
    }
    if let Some(studios) = &dto.studios {
        item.values.studios = pair_names(studios, Trim::Keep);
    }
    if let Some(locations) = &dto.production_locations {
        item.production_locations.clone_from(locations);
    }
    if let Some(ids) = &dto.provider_ids {
        let mut kept = ProviderIds::default();
        for (provider, id) in ids {
            if let Some(id) = id.as_deref().filter(|id| !id.is_empty()) {
                kept.set(provider, id);
            }
        }
        item.provider_ids = kept;
    }
    if dto_fields::has_album_artists(item.kind)
        && let Some(artists) = &dto.album_artists
    {
        item.values.album_artists = pair_names(artists, Trim::Trim);
    }
    if dto_fields::has_artists(item.kind)
        && let Some(artists) = &dto.artist_items
    {
        item.values.artists = pair_names(artists, Trim::Trim);
    }
}

fn apply_dates_and_ratings(item: &mut Item, dto: &BaseItemDto) {
    let date = |value: Option<JfDateTime>| value.map(JfDateTime::into_datetime);
    if let Some(created) = date(dto.date_created) {
        item.dates.date_created = created;
    }
    item.dates.end_date = date(dto.end_date);
    item.dates.premiere_date = date(dto.premiere_date);
    item.dates.production_year = dto.production_year;
    item.ratings.critic_rating = dto.critic_rating;
    item.ratings.community_rating = dto.community_rating;
    item.ratings.official_rating = non_blank(dto.official_rating.as_deref());
    item.ratings.custom_rating.clone_from(&dto.custom_rating);
}

fn apply_settings(item: &mut Item, dto: &BaseItemDto) {
    item.metadata
        .preferred_country_code
        .clone_from(&dto.preferred_metadata_country_code);
    item.metadata
        .preferred_language
        .clone_from(&dto.preferred_metadata_language);
    item.is_locked = dto.lock_data.unwrap_or(false);
    if let Some(fields) = &dto.locked_fields {
        let mut locked = Vec::new();
        for field in fields {
            if let Ok(field) = field.as_str().parse::<foxden_core::MetadataField>() {
                locked.push(field);
            }
        }
        item.metadata.locked_fields = locked;
    }
}

fn apply_kind_fields(item: &mut Item, dto: &BaseItemDto, status: Option<SeriesStatus>) {
    match item.kind {
        ItemKind::Episode => {
            let episode = item.episode.get_or_insert_default();
            episode.airs_after_season = dto.airs_after_season_number;
            episode.airs_before_episode = dto.airs_before_episode_number;
            episode.airs_before_season = dto.airs_before_season_number;
        }
        ItemKind::Audio | ItemKind::MusicVideo => {
            item.audio
                .get_or_insert_default()
                .album
                .clone_from(&dto.album);
        }
        ItemKind::BoxSet => {
            item.box_set
                .get_or_insert_default()
                .display_order
                .clone_from(&dto.display_order);
        }
        ItemKind::Series => {
            item.run_time_ticks = dto.run_time_ticks;
            let series = item.series.get_or_insert_default();
            series.display_order.clone_from(&dto.display_order);
            series.status = status;
            if let Some(days) = &dto.air_days {
                series.air_days = days.iter().map(|day| day.as_str().to_owned()).collect();
                series.air_time.clone_from(&dto.air_time);
            }
        }
        _ => {}
    }
    // `IHasAspectRatio`: free text, blank as none.
    if item.kind.is_video() {
        item.aspect_ratio = non_blank(dto.aspect_ratio.as_deref());
    }
}

/// `UpdatePeople` with the request's names, kinds and roles, in order;
/// nameless entries are skipped. A person already listed under the same
/// name and kind keeps its sort order and photo (Jellyfin's `PersonInfo`
/// drops them; ADR 0012).
fn edited_people(
    current: &[ItemPerson],
    people: &[BaseItemPerson],
    context: &EditContext<'_>,
) -> Vec<ItemPerson> {
    let mut edited = Vec::with_capacity(people.len());
    for person in people {
        let Some(name) = person
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let kind = person
            .r#type
            .as_str()
            .parse::<foxden_core::PersonKind>()
            .unwrap_or(foxden_core::PersonKind::Unknown);
        let known = current
            .iter()
            .find(|known| known.name == name && known.kind == kind);
        edited.push(ItemPerson {
            id: foxden_core::person_id(name, context.data_dir, context.person_case),
            name: name.to_owned(),
            kind,
            role: person.role.clone(),
            sort_order: known.and_then(|known| known.sort_order),
            image_url: known.and_then(|known| known.image_url.clone()),
        });
    }
    edited
}

/// Whether names are trimmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trim {
    Keep,
    Trim,
}

fn pair_names(pairs: &[NameGuidPair], trim: Trim) -> Vec<String> {
    let mut names = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let name = pair.name.as_deref().unwrap_or_default();
        names.push(match trim {
            Trim::Keep => name.to_owned(),
            Trim::Trim => name.trim().to_owned(),
        });
    }
    names
}

fn non_blank(text: Option<&str>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

/// The tags an edit added and removed (`Except`, ordinal).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl TagChange {
    /// From the item's tags before and after the edit.
    #[must_use]
    pub fn new(before: &[String], after: &[String]) -> Self {
        Self {
            added: except(after, before),
            removed: except(before, after),
        }
    }
}

/// `first.Except(second)`: distinct values of `first` not in `second`.
fn except(first: &[String], second: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for value in first {
        if !second.contains(value) && !kept.contains(value) {
            kept.push(value.clone());
        }
    }
    kept
}

/// What a series, season or album edit gives its seasons, episodes or
/// tracks.
#[derive(Debug, Clone, Copy)]
pub struct ChildCascade<'a> {
    pub official_rating: Option<&'a str>,
    pub custom_rating: Option<&'a str>,
    pub tags: &'a TagChange,
}

impl ChildCascade<'_> {
    /// Applies the cascade to `child`: the official rating and tags unless
    /// locked there, the custom rating always.
    pub fn apply(&self, child: &mut Item) {
        let locked = |field| child.metadata.locked_fields.contains(&field);
        if !locked(foxden_core::MetadataField::OfficialRating) {
            child.ratings.official_rating = self.official_rating.map(str::to_owned);
        }
        child.ratings.custom_rating = self.custom_rating.map(str::to_owned);
        if !locked(foxden_core::MetadataField::Tags) {
            let mut tags: Vec<String> = Vec::new();
            let combined = child.values.tags.iter().chain(&self.tags.added);
            for tag in combined {
                let removed = self.tags.removed.contains(tag);
                let seen = tags
                    .iter()
                    .any(|kept| foxden_core::ordinal_ignore_case::eq(kept, tag));
                if !removed && !seen {
                    tags.push(tag.clone());
                }
            }
            child.values.tags = tags;
        }
    }
}
