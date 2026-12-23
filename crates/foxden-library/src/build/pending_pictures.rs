//! `PendingPictures`: pictures found by a scan's probes, waiting to be
//! written in batches.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::ItemImage;
use foxden_os::background;

use crate::build::ScannedItem;
use crate::build::extracted_image::Existing;
use crate::build::extracted_image::ExtractedImage;

/// A picture of the item at `index` in the scan.
struct Extracted<T> {
    index: usize,
    image: T,
}

/// Pictures past this many bytes waiting are written before the scan
/// goes on.
const PENDING_PICTURE_BYTES: usize = 64 * 1024 * 1024;

/// Pictures found by probes, waiting to be written.
#[derive(Default)]
pub(crate) struct PendingPictures {
    pictures: Vec<Extracted<ExtractedImage>>,
    /// Items sharing a waiting picture's file (an album's tracks and
    /// their cover): the item's index and the file.
    sharing: Vec<Extracted<PathBuf>>,
    bytes: usize,
}

impl PendingPictures {
    /// Whether enough waits that it should be written before the scan
    /// goes on.
    pub(crate) fn is_full(&self) -> bool {
        self.bytes > PENDING_PICTURE_BYTES
    }

    pub(crate) fn push(&mut self, index: usize, image: ExtractedImage) {
        let shared = image.existing == Existing::Keep
            && self
                .pictures
                .iter()
                .any(|waiting| waiting.image.path == image.path);
        if shared {
            self.sharing.push(Extracted {
                index,
                image: image.path,
            });
            return;
        }
        self.bytes += image.data.len();
        self.pictures.push(Extracted { index, image });
    }

    /// Writes the pictures and gives each item its image; an uploaded
    /// image of the kind wins (ADR 0018).
    pub(crate) async fn save_into(&mut self, items: &mut [ScannedItem]) {
        let pictures = std::mem::take(&mut self.pictures);
        let sharing = std::mem::take(&mut self.sharing);
        self.bytes = 0;
        let saved = save_images(pictures).await;
        let mut given: Vec<Extracted<ItemImage>> = Vec::new();
        for shared in sharing {
            let image = saved
                .iter()
                .find(|saved| Path::new(&saved.image.path) == shared.image);
            if let Some(saved) = image {
                given.push(Extracted {
                    index: shared.index,
                    image: saved.image.clone(),
                });
            }
        }
        for each in saved.into_iter().chain(given) {
            let images = &mut items[each.index].item.images;
            if !images.iter().any(|image| image.kind == each.image.kind) {
                images.push(each.image);
            }
        }
    }
}

/// Writes the pictures on a blocking thread.
async fn save_images(images: Vec<Extracted<ExtractedImage>>) -> Vec<Extracted<ItemImage>> {
    let saved = background::spawn_blocking(move || {
        let mut saved = Vec::new();
        for extracted in images {
            if let Some(image) = extracted.image.save() {
                saved.push(Extracted {
                    index: extracted.index,
                    image,
                });
            }
        }
        saved
    })
    .await;
    saved.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use foxden_core::ImageType;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;

    use super::PendingPictures;
    use crate::build::ScannedItem;
    use crate::build::extracted_image::Existing;
    use crate::build::extracted_image::ExtractedImage;

    fn track(number: u128) -> ScannedItem {
        let id = ItemId::from_uuid(uuid::Uuid::from_u128(number));
        ScannedItem::new(Item::new(id, ItemKind::Audio, "Track"), Vec::new())
    }

    #[tokio::test]
    async fn an_albums_tracks_share_one_waiting_cover() {
        let folder = tempfile::tempdir().expect("temp dir");
        let cover = folder.path().join("album.jpg");
        let mut items = vec![track(1), track(2), track(3)];
        let mut pending = PendingPictures::default();
        for index in 0..items.len() {
            pending.push(
                index,
                ExtractedImage {
                    kind: ImageType::Primary,
                    path: cover.clone(),
                    data: vec![1; 1000],
                    existing: Existing::Keep,
                },
            );
        }
        assert_eq!(pending.bytes, 1000, "the cover waits once");
        pending.save_into(&mut items).await;
        for scanned in &items {
            assert_eq!(scanned.item.images.len(), 1, "every track has the cover");
            assert_eq!(scanned.item.images[0].path, cover.to_string_lossy());
        }
    }
}
