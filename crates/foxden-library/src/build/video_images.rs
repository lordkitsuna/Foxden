//! `video_images`: the pictures embedded in a video file (Matroska image
//! attachments, MP4 cover art) as its primary, backdrop and logo images,
//! as Jellyfin's `EmbeddedImageProvider` picks them.
//!
//! For each kind the item has no image of (an episode wants only a
//! primary): the first attached picture whose comment or file name
//! contains one of the kind's names, else, for the primary only, the
//! first picture. Jellyfin matches file names only on attachments ffprobe
//! does not report as pictures, so it never finds a Matroska cover's
//! name; matching them is a correction (ADR 0012). Files go to
//! `<cache>/extracted-video-images/<id>/<kind>.<ext>`.

use std::path::Path;

use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_probe::EmbeddedPicture;
use foxden_probe::StreamInfo;

use crate::build::extracted_image::Existing;
use crate::build::extracted_image::ExtractedImage;

/// The names that mark a picture of each kind (case-insensitive).
const PRIMARY_NAMES: &[&str] = &["poster", "folder", "cover", "default", "movie", "show"];
const BACKDROP_NAMES: &[&str] = &["backdrop", "background", "art"];
const LOGO_NAMES: &[&str] = &["logo"];

/// The pictures of a probed video to save, by kind.
#[must_use]
pub fn video_images(
    item: &Item,
    streams: &[StreamInfo],
    pictures: &[EmbeddedPicture],
    cache_dir: &Path,
) -> Vec<ExtractedImage> {
    let attached: Vec<&StreamInfo> = streams
        .iter()
        .filter(|stream| stream.disposition.attached_pic == 1)
        .collect();
    let kinds: &[(ImageType, &[&str])] = if item.kind == ItemKind::Episode {
        &[(ImageType::Primary, PRIMARY_NAMES)]
    } else {
        &[
            (ImageType::Primary, PRIMARY_NAMES),
            (ImageType::Backdrop, BACKDROP_NAMES),
            (ImageType::Logo, LOGO_NAMES),
        ]
    };
    let mut found = Vec::new();
    for &(kind, names) in kinds {
        if item.images.iter().any(|image| image.kind == kind) {
            continue;
        }
        let named = attached
            .iter()
            .copied()
            .find(|stream| is_named(stream, names));
        let chosen = match named {
            Some(stream) => stream,
            None if kind == ImageType::Primary => match attached.first() {
                Some(stream) => stream,
                None => continue,
            },
            None => continue,
        };
        let Some(picture) = pictures
            .iter()
            .find(|picture| picture.stream_index == chosen.index && !picture.data.is_empty())
        else {
            continue;
        };
        let name = format!("{}.{}", kind.as_str().to_lowercase(), extension(chosen));
        found.push(ExtractedImage {
            kind,
            path: cache_dir
                .join("extracted-video-images")
                .join(item.id.as_uuid().simple().to_string())
                .join(name),
            data: picture.data.clone(),
            existing: Existing::Replace,
        });
    }
    found
}

/// Whether the stream's comment or file name contains one of `names`.
fn is_named(stream: &StreamInfo, names: &[&str]) -> bool {
    ["comment", "filename"].iter().any(|tag| {
        stream.tags.get(*tag).is_some_and(|value| {
            let value = value.to_lowercase();
            names.iter().any(|name| value.contains(name))
        })
    })
}

/// The file extension for the picture's codec (Jellyfin's formats; JPEG
/// otherwise).
fn extension(stream: &StreamInfo) -> &'static str {
    match stream.codec_name.as_deref() {
        Some("png") => "png",
        Some("bmp") => "bmp",
        Some("gif") => "gif",
        Some("webp") => "webp",
        _ => "jpg",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use foxden_core::ImageType;
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemImage;
    use foxden_core::ItemKind;
    use foxden_probe::EmbeddedPicture;
    use foxden_probe::StreamInfo;

    /// A video stream, then a picture per (codec, file name).
    fn probed(files: &[(&str, &str)]) -> (Vec<StreamInfo>, Vec<EmbeddedPicture>) {
        let mut streams = vec![StreamInfo::default()];
        let mut pictures = Vec::new();
        for (offset, (codec, file_name)) in files.iter().enumerate() {
            let index = offset + 1;
            let mut stream = StreamInfo {
                index,
                codec_name: Some((*codec).to_owned()),
                tags: BTreeMap::from([("filename".to_owned(), (*file_name).to_owned())]),
                ..StreamInfo::default()
            };
            stream.disposition.attached_pic = 1;
            streams.push(stream);
            pictures.push(EmbeddedPicture {
                stream_index: index,
                data: vec![u8::try_from(index).expect("small")],
            });
        }
        (streams, pictures)
    }

    fn chosen(kind: ItemKind, files: &[(&str, &str)]) -> Vec<(ImageType, u8, String)> {
        let item = Item::new(
            ItemId::from_uuid(uuid::Uuid::from_u128(0xabc)),
            kind,
            "Heat",
        );
        let (streams, pictures) = probed(files);
        super::video_images(&item, &streams, &pictures, Path::new("/cache"))
            .into_iter()
            .map(|image| {
                let name = image
                    .path
                    .strip_prefix("/cache/extracted-video-images/00000000000000000000000000000abc")
                    .expect("item folder")
                    .to_string_lossy()
                    .into_owned();
                (image.kind, image.data[0], name)
            })
            .collect()
    }

    #[test]
    fn pictures_are_picked_by_name() {
        assert_eq!(chosen(ItemKind::Movie, &[]), [], "no pictures");
        assert_eq!(
            chosen(
                ItemKind::Movie,
                &[
                    ("mjpeg", "small.jpg"),
                    ("png", "FanArt.png"),
                    ("mjpeg", "cover.jpg"),
                    ("png", "clearlogo.png")
                ]
            ),
            [
                (ImageType::Primary, 3, "primary.jpg".to_owned()),
                (ImageType::Backdrop, 2, "backdrop.png".to_owned()),
                (ImageType::Logo, 4, "logo.png".to_owned()),
            ]
        );
        assert_eq!(
            chosen(ItemKind::Movie, &[("webp", "a.webp"), ("bmp", "b.bmp")]),
            [(ImageType::Primary, 1, "primary.webp".to_owned())],
            "the first as primary only"
        );
        assert_eq!(
            chosen(
                ItemKind::Episode,
                &[("gif", "x.gif"), ("png", "backdrop.png")]
            ),
            [(ImageType::Primary, 1, "primary.gif".to_owned())],
            "episodes take a primary only"
        );
    }

    #[test]
    fn comments_name_pictures_too() {
        let item = Item::new(
            ItemId::from_uuid(uuid::Uuid::from_u128(1)),
            ItemKind::Movie,
            "Heat",
        );
        let (mut streams, pictures) = probed(&[("mjpeg", "a.jpg"), ("mjpeg", "b.jpg")]);
        streams[2]
            .tags
            .insert("comment".to_owned(), "Cover (front)".to_owned());
        let images = super::video_images(&item, &streams, &pictures, Path::new("/c"));
        assert_eq!(images.len(), 1, "a primary only");
        assert_eq!(images[0].data, [2], "the commented picture");
    }

    #[test]
    fn kinds_the_item_has_are_skipped() {
        let mut item = Item::new(
            ItemId::from_uuid(uuid::Uuid::from_u128(1)),
            ItemKind::Movie,
            "Heat",
        );
        item.images.push(ItemImage::new(
            ImageType::Primary,
            "/m/poster.jpg".to_owned(),
            None,
        ));
        let (streams, mut pictures) = probed(&[("mjpeg", "cover.jpg"), ("mjpeg", "art.jpg")]);
        let kinds: Vec<ImageType> =
            super::video_images(&item, &streams, &pictures, Path::new("/c"))
                .iter()
                .map(|image| image.kind)
                .collect();
        assert_eq!(kinds, [ImageType::Backdrop]);
        pictures[1].data.clear();
        assert!(
            super::video_images(&item, &streams, &pictures, Path::new("/c")).is_empty(),
            "an incomplete picture is skipped"
        );
    }
}
