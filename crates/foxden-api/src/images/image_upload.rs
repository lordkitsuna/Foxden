//! Uploaded images: base64 bodies and their content types
//! (`ImageController`'s `GetFromBase64Stream` and
//! `TryGetImageExtensionFromContentType`). Uploads are raster images only:
//! no SVG, whatever the declared type, since an SVG served from the
//! server's origin can run script (audit 2026-12-25).

use std::io::ErrorKind;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use axum::http::StatusCode;
use base64::Engine;
use chrono::SubsecRound;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ServerPaths;
use foxden_images::ImageFacts;

use crate::ApiError;
use crate::AppState;
use crate::events::server_events;

/// `FromBase64Transform`: base64 with white space ignored.
///
/// # Errors
/// The body is not base64 (400).
pub fn decode_base64(body: &[u8]) -> Result<Vec<u8>, ApiError> {
    let text: Vec<u8> = body
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))
}

/// Writes an uploaded image through a temporary file.
///
/// # Errors
/// The folder or file cannot be written.
pub async fn write_image(
    folder: &std::path::Path,
    path: &std::path::Path,
    bytes: Vec<u8>,
) -> Result<(), ApiError> {
    let failed = |error: std::io::Error| ApiError::Internal(error.to_string());
    tokio::fs::create_dir_all(folder).await.map_err(failed)?;
    let temporary = foxden_core::temporary_file::beside(path);
    tokio::fs::write(&temporary, bytes).await.map_err(failed)?;
    tokio::fs::rename(&temporary, path).await.map_err(failed)
}

/// Stores `bytes` as the item's uploaded image of `kind` under the data
/// folder (ADR 0018) and saves the item's images: a singular kind
/// replaces the item's image of that kind (deleting an earlier upload's
/// file), a backdrop is appended. The file's extension follows the bytes
/// ([`raster_extension`]).
///
/// # Errors
/// The bytes are no raster image the server takes (500, as for a
/// download that is no image), the file cannot be written or the images
/// saved.
pub async fn attach_image(
    state: &AppState,
    item: &mut Item,
    kind: ImageType,
    bytes: Vec<u8>,
) -> Result<(), ApiError> {
    let Some(extension) = raster_extension(&bytes) else {
        return Err(ApiError::Internal(
            "the image is not in a supported format".to_owned(),
        ));
    };
    let data_dir = &state.environment.paths.data_dir;
    let folder = metadata_folder(data_dir, item.id);
    let path = folder.join(format!("{}{extension}", file_stem(item, kind)));
    write_image(&folder, &path, bytes).await?;
    let read_path = path.clone();
    let facts = tokio::task::spawn_blocking(move || ImageFacts::read(&read_path).ok())
        .await
        .ok()
        .flatten();
    let mut image = ItemImage {
        source: ImageSource::Uploaded,
        ..ItemImage::new(
            kind,
            path.to_string_lossy().into_owned(),
            Some(Utc::now().trunc_subsecs(6)),
        )
    };
    if let Some(facts) = facts {
        image.width = i32::try_from(facts.width).unwrap_or(0);
        image.height = i32::try_from(facts.height).unwrap_or(0);
        image.blurhash = Some(facts.blurhash);
    }
    if !kind.allows_multiple() {
        let replaced: Vec<ItemImage> = item
            .images
            .iter()
            .filter(|old| old.kind == kind)
            .cloned()
            .collect();
        for old in replaced
            .iter()
            .filter(|old| old.source == ImageSource::Uploaded && old.path != image.path)
        {
            delete_uploaded_file(data_dir, item.id, &old.path).await;
        }
        item.images.retain(|old| old.kind != kind);
    }
    item.images.push(image);
    state.database.items().save_images(item).await?;
    server_events::item_updated(state, item);
    Ok(())
}

/// Deletes the file of an uploaded image of the item `id`, but only when
/// it lies below the item's own metadata folder, where uploads go. The
/// path comes from the database, which an import or a restore filled, so
/// a path elsewhere stays on disk (as subtitle deletion does).
pub async fn delete_uploaded_file(data_dir: &Path, id: ItemId, path: &str) {
    if !is_below(Path::new(path), &metadata_folder(data_dir, id)) {
        tracing::info!(
            file = path,
            "an uploaded image outside the item's metadata folder is not deleted"
        );
        return;
    }
    match tokio::fs::remove_file(path).await {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            tracing::warn!(file = path, %error, "cannot delete an uploaded image");
        }
        _ => {}
    }
}

/// Whether `path` names something below `folder`: it starts with it and
/// has no `..` part that could lead back out.
#[must_use]
pub fn is_below(path: &Path, folder: &Path) -> bool {
    path != folder
        && path.starts_with(folder)
        && !path.components().any(|part| part == Component::ParentDir)
}

/// `<data>/metadata/library/<first 2 hex>/<id>` (Jellyfin's internal
/// metadata path).
fn metadata_folder(data_dir: &Path, id: ItemId) -> PathBuf {
    ServerPaths::item_metadata_dir(&ServerPaths::metadata_dir_of(data_dir), id)
}

/// `primary`, `logo`...; backdrops `backdrop`, `backdrop1`... (the first
/// name no uploaded backdrop has).
fn file_stem(item: &Item, kind: ImageType) -> String {
    let base = kind.as_str().to_ascii_lowercase();
    if !kind.allows_multiple() {
        return base;
    }
    let taken = |stem: &str| {
        item.images.iter().any(|image| {
            image.source == ImageSource::Uploaded
                && Path::new(&image.path)
                    .file_stem()
                    .and_then(|name| name.to_str())
                    == Some(stem)
        })
    };
    let mut number = 0;
    loop {
        let stem = if number == 0 {
            base.clone()
        } else {
            format!("{base}{number}")
        };
        if !taken(&stem) {
            return stem;
        }
        number += 1;
    }
}

/// `TryGetImageExtensionFromContentType`: an image media type's
/// extension (`image/png; charset=utf-8` counts as `image/png`). Unlike
/// Jellyfin, `image/svg+xml` is no upload type: its answer is the same
/// "Incorrect ContentType." as for any type that is no image.
pub fn image_extension(content_type: &str) -> Option<&'static str> {
    let media_type = content_type.split(';').next()?.trim().to_ascii_lowercase();
    match media_type.as_str() {
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/gif" => Some(".gif"),
        "image/webp" => Some(".webp"),
        "image/bmp" | "image/x-ms-bmp" => Some(".bmp"),
        "image/tiff" => Some(".tiff"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(".ico"),
        "image/avif" => Some(".avif"),
        "image/jxl" => Some(".jxl"),
        _ => None,
    }
}

/// The extension (with its dot) of the raster format `bytes` are in,
/// from their first bytes, whatever type the client declared: one of the
/// formats [`image_extension`] takes. `None` for anything else, SVG and
/// other text included.
#[must_use]
pub fn raster_extension(bytes: &[u8]) -> Option<&'static str> {
    /// A JPEG XL container: its `JXL ` box first.
    const JXL_CONTAINER: [u8; 12] = [
        0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ];
    // An ISO media file's first box (`ftyp`) names its brand.
    let brand = bytes.get(4..12);
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(".jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(".png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(".gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        Some(".webp")
    } else if bytes.starts_with(b"BM") {
        Some(".bmp")
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some(".tiff")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Some(".ico")
    } else if brand == Some(b"ftypavif".as_slice()) || brand == Some(b"ftypavis".as_slice()) {
        Some(".avif")
    } else if bytes.starts_with(&[0xFF, 0x0A]) || bytes.starts_with(&JXL_CONTAINER) {
        Some(".jxl")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn content_types_and_base64() {
        assert_eq!(
            super::image_extension("image/png; charset=utf-8"),
            Some(".png")
        );
        assert_eq!(super::image_extension("IMAGE/JPEG"), Some(".jpg"));
        assert_eq!(super::image_extension("application/octet-stream"), None);
        assert_eq!(
            super::decode_base64(b"aGVs\r\nbG8=").expect("decodes"),
            b"hello"
        );
        assert!(super::decode_base64(b"***").is_err());
    }

    #[test]
    fn svg_is_no_upload() {
        assert_eq!(super::image_extension("image/svg+xml"), None);
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        assert_eq!(super::raster_extension(svg), None);
        let declared = b"<?xml version=\"1.0\"?><svg/>";
        assert_eq!(super::raster_extension(declared), None);
        assert_eq!(super::raster_extension(b""), None);
        assert_eq!(super::raster_extension(b"hello"), None);
    }

    #[test]
    fn the_extension_follows_the_bytes() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 2, image::Rgb([1, 2, 3]))
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("png");
        assert_eq!(super::raster_extension(png.get_ref()), Some(".png"));
        assert_eq!(
            super::raster_extension(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(".jpg")
        );
        assert_eq!(super::raster_extension(&[0xFF, 0x0A, 0x00]), Some(".jxl"));
    }

    #[test]
    fn only_paths_below_the_folder() {
        let folder = Path::new("/data/metadata/library/ab/abcd");
        assert!(super::is_below(&folder.join("primary.png"), folder));
        assert!(!super::is_below(folder, folder), "not the folder itself");
        assert!(!super::is_below(Path::new("/etc/passwd"), folder));
        assert!(!super::is_below(
            &folder.join("../../x/primary.png"),
            folder
        ));
        assert!(!super::is_below(
            Path::new("/data/metadata/library/ab/abcdef/primary.png"),
            folder
        ));
    }
}
