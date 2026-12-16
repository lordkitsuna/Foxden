//! `apply_video_tags`: how `FFProbeVideoInfo.FetchEmbeddedInfo` and
//! `FetchPeople` write a video's own tags into its item.
//!
//! Jellyfin runs the probe before the NFO and lets the NFO win; a scan
//! here reads the NFO first, so tag values only fill what is still empty,
//! and the name and episode numbers come from tags only for a video
//! without an NFO.

use chrono::Datelike;
use foxden_core::EmbeddedMetadata;
use foxden_core::ItemKind;
use foxden_core::MetadataField;

use crate::metadata::item_metadata::ItemMetadata;
use crate::metadata::nfo_data::NfoPerson;

/// The library's switches for embedded titles and episode numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmbeddedVideoOptions {
    /// `EnableEmbeddedTitles`: the title tag names the video.
    pub titles: bool,
    /// `EnableEmbeddedExtrasTitles`: extras too.
    pub extras_titles: bool,
    /// `EnableEmbeddedEpisodeInfos`: an MP4 episode's season and episode
    /// tags beat the numbers in its file name.
    pub episode_infos: bool,
}

/// The video the tags belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaggedVideo<'a> {
    pub kind: ItemKind,
    pub is_extra: bool,
    /// Whether an NFO describes it (its title and numbers win).
    pub has_nfo: bool,
    /// The probed container (`"mov,mp4,m4a,3gp,3g2,mj2"` for MP4).
    pub container: Option<&'a str>,
}

/// Writes `tags` into `item` where it is empty and not locked: rating,
/// genres, studios, a music video's album and artists, year, premiere
/// date (and the year from it), index numbers, sort title, overview and
/// people; the title as `options` allow.
pub fn apply_video_tags(
    item: &mut ItemMetadata,
    tags: &EmbeddedMetadata,
    video: TaggedVideo<'_>,
    options: EmbeddedVideoOptions,
) {
    let locked_all = item.settings.is_locked;
    let locked = |field| locked_all || item.settings.locked_fields.contains(&field);
    if !locked(MetadataField::OfficialRating) && item.ratings.official_rating.is_none() {
        item.ratings
            .official_rating
            .clone_from(&tags.official_rating);
    }
    if !locked(MetadataField::Genres) && item.lists.genres.is_empty() {
        item.lists.genres = trimmed(&tags.genres);
    }
    if !locked(MetadataField::Studios) && item.lists.studios.is_empty() {
        item.lists.studios = trimmed(&tags.studios);
    }
    if !locked_all && video.kind == ItemKind::MusicVideo {
        if item.kind_fields.album.is_none() {
            item.kind_fields.album.clone_from(&tags.album);
        }
        if item.lists.artists.is_empty() {
            item.lists.artists.clone_from(&tags.artists);
        }
    }
    fill(&mut item.dates.production_year, tags.production_year);
    fill(&mut item.dates.premiere_date, tags.premiere_date);
    let numbers_from_tags = options.episode_infos
        && !locked_all
        && !video.has_nfo
        && video.kind == ItemKind::Episode
        && video.container.is_some_and(is_mp4);
    for (into, from) in [
        (&mut item.numbers.index, tags.index_number),
        (&mut item.numbers.parent_index, tags.parent_index_number),
    ] {
        if numbers_from_tags && from.is_some_and(|number| number > 0) {
            *into = from;
        } else {
            fill(into, from);
        }
    }
    if !locked(MetadataField::Name) {
        let title = tags
            .name
            .as_deref()
            .filter(|title| !title.trim().is_empty());
        let titles = if video.is_extra {
            options.titles && options.extras_titles
        } else {
            options.titles
        };
        if let Some(title) = title
            && titles
            && !video.has_nfo
        {
            item.names.name = Some(title.to_owned());
        }
        let sort = tags
            .forced_sort_name
            .as_deref()
            .filter(|sort| !sort.trim().is_empty());
        if item.names.forced_sort_name.is_none() {
            item.names.forced_sort_name = sort.map(str::to_owned);
        }
    }
    if let Some(premiere) = item.dates.premiere_date
        && item.dates.production_year.is_none()
    {
        item.dates.production_year = Some(premiere.year());
    }
    let blank = item
        .overview
        .as_deref()
        .is_none_or(|overview| overview.trim().is_empty());
    if !locked(MetadataField::Overview) && blank && tags.overview.is_some() {
        item.overview.clone_from(&tags.overview);
    }
    if !locked(MetadataField::Cast) && item.people.is_empty() {
        for person in &tags.people {
            if person.name.trim().is_empty() {
                continue;
            }
            let mut person = person.clone();
            person.role = person.role.map(|role| role.trim().to_owned());
            item.people.push(NfoPerson {
                person,
                sort_order: None,
                image_url: None,
            });
        }
    }
}

/// Sets `into` from `from` when it is empty.
fn fill<T>(into: &mut Option<T>, from: Option<T>) {
    if into.is_none() {
        *into = from;
    }
}

/// The values trimmed, empty ones left out (`Trimmed`).
fn trimmed(values: &[String]) -> Vec<String> {
    let mut kept = Vec::new();
    for value in values {
        let value = value.trim();
        if !value.is_empty() {
            kept.push(value.to_owned());
        }
    }
    kept
}

/// Whether a probed container is MP4's family.
fn is_mp4(container: &str) -> bool {
    container
        .split(',')
        .any(|name| name.eq_ignore_ascii_case("mp4"))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use chrono::Utc;
    use foxden_core::EmbeddedMetadata;
    use foxden_core::ItemKind;
    use foxden_core::MetadataField;

    use super::EmbeddedVideoOptions;
    use super::TaggedVideo;
    use crate::metadata::item_metadata::ItemMetadata;

    const MOVIE: TaggedVideo<'static> = TaggedVideo {
        kind: ItemKind::Movie,
        is_extra: false,
        has_nfo: false,
        container: Some("matroska,webm"),
    };

    fn tags() -> EmbeddedMetadata {
        EmbeddedMetadata {
            name: Some("Tag Title".to_owned()),
            forced_sort_name: Some("Title, Tag".to_owned()),
            overview: Some("From the tags.".to_owned()),
            genres: vec![" Drama ".to_owned(), " ".to_owned()],
            studios: vec!["Studio".to_owned()],
            official_rating: Some("PG".to_owned()),
            premiere_date: Utc.with_ymd_and_hms(2001, 5, 6, 0, 0, 0).single(),
            index_number: Some(4),
            parent_index_number: Some(2),
            ..EmbeddedMetadata::default()
        }
    }

    fn built(name: &str) -> ItemMetadata {
        let mut item = ItemMetadata::default();
        item.names.name = Some(name.to_owned());
        item
    }

    const TITLES: EmbeddedVideoOptions = EmbeddedVideoOptions {
        titles: true,
        extras_titles: false,
        episode_infos: false,
    };

    #[test]
    fn tags_fill_what_is_empty() {
        let mut item = built("file name");
        item.overview = Some("From the NFO.".to_owned());
        super::apply_video_tags(&mut item, &tags(), MOVIE, EmbeddedVideoOptions::default());
        assert_eq!(item.names.name.as_deref(), Some("file name"), "titles off");
        assert_eq!(item.names.forced_sort_name.as_deref(), Some("Title, Tag"));
        assert_eq!(item.overview.as_deref(), Some("From the NFO."), "kept");
        assert_eq!(item.lists.genres, ["Drama"], "trimmed, blanks left out");
        assert_eq!(item.lists.studios, ["Studio"]);
        assert_eq!(item.ratings.official_rating.as_deref(), Some("PG"));
        assert_eq!(item.dates.production_year, Some(2001), "from the date");
        assert_eq!(
            (item.numbers.parent_index, item.numbers.index),
            (Some(2), Some(4))
        );
    }

    #[test]
    fn titles_follow_the_switches_the_nfo_and_locks() {
        let title = |video: TaggedVideo<'_>, options, locked: bool| {
            let mut item = built("file name");
            if locked {
                item.settings.locked_fields.push(MetadataField::Name);
            }
            super::apply_video_tags(&mut item, &tags(), video, options);
            item.names.name.unwrap_or_default()
        };
        assert_eq!(title(MOVIE, TITLES, false), "Tag Title");
        assert_eq!(title(MOVIE, TITLES, true), "file name", "locked");
        let described = TaggedVideo {
            has_nfo: true,
            ..MOVIE
        };
        assert_eq!(title(described, TITLES, false), "file name", "the NFO's");
        let extra = TaggedVideo {
            is_extra: true,
            ..MOVIE
        };
        assert_eq!(title(extra, TITLES, false), "file name");
        let extras = EmbeddedVideoOptions {
            extras_titles: true,
            ..TITLES
        };
        assert_eq!(title(extra, extras, false), "Tag Title");
    }

    #[test]
    fn mp4_episode_numbers_beat_the_file_name_when_enabled() {
        let numbers = |container, episode_infos| {
            let mut item = built("S01E01");
            item.numbers.parent_index = Some(1);
            item.numbers.index = Some(1);
            let video = TaggedVideo {
                kind: ItemKind::Episode,
                container: Some(container),
                ..MOVIE
            };
            let options = EmbeddedVideoOptions {
                episode_infos,
                ..EmbeddedVideoOptions::default()
            };
            super::apply_video_tags(&mut item, &tags(), video, options);
            (item.numbers.parent_index, item.numbers.index)
        };
        assert_eq!(numbers("mov,mp4,m4a,3gp,3g2,mj2", true), (Some(2), Some(4)));
        assert_eq!(
            numbers("mov,mp4,m4a,3gp,3g2,mj2", false),
            (Some(1), Some(1))
        );
        assert_eq!(
            numbers("matroska,webm", true),
            (Some(1), Some(1)),
            "MP4 only"
        );
    }
}
