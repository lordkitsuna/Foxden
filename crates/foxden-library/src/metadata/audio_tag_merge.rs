//! `apply_audio_tags`: how `AudioFileProber` writes tag values into an
//! audio item during a refresh (before the local metadata merge).

use chrono::NaiveDate;
use foxden_core::MetadataField;

use crate::metadata::audio_tags::AudioTags;
use crate::metadata::item_metadata::ItemMetadata;
use crate::metadata::nfo_data::NfoPerson;

/// Whether the refresh replaces all metadata (`ReplaceAllMetadata`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    ReplaceAll,
    Scan,
}

/// Writes `tags` into `item`: people unless the cast is locked (artists
/// and album artists replaced on a full refresh, else only filled); the
/// name whenever the tags have one and it is not locked; album and
/// numbers replaced or filled; the tag date as the premiere date, the
/// year as the production year (January 1 of it when there is still no
/// premiere date); genres unless locked, when replacing or the item has
/// none; MusicBrainz ids replaced or filled.
pub fn apply_audio_tags(item: &mut ItemMetadata, tags: &AudioTags, refresh: Refresh) {
    let replace = refresh == Refresh::ReplaceAll;
    let locked = |field| item.settings.locked_fields.contains(&field);
    if !locked(MetadataField::Cast) {
        item.people = tags
            .people
            .iter()
            .map(|person| NfoPerson {
                person: person.clone(),
                sort_order: None,
                image_url: None,
            })
            .collect();
        for (into, from) in [
            (&mut item.lists.artists, &tags.artists),
            (&mut item.lists.album_artists, &tags.album_artists),
        ] {
            if (replace && !from.is_empty()) || (!replace && into.is_empty()) {
                into.clone_from(from);
            }
        }
    }
    if !locked(MetadataField::Name) && tags.name.is_some() {
        item.names.name.clone_from(&tags.name);
    }
    if replace || item.kind_fields.album.is_none() {
        item.kind_fields.album.clone_from(&tags.album);
    }
    for (into, from) in [
        (&mut item.numbers.index, tags.index_number),
        (&mut item.numbers.parent_index, tags.parent_index_number),
    ] {
        if replace || into.is_none() {
            *into = from;
        }
    }
    if tags.premiere_date.is_some() {
        item.dates.premiere_date = tags.premiere_date;
    }
    if let Some(year) = tags.production_year {
        item.dates.production_year = Some(year);
        if item.dates.premiere_date.is_none() {
            item.dates.premiere_date = NaiveDate::from_ymd_opt(year, 1, 1)
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|date| date.and_utc());
        }
    }
    let genres = &item.lists.genres;
    if !locked(MetadataField::Genres)
        && (replace || genres.iter().all(|genre| genre.trim().is_empty()))
    {
        item.lists.genres.clone_from(&tags.genres);
    }
    for id in tags.provider_ids.iter() {
        if replace || item.provider_ids.get(&id.provider).is_none() {
            item.provider_ids.set(&id.provider, &id.id);
        }
    }
}
