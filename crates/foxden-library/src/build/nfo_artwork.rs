//! `apply_nfo_artwork`: the images an NFO names (`<thumb>`,
//! `<fanart><thumb>`) as item images.
//!
//! Jellyfin downloads an NFO's remote images on a refresh when the item
//! has no image of that kind; here a URL is stored as the image's path and
//! fetched into the cache on first request (docs/architecture.md section 1); its date
//! (which goes into the image tag) is the scan that first saw the URL, so
//! clients refetch when the URL changes. Local paths
//! must name an existing file. Both apply only to kinds without folder
//! artwork, so folder files always win (Jellyfin lets a local NFO path
//! replace them until the next refresh, an inconsistency not kept).

use chrono::DateTime;
use chrono::SubsecRound;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;

use crate::metadata::ImageLocation;
use crate::metadata::NfoImage;

/// Replaces the item's NFO images with those of a freshly read NFO, read
/// at `now`.
pub fn apply_nfo_artwork(item: &mut Item, images: &[NfoImage], now: DateTime<Utc>) {
    let (earlier, kept): (Vec<ItemImage>, Vec<ItemImage>) = std::mem::take(&mut item.images)
        .into_iter()
        .partition(|image| image.source == ImageSource::Nfo);
    item.images = kept;
    for image in images {
        if item.images.iter().any(|known| known.kind == image.kind) {
            continue;
        }
        let found = match &image.location {
            ImageLocation::Remote(url) => {
                let seen = earlier
                    .iter()
                    .find(|known| known.kind == image.kind && known.path == *url)
                    .and_then(|known| known.date_modified);
                Some(ItemImage::new(
                    image.kind,
                    url.clone(),
                    seen.or(Some(now.trunc_subsecs(6))),
                ))
            }
            ImageLocation::File(path) => local_file(item, image.kind, path),
        };
        if let Some(found) = found {
            item.images.push(ItemImage {
                source: ImageSource::Nfo,
                ..found
            });
        }
    }
}

/// The image at a local path, if it is an existing file (`file:` URLs as
/// paths). Rare enough to check on the scan's thread.
fn local_file(item: &Item, kind: ImageType, location: &str) -> Option<ItemImage> {
    let Some(path) = file_path(location) else {
        tracing::warn!(file = %location, item = %item.names.name, "artwork named in an NFO is not an absolute path");
        return None;
    };
    let path = path.to_owned();
    let modified = std::fs::metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .and_then(|metadata| metadata.modified().ok());
    if let Some(modified) = modified {
        let modified = DateTime::<Utc>::from(modified).trunc_subsecs(6);
        return Some(ItemImage::new(kind, path, Some(modified)));
    }
    tracing::warn!(file = %path, item = %item.names.name, "artwork named in an NFO does not exist");
    None
}

/// The absolute path a file location names: `file:///x` and
/// `file://localhost/x` are `/x`; a location naming another host, or a
/// relative one (which would be read from the server's working folder),
/// is `None`.
fn file_path(location: &str) -> Option<&str> {
    let path = match location.strip_prefix("file://") {
        Some(rest) => rest.strip_prefix("localhost").unwrap_or(rest),
        None => location,
    };
    std::path::Path::new(path).is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use crate::metadata::ImageLocation;
    use crate::metadata::NfoImage;
    use chrono::DateTime;
    use chrono::TimeZone;
    use chrono::Utc;
    use foxden_core::ImageSource;
    use foxden_core::ImageType;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemImage;
    use foxden_core::ItemKind;

    fn at(second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, second)
            .single()
            .expect("valid")
    }

    fn remote(kind: ImageType, url: &str) -> NfoImage {
        NfoImage {
            kind,
            location: ImageLocation::Remote(url.to_owned()),
        }
    }

    fn dates(item: &Item) -> Vec<(ImageType, Option<DateTime<Utc>>)> {
        item.images
            .iter()
            .map(|image| (image.kind, image.date_modified))
            .collect()
    }

    #[test]
    fn a_url_keeps_the_date_it_was_first_seen() {
        let mut item = Item::new(
            ItemId::from_uuid(uuid::Uuid::from_u128(1)),
            ItemKind::Movie,
            "Heat",
        );
        item.images.push(ItemImage::new(
            ImageType::Backdrop,
            "/m/fanart.jpg".to_owned(),
            Some(at(0)),
        ));
        super::apply_nfo_artwork(
            &mut item,
            &[
                remote(ImageType::Primary, "https://x/a.jpg"),
                remote(ImageType::Backdrop, "https://x/b.jpg"),
            ],
            at(1),
        );
        assert_eq!(
            dates(&item),
            [
                (ImageType::Backdrop, Some(at(0))),
                (ImageType::Primary, Some(at(1)))
            ],
            "folder fanart kept, the remote one skipped"
        );
        assert_eq!(item.images[1].source, ImageSource::Nfo);
        super::apply_nfo_artwork(
            &mut item,
            &[
                remote(ImageType::Primary, "https://x/a.jpg"),
                remote(ImageType::Banner, "https://x/c.jpg"),
            ],
            at(2),
        );
        assert_eq!(
            dates(&item),
            [
                (ImageType::Backdrop, Some(at(0))),
                (ImageType::Primary, Some(at(1))),
                (ImageType::Banner, Some(at(2)))
            ]
        );
        super::apply_nfo_artwork(
            &mut item,
            &[remote(ImageType::Primary, "https://x/new.jpg")],
            at(3),
        );
        assert_eq!(
            dates(&item),
            [
                (ImageType::Backdrop, Some(at(0))),
                (ImageType::Primary, Some(at(3)))
            ],
            "a new URL is a new image; images the NFO dropped go"
        );
    }

    #[test]
    fn file_locations_are_absolute_paths() {
        assert_eq!(super::file_path("/media/a.jpg"), Some("/media/a.jpg"));
        assert_eq!(
            super::file_path("file:///media/a.jpg"),
            Some("/media/a.jpg")
        );
        assert_eq!(
            super::file_path("file://localhost/media/a.jpg"),
            Some("/media/a.jpg")
        );
        assert_eq!(super::file_path("file://server/media/a.jpg"), None);
        assert_eq!(super::file_path("file:a.jpg"), None);
    }
}
