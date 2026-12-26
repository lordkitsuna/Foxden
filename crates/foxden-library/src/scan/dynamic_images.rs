//! `refresh_dynamic_images`: the primary images Jellyfin's dynamic image
//! providers make for items without one of their own:
//! - a locked collection takes its first member's picture
//!   (`CollectionImageProvider`, one picture, no collage); here it points
//!   at that file (`ImageSource::Child`);
//! - a playlist gets a square collage of its items' pictures
//!   (`PlaylistImageProvider`), a genre of up to four movies' or
//!   series' and a music genre of up to four albums', music videos' or
//!   tracks' (`GenreImageProvider`, `MusicGenreImageProvider`; Jellyfin
//!   picks them at random, here by sort name), drawn as `square_collage`
//!   into the item's metadata folder (`ImageSource::Collage`).
//!
//! An item's pictures are those of its members, an episode standing in
//! with its series' and a track with its album's when they have none
//! (`GetItemsWithImages`). The image is remade when that list of files
//! changes (the collage's file name is a hash of it) and removed when
//! nothing is left. Library tiles get no collage (user decision
//! 2026-12-14).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use chrono::SubsecRound;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::ServerPaths;
use foxden_db::Database;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_db::TotalCount;
use foxden_db::ValueFilters;
use foxden_images::ImageFacts;
use foxden_os::background;

use crate::LibraryError;

/// Genres and music genres use this many items.
const GENRE_PICTURES: u32 = 4;
/// What a genre's collage is drawn from.
const VIDEO_GENRE_KINDS: [ItemKind; 2] = [ItemKind::Movie, ItemKind::Series];
/// What a music genre's collage is drawn from.
const MUSIC_GENRE_KINDS: [ItemKind; 3] =
    [ItemKind::MusicAlbum, ItemKind::MusicVideo, ItemKind::Audio];

/// One refresh at a time. A playlist's refresh after each change and the
/// scan's pass over every item would otherwise race: the one that read
/// the members first could save its older image last, or remove the
/// collage the other had just saved. Each refresh reads the item again
/// once it has its turn.
static REFRESHING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What an item's image should be.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wanted {
    /// Leave the item as it is.
    Untouched,
    /// No generated image.
    Nothing,
    /// The member's picture.
    Picture(ItemImage),
    /// A collage of these files.
    Collage(Vec<PathBuf>),
}

/// Brings the generated images of collections, playlists and genres up
/// to date; how many items changed. `data_dir` is the program data
/// folder (collages go below its `metadata` folder).
///
/// # Errors
/// The database fails.
pub async fn refresh_dynamic_images(
    database: &Database,
    data_dir: &Path,
) -> Result<usize, LibraryError> {
    let query = ItemQuery {
        include_kinds: vec![
            ItemKind::BoxSet,
            ItemKind::Playlist,
            ItemKind::Genre,
            ItemKind::MusicGenre,
        ],
        include_by_name: true,
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    // One turn for the pass, and the items as the query read them (no
    // second read of each); their members read for all at once.
    let _turn = REFRESHING.lock().await;
    let items = database.items().query(&query).await?.items;
    let mut members = all_members(database, &items).await?;
    let mut changed = 0;
    for item in items {
        let item_members = members.remove(&item.id).unwrap_or_default();
        if refresh_item(database, data_dir, item, Some(item_members)).await? {
            changed += 1;
        }
    }
    Ok(changed)
}

/// The members standing for each of `items` (as `members` finds them
/// one by one), in a few queries for all.
async fn all_members(
    database: &Database,
    items: &[Item],
) -> Result<HashMap<ItemId, Vec<Item>>, LibraryError> {
    let ids_of = |kind: ItemKind| -> Vec<ItemId> {
        items
            .iter()
            .filter(|item| item.kind == kind)
            .map(|item| item.id)
            .collect()
    };
    let mut members = HashMap::new();
    for (genre_kind, kinds) in [
        (ItemKind::Genre, &VIDEO_GENRE_KINDS[..]),
        (ItemKind::MusicGenre, &MUSIC_GENRE_KINDS[..]),
    ] {
        let genres = ids_of(genre_kind);
        if genres.is_empty() {
            continue;
        }
        let samples = database
            .items()
            .genre_samples(&genre_query(kinds), &genres, GENRE_PICTURES)
            .await?;
        members.extend(samples);
    }
    // Unlocked collections are left as they are (`wanted`).
    let linked: Vec<ItemId> = items
        .iter()
        .filter(|item| {
            item.kind == ItemKind::Playlist || (item.kind == ItemKind::BoxSet && item.is_locked)
        })
        .map(|item| item.id)
        .collect();
    if !linked.is_empty() {
        members.extend(linked_pictures_of(database, &linked).await?);
    }
    Ok(members)
}

/// `refresh_dynamic_images` for one item (after a playlist or collection
/// changed); whether its image changed.
///
/// # Errors
/// The database fails.
pub async fn refresh_dynamic_image(
    database: &Database,
    data_dir: &Path,
    id: ItemId,
) -> Result<bool, LibraryError> {
    let _turn = REFRESHING.lock().await;
    match database.items().get(id).await? {
        Some(item) => refresh_item(database, data_dir, item, None).await,
        None => Ok(false),
    }
}

/// Brings `item`'s generated image in line with what it should be;
/// `members` are those standing for its members when already read.
async fn refresh_item(
    database: &Database,
    data_dir: &Path,
    mut item: Item,
    members: Option<Vec<Item>>,
) -> Result<bool, LibraryError> {
    let wanted = wanted(database, &item, members).await?;
    if wanted == Wanted::Untouched {
        return Ok(false);
    }
    let generated: Vec<ItemImage> = item
        .images
        .iter()
        .filter(|image| is_generated(image))
        .cloned()
        .collect();
    let image = match wanted {
        Wanted::Untouched | Wanted::Nothing => None,
        Wanted::Picture(picture) => Some(ItemImage {
            source: ImageSource::Child,
            ..picture
        }),
        Wanted::Collage(paths) => {
            let folder =
                ServerPaths::item_metadata_dir(&ServerPaths::metadata_dir_of(data_dir), item.id);
            let file = folder.join(format!("collage-{}.png", collage_key(&paths)));
            let name = file.to_string_lossy().into_owned();
            if generated.iter().any(|image| image.path == name) {
                return Ok(false);
            }
            match collage_image(&file, paths).await {
                Some(image) => Some(image),
                None => return Ok(false),
            }
        }
    };
    let old_paths: Vec<&str> = generated.iter().map(|old| old.path.as_str()).collect();
    let new_paths: Vec<&str> = image.iter().map(|new| new.path.as_str()).collect();
    if old_paths == new_paths {
        return Ok(false);
    }
    item.images.retain(|image| !is_generated(image));
    item.images.extend(image);
    database.items().save_images(&item).await?;
    // Only collages this pass wrote, in the item's metadata folder: a
    // path from the database (an import, a restored backup) may name
    // anything (audit 2026-12-25).
    let folder = ServerPaths::item_metadata_dir(&ServerPaths::metadata_dir_of(data_dir), item.id);
    for old in generated {
        let path = Path::new(&old.path);
        if old.source == ImageSource::Collage
            && !item.images.iter().any(|image| image.path == old.path)
            && path.parent() == Some(folder.as_path())
        {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    Ok(true)
}

/// An image this pass made.
fn is_generated(image: &ItemImage) -> bool {
    image.kind == ImageType::Primary
        && matches!(image.source, ImageSource::Child | ImageSource::Collage)
}

/// What `item`'s generated image should be (`members` as for
/// `refresh_item`).
async fn wanted(
    database: &Database,
    item: &Item,
    members: Option<Vec<Item>>,
) -> Result<Wanted, LibraryError> {
    let own = item
        .images
        .iter()
        .any(|image| image.kind == ImageType::Primary && !is_generated(image));
    if own {
        return Ok(Wanted::Nothing);
    }
    let members = match (item.kind, members) {
        // Only locked collections (`CollectionImageProvider.Supports`).
        (ItemKind::BoxSet, _) if !item.is_locked => return Ok(Wanted::Untouched),
        (
            ItemKind::BoxSet | ItemKind::Playlist | ItemKind::Genre | ItemKind::MusicGenre,
            Some(members),
        ) => members,
        (ItemKind::BoxSet | ItemKind::Playlist, None) => linked_pictures_of(database, &[item.id])
            .await?
            .remove(&item.id)
            .unwrap_or_default(),
        (ItemKind::Genre, None) => genre_members(database, item.id, &VIDEO_GENRE_KINDS).await?,
        (ItemKind::MusicGenre, None) => {
            genre_members(database, item.id, &MUSIC_GENRE_KINDS).await?
        }
        _ => return Ok(Wanted::Untouched),
    };
    if item.kind == ItemKind::BoxSet {
        // `CreateSingleImage`: the first local primary with an extension.
        let first = members.iter().find_map(|member| {
            local_image(member, ImageType::Primary)
                .filter(|image| Path::new(&image.path).extension().is_some())
        });
        return Ok(first.map_or(Wanted::Nothing, |image| Wanted::Picture(image.clone())));
    }
    // `GetStripCollageImagePaths`: the primary, else the thumb.
    let paths: Vec<PathBuf> = members
        .iter()
        .filter_map(|member| {
            local_image(member, ImageType::Primary)
                .or_else(|| local_image(member, ImageType::Thumb))
        })
        .map(|image| PathBuf::from(&image.path))
        .collect();
    Ok(if paths.is_empty() {
        Wanted::Nothing
    } else {
        Wanted::Collage(paths)
    })
}

/// For each of `parents` (playlists, collections), the items standing
/// for its members, each once, in order: the member, else its series
/// (episodes) or album (tracks) when that has a primary image.
async fn linked_pictures_of(
    database: &Database,
    parents: &[ItemId],
) -> Result<HashMap<ItemId, Vec<Item>>, LibraryError> {
    let items = database.items();
    let links = database.linked_children().links(parents).await?;
    let mut ids: Vec<ItemId> = links.iter().map(|link| link.child).collect();
    ids.sort_unstable_by_key(|id| id.as_uuid());
    ids.dedup();
    let members = items.get_many(&ids).await?;
    let mut related: Vec<ItemId> = members
        .iter()
        .flat_map(|member| {
            [
                member.links.series_id,
                member.links.owner_id.or(member.links.parent_id),
            ]
        })
        .flatten()
        .collect();
    related.sort_unstable_by_key(|id| id.as_uuid());
    related.dedup();
    let related: HashMap<ItemId, Item> = items
        .get_many(&related)
        .await?
        .into_iter()
        .map(|item| (item.id, item))
        .collect();
    let by_id: HashMap<ItemId, &Item> = members.iter().map(|member| (member.id, member)).collect();
    let mut chosen: HashMap<ItemId, Vec<Item>> = HashMap::new();
    for link in links {
        let Some(member) = by_id.get(&link.child) else {
            continue;
        };
        let Some(picked) = picture_for(member, &related) else {
            continue;
        };
        let list = chosen.entry(link.parent).or_default();
        if !list.iter().any(|item| item.id == picked.id) {
            list.push(picked.clone());
        }
    }
    Ok(chosen)
}

/// The item standing for `member`: its series (an episode's) when that
/// has a primary image, else the member when it has one, else its album
/// (a track's) when that has one.
fn picture_for<'a>(member: &'a Item, related: &'a HashMap<ItemId, Item>) -> Option<&'a Item> {
    let series = member
        .links
        .series_id
        .filter(|_| member.kind == ItemKind::Episode)
        .and_then(|series| related.get(&series))
        .filter(|series| has_primary(series));
    let album = member
        .links
        .owner_id
        .or(member.links.parent_id)
        .and_then(|parent| related.get(&parent))
        .filter(|parent| parent.kind == ItemKind::MusicAlbum && has_primary(parent));
    if series.is_some() {
        series
    } else if has_primary(member) {
        Some(member)
    } else {
        album
    }
}

/// Up to four items of `kinds` with a primary image in the genre.
async fn genre_members(
    database: &Database,
    genre: ItemId,
    kinds: &[ItemKind],
) -> Result<Vec<Item>, LibraryError> {
    let query = ItemQuery {
        values: ValueFilters {
            genre_ids: vec![genre],
            ..ValueFilters::default()
        },
        limit: Some(GENRE_PICTURES),
        ..genre_query(kinds)
    };
    Ok(database.items().query(&query).await?.items)
}

/// The items of `kinds` a genre's collage is drawn from (the genre
/// added by the caller), by sort name.
fn genre_query(kinds: &[ItemKind]) -> ItemQuery {
    ItemQuery {
        include_kinds: kinds.to_vec(),
        image_types: vec![ImageType::Primary],
        is_virtual: Some(false),
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    }
}

/// Whether `item` has a primary image of any source.
fn has_primary(item: &Item) -> bool {
    item.images
        .iter()
        .any(|image| image.kind == ImageType::Primary)
}

/// `item`'s first image of `kind` when it is a local file.
fn local_image(item: &Item, kind: ImageType) -> Option<&ItemImage> {
    item.images
        .iter()
        .find(|image| image.kind == kind)
        .filter(|image| !image.path.starts_with("http://") && !image.path.starts_with("https://"))
}

/// A short name for a list of pictures.
fn collage_key(paths: &[PathBuf]) -> String {
    let mut joined = String::new();
    for path in paths {
        joined.push_str(&path.to_string_lossy());
        joined.push('\n');
    }
    let hash = foxden_core::md5_guid(&joined).simple().to_string();
    hash[..16].to_owned()
}

/// Draws the collage into `file`; its image, or `None` when no picture
/// could be drawn or the file not written.
async fn collage_image(file: &Path, paths: Vec<PathBuf>) -> Option<ItemImage> {
    let target = file.to_path_buf();
    let drawn = background::spawn_blocking(move || {
        let png = foxden_images::square_collage(&paths, foxden_images::COLLAGE_SIZE)?;
        if let Some(folder) = target.parent() {
            std::fs::create_dir_all(folder).ok()?;
        }
        std::fs::write(&target, png).ok()?;
        ImageFacts::read(&target).ok()
    })
    .await
    .ok()
    .flatten();
    let Some(facts) = drawn else {
        tracing::warn!(file = %file.display(), "cannot draw a collage");
        return None;
    };
    Some(ItemImage {
        width: i32::try_from(facts.width).unwrap_or(0),
        height: i32::try_from(facts.height).unwrap_or(0),
        blurhash: Some(facts.blurhash),
        source: ImageSource::Collage,
        ..ItemImage::new(
            ImageType::Primary,
            file.to_string_lossy().into_owned(),
            Some(Utc::now().trunc_subsecs(6)),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_collage_name_follows_its_pictures() {
        let one = collage_key(&[PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")]);
        let other = collage_key(&[PathBuf::from("/b.jpg"), PathBuf::from("/a.jpg")]);
        assert_eq!(one.len(), 16);
        assert_ne!(one, other, "the order counts");
        assert_eq!(
            one,
            collage_key(&[PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")])
        );
    }
}
