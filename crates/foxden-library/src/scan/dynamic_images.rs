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
    // second read of each).
    let _turn = REFRESHING.lock().await;
    let items = database.items().query(&query).await?.items;
    let mut changed = 0;
    for item in items {
        if refresh_item(database, data_dir, item).await? {
            changed += 1;
        }
    }
    Ok(changed)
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
        Some(item) => refresh_item(database, data_dir, item).await,
        None => Ok(false),
    }
}

/// Brings `item`'s generated image in line with what it should be.
async fn refresh_item(
    database: &Database,
    data_dir: &Path,
    mut item: Item,
) -> Result<bool, LibraryError> {
    let wanted = wanted(database, &item).await?;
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
    for old in generated {
        if old.source == ImageSource::Collage
            && !item.images.iter().any(|image| image.path == old.path)
        {
            let _ = tokio::fs::remove_file(&old.path).await;
        }
    }
    Ok(true)
}

/// An image this pass made.
fn is_generated(image: &ItemImage) -> bool {
    image.kind == ImageType::Primary
        && matches!(image.source, ImageSource::Child | ImageSource::Collage)
}

/// What `item`'s generated image should be.
async fn wanted(database: &Database, item: &Item) -> Result<Wanted, LibraryError> {
    let own = item
        .images
        .iter()
        .any(|image| image.kind == ImageType::Primary && !is_generated(image));
    if own {
        return Ok(Wanted::Nothing);
    }
    let members = match item.kind {
        // Only locked collections (`CollectionImageProvider.Supports`).
        ItemKind::BoxSet if !item.is_locked => return Ok(Wanted::Untouched),
        ItemKind::BoxSet | ItemKind::Playlist => linked_pictures(database, item.id).await?,
        ItemKind::Genre => {
            genre_members(database, item.id, &[ItemKind::Movie, ItemKind::Series]).await?
        }
        ItemKind::MusicGenre => {
            let kinds = [ItemKind::MusicAlbum, ItemKind::MusicVideo, ItemKind::Audio];
            genre_members(database, item.id, &kinds).await?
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

/// The items standing for a playlist's or collection's members, each
/// once, in order: the member, else its series (episodes) or album
/// (tracks) when that has a primary image.
async fn linked_pictures(database: &Database, id: ItemId) -> Result<Vec<Item>, LibraryError> {
    let items = database.items();
    let ids = database.linked_children().children(id).await?;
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
    let mut chosen: Vec<Item> = Vec::new();
    for id in ids {
        let Some(member) = by_id.get(&id) else {
            continue;
        };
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
        let picked = if let Some(series) = series {
            series
        } else if has_primary(member) {
            member
        } else if let Some(album) = album {
            album
        } else {
            continue;
        };
        if !chosen.iter().any(|item| item.id == picked.id) {
            chosen.push(picked.clone());
        }
    }
    Ok(chosen)
}

/// Up to four items of `kinds` with a primary image in the genre.
async fn genre_members(
    database: &Database,
    genre: ItemId,
    kinds: &[ItemKind],
) -> Result<Vec<Item>, LibraryError> {
    let query = ItemQuery {
        include_kinds: kinds.to_vec(),
        image_types: vec![ImageType::Primary],
        is_virtual: Some(false),
        values: ValueFilters {
            genre_ids: vec![genre],
            ..ValueFilters::default()
        },
        sort: vec![SortSpec {
            field: ItemSortField::SortName,
            direction: SortDirection::Ascending,
        }],
        limit: Some(GENRE_PICTURES),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    Ok(database.items().query(&query).await?.items)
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
