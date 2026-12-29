//! The series, season and episode items of a Subscriptions library,
//! built from what rustpiped sent and what is stored.

use std::collections::HashMap;
use std::path::Path;

use chrono::DateTime;
use chrono::Datelike;
use chrono::Utc;
use foxden_core::EpisodeData;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::MetadataField;
use foxden_core::PathCase;
use foxden_library::build::BuildContext;
use reqwest::Url;
use uuid::Uuid;

use crate::RemoteChannel;
use crate::RemoteItem;
use crate::RemoteItemKind;
use crate::remote_paths;

/// The widest picture taken from Twitch's fixed sizes.
pub(crate) const PICTURE_WIDTH: u32 = 1280;

/// The rating of an age-restricted video: an age, which every rating
/// system reads as adults only.
pub const AGE_RESTRICTED: &str = "18";

/// The id of the item at `path`. YouTube ids are case-sensitive, so the
/// path always is, whatever `EnableCaseSensitiveItemIds` says (the ids
/// must not change with it: the feed would not bring the items back).
pub(crate) fn item_id(kind: ItemKind, path: &str, context: &BuildContext<'_>) -> ItemId {
    ItemId::from_key(
        kind,
        path,
        &context.data_dir.to_string_lossy(),
        PathCase::Sensitive,
    )
    .expect("a series, season or episode has a .NET type and a path")
}

/// A new item of `kind` at `path` in the library.
pub(crate) fn new_item(
    context: &BuildContext<'_>,
    kind: ItemKind,
    path: &str,
    name: &str,
    created: DateTime<Utc>,
) -> Item {
    let mut item = Item::new(item_id(kind, path, context), kind, name);
    item.path = Some(path.to_owned());
    item.links.top_parent_id = Some(context.library.id);
    item.is_folder = matches!(kind, ItemKind::Series | ItemKind::Season);
    item.dates.date_created = created;
    item.dates.date_modified = created;
    item
}

/// Whether the sync may set `field` (not locked by the user).
pub(crate) fn may_set(item: &Item, field: MetadataField) -> bool {
    !item.is_locked && !item.metadata.locked_fields.contains(&field)
}

/// The channel's series: the stored one brought up to date, or a new one.
pub(crate) fn series_item(
    context: &BuildContext<'_>,
    owner: Uuid,
    channel: &RemoteChannel,
    stored: Option<Item>,
) -> Item {
    let path = remote_paths::series_path(owner, channel.service, &channel.id);
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Series,
            &path,
            channel.display_name(),
            context.now,
        )
    });
    item.links.parent_id = Some(context.library.id);
    if may_set(&item, MetadataField::Name) {
        channel.display_name().clone_into(&mut item.names.name);
    }
    if let Some(description) = &channel.description
        && may_set(&item, MetadataField::Overview)
    {
        item.overview = Some(description.clone());
    }
    if !item.is_locked {
        set_remote_image(
            &mut item,
            ImageType::Primary,
            channel.avatar.as_deref(),
            context.now,
        );
        set_remote_image(
            &mut item,
            ImageType::Banner,
            channel.banner.as_deref(),
            context.now,
        );
    }
    item
}

/// A video's (or saved broadcast's) episode at `path`: the stored one
/// brought up to date, or a new one. Its season is set afterwards.
pub(crate) fn episode_item(
    context: &BuildContext<'_>,
    path: &str,
    series: &Item,
    remote: &RemoteItem,
    stored: Option<Item>,
) -> Item {
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Episode,
            path,
            remote.display_title(),
            remote.discovered_at,
        )
    });
    let upcoming = remote.kind == RemoteItemKind::Upcoming;
    // Twitch broadcasts have no upload time, and a YouTube stream's is
    // when it was announced: broadcasts are dated by their start.
    let released = if upcoming {
        remote.scheduled_start
    } else if remote.kind == RemoteItemKind::Live {
        remote.started.or(remote.uploaded)
    } else {
        remote.uploaded.or(remote.started)
    }
    .unwrap_or(remote.discovered_at);
    item.dates.end_date = remote.expires_at;
    item.media_type = Some(MediaType::Video);
    item.links.series_id = Some(series.id);
    item.is_virtual = upcoming && released > context.now;
    item.dates.premiere_date = Some(released);
    item.dates.production_year = Some(released.year());
    item.run_time_ticks = remote
        .duration
        .and_then(|duration| i64::try_from(duration.as_nanos() / 100).ok());
    if item.episode.is_none() {
        item.episode = Some(EpisodeData::default());
    }
    if !item.is_locked {
        if may_set(&item, MetadataField::Name) {
            remote.display_title().clone_into(&mut item.names.name);
        }
        // The feed's short description fills an empty overview only: the
        // full one, saved when the episode is opened (P20.9e), stays.
        if item.overview.is_none() && may_set(&item, MetadataField::Overview) {
            item.overview.clone_from(&remote.short_description);
        }
        set_remote_image(
            &mut item,
            ImageType::Primary,
            remote.picture(PICTURE_WIDTH).as_deref(),
            context.now,
        );
        if may_set(&item, MetadataField::OfficialRating) {
            rate(&mut item, remote.age_restricted);
        }
    }
    item
}

/// Rates an age-restricted video for adults (`AGE_RESTRICTED`), so
/// parental controls hide it; a video found not restricted loses that
/// rating. Unknown (`None`) changes nothing.
pub(crate) fn rate(item: &mut Item, age_restricted: Option<bool>) {
    match age_restricted {
        Some(true) => item.ratings.official_rating = Some(AGE_RESTRICTED.to_owned()),
        Some(false) if item.ratings.official_rating.as_deref() == Some(AGE_RESTRICTED) => {
            item.ratings.official_rating = None;
        }
        Some(false) | None => {}
    }
}

/// The season of `year` in `series`: stored, or new.
pub(crate) fn season_item(
    context: &BuildContext<'_>,
    series: &Item,
    year: i32,
    stored: Option<Item>,
) -> Item {
    let mut item = stored.unwrap_or_else(|| {
        new_item(
            context,
            ItemKind::Season,
            &remote_paths::season_path(series, year),
            &year.to_string(),
            context.now,
        )
    });
    item.links.parent_id = Some(series.id);
    item.links.series_id = Some(series.id);
    item.index_number = Some(year);
    item.dates.production_year = Some(year);
    item
}

/// Numbers each season's episodes by release, oldest first.
pub(crate) fn number_episodes(episodes: &mut HashMap<ItemId, Item>) {
    let mut by_season: HashMap<ItemId, Vec<Placed>> = HashMap::new();
    for episode in episodes.values() {
        if let Some(season) = episode.links.season_id {
            by_season.entry(season).or_default().push(Placed {
                released: episode.dates.premiere_date,
                id: episode.id,
            });
        }
    }
    for mut list in by_season.into_values() {
        list.sort_unstable_by_key(|placed| (placed.released, placed.id));
        for (number, placed) in (1..).zip(list) {
            if let Some(episode) = episodes.get_mut(&placed.id) {
                episode.index_number = Some(number);
            }
        }
    }
}

/// Whether the stored image `path` is the picture at `url`: the address
/// itself, or the file the sync downloaded it to (named by its hash).
#[must_use]
pub fn is_picture_of(path: &str, url: &str) -> bool {
    let first = first_url(url);
    path == url
        || Path::new(path).file_stem().is_some_and(|stem| {
            stem.eq_ignore_ascii_case(picture_stem(url).as_str())
                || stem.eq_ignore_ascii_case(picture_stem(first).as_str())
        })
}

/// The first of the alternatives in `urls` (`first|second`): a picture
/// kept before an alternative was added was kept under it alone.
#[must_use]
pub fn first_url(urls: &str) -> &str {
    urls.split('|').next().unwrap_or(urls).trim()
}

/// The name, without extension, of the file `url` is kept in.
#[must_use]
pub fn picture_stem(url: &str) -> String {
    foxden_core::md5_guid(url).simple().to_string()
}

/// Sets the item's `kind` image to rustpiped's picture at `url`, or
/// removes it, touching only the sync's own (`Remote`) pictures: one
/// uploaded or added otherwise stays. A new picture moves its date on,
/// so its tag changes. What is not an http(s) address counts as no
/// picture: a path from an answer would be served as a file of this
/// machine.
pub(crate) fn set_remote_image(
    item: &mut Item,
    kind: ImageType,
    url: Option<&str>,
    now: DateTime<Utc>,
) {
    let url = url.filter(|url| is_web_address(url));
    if item
        .images
        .iter()
        .any(|image| image.kind == kind && image.source != ImageSource::Remote)
    {
        return;
    }
    let position = item.images.iter().position(|image| image.kind == kind);
    match (position, url) {
        (Some(index), Some(url)) if is_picture_of(&item.images[index].path, url) => {}
        (Some(index), Some(url)) => item.images[index] = remote_image(kind, url, now),
        (None, Some(url)) => item.images.push(remote_image(kind, url, now)),
        (Some(index), None) => {
            item.images.remove(index);
        }
        (None, None) => {}
    }
}

/// Whether `url` is an http(s) address (rustpiped's pictures are; which
/// host is checked when one is fetched).
fn is_web_address(url: &str) -> bool {
    Url::parse(url)
        .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.has_host())
}

pub(crate) fn remote_image(kind: ImageType, url: &str, now: DateTime<Utc>) -> ItemImage {
    ItemImage {
        kind,
        path: url.to_owned(),
        date_modified: Some(now),
        width: 0,
        height: 0,
        blurhash: None,
        source: ImageSource::Remote,
    }
}

/// A season's episode, for numbering.
struct Placed {
    released: Option<DateTime<Utc>>,
    id: ItemId,
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_picture_kept_before_its_fallback_was_added_is_still_it() {
        let first = "https://tube.example/proxy/vi/a/hq720.jpg";
        let kept = format!("/kept/{}.jpg", super::picture_stem(first));
        let both = format!("{first}|https://tube.example/proxy/vi/a/hqdefault.jpg");
        assert!(
            super::is_picture_of(&kept, &both),
            "kept under its first address"
        );
        assert!(super::is_picture_of(&kept, first));
        assert!(!super::is_picture_of(
            &kept,
            "https://tube.example/proxy/vi/b/hq720.jpg"
        ));
        assert_eq!(super::first_url(&both), first);
    }

    use super::*;

    #[test]
    fn only_web_addresses_become_pictures() {
        let now = Utc::now();
        let mut item = Item::new(ItemId::from_uuid(Uuid::nil()), ItemKind::Episode, "Video");
        for refused in ["/etc/passwd", "file:///etc/passwd", "proxy/vi/a.jpg", ""] {
            set_remote_image(&mut item, ImageType::Primary, Some(refused), now);
            assert!(item.images.is_empty(), "{refused} is no picture");
        }
        let url = "https://tube.example.org/proxy/vi/a.jpg";
        set_remote_image(&mut item, ImageType::Primary, Some(url), now);
        assert_eq!(item.images.len(), 1, "an address is kept");
        set_remote_image(&mut item, ImageType::Primary, Some("/etc/passwd"), now);
        assert!(
            item.images.is_empty(),
            "a path in place of the address removes the picture"
        );
    }
}
