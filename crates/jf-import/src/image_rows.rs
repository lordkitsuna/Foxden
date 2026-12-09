//! `ImageRows`: Jellyfin's `BaseItemImageInfos` as item images, in their
//! stored order. Images in Jellyfin's own folders (the metadata folder:
//! downloaded, uploaded, extracted or generated pictures) are copied into
//! ours and kept as uploaded ones, so scans leave them alone; images
//! beside the media stay where they are as folder artwork; remote images
//! not yet downloaded keep their URL, as an NFO's do.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use jf_core::ImageSource;
use jf_core::ImageType;
use jf_core::ItemId;
use jf_core::ItemImage;

use crate::file_copy::FileCopy;
use crate::import_error::ImportError;
use crate::jellyfin_source::JellyfinSource;
use crate::path_map::PathMap;
use crate::source_values;

/// `ImageType` by stored integer.
const IMAGE_TYPES: &[&str] = &[
    "Primary",
    "Art",
    "Backdrop",
    "Banner",
    "Logo",
    "Thumb",
    "Disc",
    "Box",
    "Screenshot",
    "Menu",
    "Chapter",
    "BoxRear",
    "Profile",
];

/// The images of the imported items and the files to copy.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct ImageRows {
    pub images: HashMap<ItemId, Vec<ItemImage>>,
    pub files: Vec<FileCopy>,
    pub notes: Vec<String>,
}

/// A `BaseItemImageInfos` row.
struct SourceImage {
    item_id: String,
    path: String,
    image_type: i64,
    date_modified: Option<String>,
    width: i64,
    height: i64,
    blurhash: Option<Vec<u8>>,
}

impl ImageRows {
    /// Reads the images of the items in `imported`; `target` maps stored
    /// paths into this server's folders.
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(
        source: &JellyfinSource,
        target: &PathMap,
        imported: &HashSet<ItemId>,
    ) -> Result<Self, ImportError> {
        let stored = source_values::rows(
            source.connection(),
            "reading item images",
            "SELECT ItemId, Path, ImageType, DateModified, Width, Height, Blurhash
             FROM BaseItemImageInfos ORDER BY rowid",
            |row| {
                Ok(SourceImage {
                    item_id: row.get("ItemId")?,
                    path: row.get("Path")?,
                    image_type: row.get("ImageType")?,
                    date_modified: row.get("DateModified")?,
                    width: row.get("Width")?,
                    height: row.get("Height")?,
                    blurhash: row.get("Blurhash")?,
                })
            },
        )?;
        let mut rows = Self::default();
        for image in stored {
            let item = ItemId::from_uuid(source_values::guid(&image.item_id)?);
            if !imported.contains(&item) {
                continue;
            }
            if let Some(converted) = rows.image(source, target, &image)? {
                rows.images.entry(item).or_default().push(converted);
            }
        }
        rows.note_skipped(source)?;
        Ok(rows)
    }

    /// One image, its file queued for copying when it is in Jellyfin's
    /// own folders; `None` (noted) when that file is missing.
    fn image(
        &mut self,
        source: &JellyfinSource,
        target: &PathMap,
        image: &SourceImage,
    ) -> Result<Option<ItemImage>, ImportError> {
        let name = source_values::enum_name("ImageType", IMAGE_TYPES, image.image_type)?;
        let kind: ImageType = name
            .parse()
            .map_err(|_| ImportError::Unsupported(format!("the image type {name} is not known")))?;
        let (path, image_source) = if is_url(&image.path) {
            (image.path.clone(), ImageSource::Nfo)
        } else {
            let from = source.paths().map(&image.path);
            let to = target.map(&image.path);
            if is_within(&from, &source.folders().program_data)
                || is_within(&from, &source.folders().metadata)
            {
                if !from.is_file() {
                    self.notes
                        .push(format!("the image {} is missing", from.display()));
                    return Ok(None);
                }
                self.files.push(FileCopy {
                    from,
                    to: to.clone(),
                });
                (to.to_string_lossy().into_owned(), ImageSource::Uploaded)
            } else {
                (to.to_string_lossy().into_owned(), ImageSource::Folder)
            }
        };
        Ok(Some(ItemImage {
            kind,
            path,
            date_modified: source_values::optional_time(image.date_modified.as_deref())?,
            width: source_values::narrow(Some(image.width)).unwrap_or_default(),
            height: source_values::narrow(Some(image.height)).unwrap_or_default(),
            blurhash: image
                .blurhash
                .as_deref()
                .and_then(|bytes| String::from_utf8(bytes.to_vec()).ok()),
            source: image_source,
        }))
    }

    /// Notes the pictures made again rather than imported: chapter
    /// images and trickplay tiles.
    fn note_skipped(&mut self, source: &JellyfinSource) -> Result<(), ImportError> {
        struct Skipped {
            chapters: i64,
            trickplay: i64,
        }
        let counts = source_values::rows(
            source.connection(),
            "counting chapter images",
            "SELECT (SELECT count(*) FROM Chapters WHERE ImagePath IS NOT NULL) AS Chapters,
                    (SELECT count(*) FROM TrickplayInfos) AS Trickplay",
            |row| {
                Ok(Skipped {
                    chapters: row.get("Chapters")?,
                    trickplay: row.get("Trickplay")?,
                })
            },
        )?;
        let (chapters, trickplay) = counts
            .first()
            .map_or((0, 0), |counts| (counts.chapters, counts.trickplay));
        if chapters > 0 {
            self.notes.push(format!(
                "{chapters} chapter images are not imported; this server does not make them yet"
            ));
        }
        if trickplay > 0 {
            self.notes.push(format!(
                "trickplay tiles of {trickplay} resolutions are not imported (their descriptions are)"
            ));
        }
        Ok(())
    }
}

fn is_url(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_within(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
}
