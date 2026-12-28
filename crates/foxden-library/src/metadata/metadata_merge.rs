//! `merge`: Jellyfin's `MetadataService.MergeBaseItemData` and the kind
//! overrides, and `apply_local_metadata`, the order a library scan applies
//! local metadata in (`RefreshWithProviders`).

use foxden_core::MetadataField;
use foxden_core::ordinal_ignore_case;

use crate::metadata::item_metadata::ItemMetadata;
use crate::metadata::nfo_data::NfoPerson;

/// Whether the item is an audio or video file (their runtime comes from
/// the probe, never from metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    AudioOrVideo,
    Other,
}

/// Whether a source replaces the target's values or only fills gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMode {
    Fill,
    Replace,
}

/// Whether locks, preferences and the creation date are merged too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settings {
    Merge,
    Keep,
}

/// How to merge.
#[derive(Debug, Clone, Copy)]
pub struct MergeOptions<'a> {
    pub mode: MergeMode,
    pub settings: Settings,
    pub locked: &'a [MetadataField],
    pub kind: MediaKind,
}

/// The scan path (`MetadataRefreshMode.Default` without
/// `ReplaceAllMetadata`): when a local source (the NFO) has metadata, its
/// values replace the item's except for locked fields, and the item keeps
/// what the source lacks; without one the item is left as it is. A locked
/// item is never changed. Unlike Jellyfin, which keeps the season number
/// it took from the path, the NFO's season number wins too (identity
/// comes from the NFO, docs/architecture.md section 1).
pub fn apply_local_metadata(
    item: &mut ItemMetadata,
    local: Option<&ItemMetadata>,
    kind: MediaKind,
) {
    let Some(local) = local.filter(|_| !item.settings.is_locked) else {
        return;
    };
    let mut temp = ItemMetadata::default();
    temp.settings
        .preferred_language
        .clone_from(&item.settings.preferred_language);
    temp.settings
        .preferred_country_code
        .clone_from(&item.settings.preferred_country_code);
    let options = |mode, settings, locked| MergeOptions {
        mode,
        settings,
        locked,
        kind,
    };
    merge(
        local,
        &mut temp,
        &options(MergeMode::Fill, Settings::Merge, &[]),
    );
    merge(
        item,
        &mut temp,
        &options(MergeMode::Fill, Settings::Keep, &[]),
    );
    let locked = item.settings.locked_fields.clone();
    merge(
        &temp,
        item,
        &options(MergeMode::Replace, Settings::Merge, &locked),
    );
}

/// `ReplaceAllMetadata` (`RemoveOldMetadata`): the item's values give way
/// to the local source's, then to `built` (what the path says) where the
/// source has none; locked fields keep the item's values, and a locked
/// item is never changed.
pub fn replace_local_metadata(
    item: &mut ItemMetadata,
    local: Option<&ItemMetadata>,
    built: &ItemMetadata,
    kind: MediaKind,
) {
    if item.settings.is_locked {
        return;
    }
    let mut temp = ItemMetadata::default();
    temp.settings
        .preferred_language
        .clone_from(&item.settings.preferred_language);
    temp.settings
        .preferred_country_code
        .clone_from(&item.settings.preferred_country_code);
    let options = |mode, settings, locked| MergeOptions {
        mode,
        settings,
        locked,
        kind,
    };
    if let Some(local) = local {
        merge(
            local,
            &mut temp,
            &options(MergeMode::Fill, Settings::Merge, &[]),
        );
    }
    merge(
        built,
        &mut temp,
        &options(MergeMode::Fill, Settings::Keep, &[]),
    );
    let locked = item.settings.locked_fields.clone();
    merge(
        &temp,
        item,
        &options(MergeMode::Replace, Settings::Merge, &locked),
    );
}

/// `MergeData`: `source` into `target`.
#[allow(
    clippy::too_many_lines,
    reason = "one rule per field, in Jellyfin's order"
)]
pub fn merge(source: &ItemMetadata, target: &mut ItemMetadata, options: &MergeOptions<'_>) {
    let replace = options.mode == MergeMode::Replace;
    let unlocked = |field: MetadataField| !options.locked.contains(&field);
    let take_text = |target: &mut Option<String>, source: &Option<String>| {
        if replace || target.as_deref().is_none_or(str::is_empty) {
            target.clone_from(source);
        }
    };
    let take = |target: &mut Option<i32>, source: Option<i32>| {
        if replace || target.is_none() {
            *target = source;
        }
    };
    if unlocked(MetadataField::Name)
        && (replace || target.names.name.as_deref().is_none_or(str::is_empty))
        && source
            .names
            .name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty())
    {
        target.names.name.clone_from(&source.names.name);
    }
    take_text(
        &mut target.names.original_title,
        &source.names.original_title,
    );
    if replace || target.ratings.community_rating.is_none() {
        target.ratings.community_rating = source.ratings.community_rating;
    }
    if replace || target.dates.end_date.is_none() {
        target.dates.end_date = source.dates.end_date;
    }
    if unlocked(MetadataField::Genres) && (replace || target.lists.genres.is_empty()) {
        target.lists.genres.clone_from(&source.lists.genres);
    }
    take(&mut target.numbers.index, source.numbers.index);
    if unlocked(MetadataField::OfficialRating) {
        take_text(
            &mut target.ratings.official_rating,
            &source.ratings.official_rating,
        );
    }
    take_text(
        &mut target.ratings.custom_rating,
        &source.ratings.custom_rating,
    );
    take_text(&mut target.tagline, &source.tagline);
    if unlocked(MetadataField::Overview) {
        take_text(&mut target.overview, &source.overview);
    }
    take(
        &mut target.numbers.parent_index,
        source.numbers.parent_index,
    );
    if unlocked(MetadataField::Cast) {
        if replace || target.people.is_empty() {
            target.people.clone_from(&source.people);
        } else if !source.people.is_empty() {
            merge_people(&source.people, &mut target.people);
        }
    }
    if replace || target.dates.premiere_date.is_none() {
        target.dates.premiere_date = source.dates.premiere_date;
    }
    take(
        &mut target.dates.production_year,
        source.dates.production_year,
    );
    if unlocked(MetadataField::Runtime)
        && (replace || target.run_time_ticks.is_none())
        && options.kind == MediaKind::Other
    {
        target.run_time_ticks = source.run_time_ticks;
    }
    let lists = [
        (
            MetadataField::Studios,
            &source.lists.studios,
            &mut target.lists.studios,
        ),
        (
            MetadataField::Tags,
            &source.lists.tags,
            &mut target.lists.tags,
        ),
        (
            MetadataField::ProductionLocations,
            &source.lists.production_locations,
            &mut target.lists.production_locations,
        ),
    ];
    for (field, from, into) in lists {
        if unlocked(field) {
            merge_list(from, into, replace);
        }
    }
    for id in source.provider_ids.iter() {
        if replace || target.provider_ids.get(&id.provider).is_none() {
            target.provider_ids.set(&id.provider, &id.id);
        }
    }
    if replace || target.ratings.critic_rating.is_none() {
        target.ratings.critic_rating = source.ratings.critic_rating;
    }
    merge_list(
        &source.lists.trailer_urls,
        &mut target.lists.trailer_urls,
        replace,
    );
    merge_kind_fields(source, target, replace);
    let target_sort_empty = target
        .names
        .forced_sort_name
        .as_deref()
        .is_none_or(str::is_empty);
    if (replace || target_sort_empty)
        && let Some(name) = source
            .names
            .forced_sort_name
            .as_deref()
            .filter(|name| !name.is_empty())
    {
        target.names.forced_sort_name = Some(name.to_owned());
    }
    if options.settings == Settings::Merge {
        merge_settings(source, target, replace);
    }
}

/// Album artists, artists, album, 3D format, display order, aspect ratio,
/// collection, series and episode fields.
fn merge_kind_fields(source: &ItemMetadata, target: &mut ItemMetadata, replace: bool) {
    if replace || target.lists.album_artists.is_empty() {
        target
            .lists
            .album_artists
            .clone_from(&source.lists.album_artists);
    } else if !source.lists.album_artists.is_empty() {
        merge_list(
            &source.lists.album_artists,
            &mut target.lists.album_artists,
            false,
        );
    }
    merge_list(&source.lists.artists, &mut target.lists.artists, replace);
    let (from, into) = (&source.kind_fields, &mut target.kind_fields);
    if from.video_3d_format.is_some() && (replace || into.video_3d_format.is_none()) {
        into.video_3d_format = from.video_3d_format;
    }
    if (replace || into.display_order.as_deref().is_none_or(str::is_empty))
        && let Some(order) = from
            .display_order
            .as_deref()
            .filter(|order| !order.trim().is_empty())
    {
        into.display_order = Some(order.to_owned());
    }
    for (into, from) in [
        (&mut into.album, &from.album),
        // Jellyfin's merge leaves `AspectRatio` out, so it never keeps
        // the NFO's; kept here (ADR 0012).
        (&mut into.aspect_ratio, &from.aspect_ratio),
        (&mut into.collection_name, &from.collection_name),
        (&mut into.air_time, &from.air_time),
    ] {
        if replace || into.as_deref().is_none_or(str::is_empty) {
            into.clone_from(from);
        }
    }
    if replace || into.series_status.is_none() {
        into.series_status = from.series_status;
    }
    if replace || into.air_days.is_empty() {
        into.air_days.clone_from(&from.air_days);
    }
    let (from, into) = (&source.numbers, &mut target.numbers);
    for (into, from) in [
        (&mut into.airs_before_season, from.airs_before_season),
        (&mut into.airs_after_season, from.airs_after_season),
        (&mut into.airs_before_episode, from.airs_before_episode),
        (&mut into.index_end, from.index_end),
    ] {
        if replace || into.is_none() {
            *into = from;
        }
    }
}

/// Locks, preferences and the creation date.
fn merge_settings(source: &ItemMetadata, target: &mut ItemMetadata, replace: bool) {
    let (from, into) = (&source.settings, &mut target.settings);
    if replace || !into.is_locked {
        into.is_locked = into.is_locked || from.is_locked;
    }
    for field in &from.locked_fields {
        if !into.locked_fields.contains(field) {
            into.locked_fields.push(*field);
        }
    }
    if source.dates.date_added.is_some() {
        target.dates.date_added = source.dates.date_added;
    }
    let into = &mut target.settings;
    if replace
        || into
            .preferred_country_code
            .as_deref()
            .is_none_or(str::is_empty)
    {
        into.preferred_country_code
            .clone_from(&from.preferred_country_code);
    }
    if replace || into.preferred_language.as_deref().is_none_or(str::is_empty) {
        into.preferred_language.clone_from(&from.preferred_language);
    }
}

/// Replace, or append the source's new values (distinct ignoring case).
fn merge_list(source: &[String], target: &mut Vec<String>, replace: bool) {
    if replace || target.is_empty() {
        target.clear();
        target.extend(source.iter().cloned());
        return;
    }
    for value in source {
        if !target
            .iter()
            .any(|known| ordinal_ignore_case::eq(known, value))
        {
            target.push(value.clone());
        }
    }
}

/// `MergePeople`: people already in the target take missing roles,
/// orders and pictures from same-named source entries (diacritics and
/// case ignored), the n-th same-named target from the n-th source.
fn merge_people(source: &[NfoPerson], target: &mut [NfoPerson]) {
    let key = |person: &NfoPerson| {
        ordinal_ignore_case::fold(&foxden_core::remove_diacritics(&person.person.name))
    };
    let mut seen_in_target: Vec<(String, usize)> = Vec::new();
    for person in target.iter_mut() {
        let name = key(person);
        let position = match seen_in_target.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => {
                *count += 1;
                *count
            }
            None => {
                seen_in_target.push((name.clone(), 0));
                0
            }
        };
        let same: Vec<&NfoPerson> = source
            .iter()
            .filter(|candidate| key(candidate) == name)
            .collect();
        let Some(from) = same.get(position).or_else(|| same.first()) else {
            continue;
        };
        if person
            .image_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
        {
            person.image_url.clone_from(&from.image_url);
        }
        let has_role = |role: Option<&str>| role.is_some_and(|role| !role.trim().is_empty());
        if has_role(from.person.role.as_deref()) && !has_role(person.person.role.as_deref()) {
            person.person.role.clone_from(&from.person.role);
        }
        if from.sort_order.is_some() && person.sort_order.is_none() {
            person.sort_order = from.sort_order;
        }
    }
}
