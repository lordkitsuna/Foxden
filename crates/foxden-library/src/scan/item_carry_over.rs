//! What a scanned item takes over from its stored self: dates and data
//! the scan does not decide, and images the build did not find.

use std::collections::HashMap;

use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;

use crate::build::RefreshTargets;
use crate::build::ScannedItem;

/// `carry_over` for every item already stored.
pub(crate) fn from_stored(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    refresh: &RefreshTargets,
) {
    for scanned in items {
        if let Some(previous) = stored.get(&scanned.item.id) {
            let images = if refresh.replaces_images(scanned.item.id) {
                Images::Replace
            } else {
                Images::Keep
            };
            carry_over(&mut scanned.item, previous, images);
        }
    }
}

/// What happens to the images the build did not find.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Images {
    /// Kept until their source is read again.
    Keep,
    /// `ReplaceAllImages`: NFO and embedded ones are dropped (read again
    /// by this refresh); uploads stay.
    Replace,
}

/// Keeps what the scan does not decide: when the item was added (Jellyfin
/// sets `DateCreated` once, when it first stores an item), root folder
/// dates (no file time) and fields other parts of the server set.
fn carry_over(item: &mut Item, previous: &Item, images: Images) {
    item.dates.date_created = previous.dates.date_created;
    if matches!(
        item.kind,
        ItemKind::AggregateFolder | ItemKind::UserRootFolder | ItemKind::CollectionFolder
    ) {
        item.dates.date_modified = previous.dates.date_modified;
    }
    item.data.clone_from(&previous.data);
    // What was read from an image file holds while it is unchanged.
    for image in &mut item.images {
        if let Some(known) = previous
            .images
            .iter()
            .find(|known| known.is_same_file(image))
        {
            image.width = known.width;
            image.height = known.height;
            image.blurhash.clone_from(&known.blurhash);
        }
    }
    keep_images(item, previous, images);
    item.hidden_images.clone_from(&previous.hidden_images);
    if let (Some(file), Some(known)) = (&mut item.file, &previous.file) {
        file.hidden_sidecars.clone_from(&known.hidden_sidecars);
    }
    item.dates.date_last_saved = previous.dates.date_last_saved;
    item.dates.date_last_media_added = previous.dates.date_last_media_added;
}

/// Uploaded images stay, and a singular upload wins over the folder's
/// image of its kind (ADR 0018). Images from other sources stay until
/// their source is read again (NFO, probe), unless folder artwork or an
/// upload now covers their kind. The build found only folder artwork.
fn keep_images(item: &mut Item, previous: &Item, images: Images) {
    let uploaded: Vec<ImageType> = previous
        .images
        .iter()
        .filter(|image| image.source == ImageSource::Uploaded && !image.kind.allows_multiple())
        .map(|image| image.kind)
        .collect();
    item.images.retain(|image| !uploaded.contains(&image.kind));
    let mut covered: Vec<ImageType> = item.images.iter().map(|image| image.kind).collect();
    covered.extend(uploaded);
    for image in &previous.images {
        let keep = match image.source {
            // Collages are the post-scan pass's to keep or replace.
            ImageSource::Uploaded | ImageSource::Collage => true,
            // Remote pictures belong to libraries scans never reach; a
            // child's picture is chosen again after the build.
            ImageSource::Folder | ImageSource::Remote | ImageSource::Child => false,
            ImageSource::Embedded | ImageSource::Nfo => {
                images == Images::Keep && !covered.contains(&image.kind)
            }
        };
        if keep {
            item.images.push(image.clone());
        }
    }
}
