//! Uploaded images: base64 bodies and their content types
//! (`ImageController`'s `GetFromBase64Stream` and
//! `TryGetImageExtensionFromContentType`).

use std::path::Path;
use std::path::PathBuf;

use axum::http::StatusCode;
use base64::Engine;
use chrono::SubsecRound;
use chrono::Utc;
use jf_core::ImageSource;
use jf_core::ImageType;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemImage;
use jf_images::ImageFacts;

use crate::ApiError;
use crate::AppState;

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
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    tokio::fs::write(&temporary, bytes).await.map_err(failed)?;
    tokio::fs::rename(&temporary, path).await.map_err(failed)
}

/// Stores `bytes` as the item's uploaded image of `kind` under the data
/// folder (ADR 0018) and saves the item's images: a singular kind
/// replaces the item's image of that kind (deleting an earlier upload's
/// file), a backdrop is appended. `extension` includes its dot.
///
/// # Errors
/// The file cannot be written or the images saved.
pub async fn attach_image(
    state: &AppState,
    item: &mut Item,
    kind: ImageType,
    bytes: Vec<u8>,
    extension: &str,
) -> Result<(), ApiError> {
    let folder = metadata_folder(&state.environment.paths.data_dir, item.id);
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
            let _ = tokio::fs::remove_file(&old.path).await;
        }
        item.images.retain(|old| old.kind != kind);
    }
    item.images.push(image);
    state.database.items().save_images(item).await?;
    state.library_change_notifier.updated(&state.config, item);
    Ok(())
}

/// `<data>/metadata/library/<first 2 hex>/<id>` (Jellyfin's internal
/// metadata path).
fn metadata_folder(data_dir: &Path, id: ItemId) -> PathBuf {
    let hex = id.as_uuid().simple().to_string();
    data_dir
        .join("metadata")
        .join("library")
        .join(&hex[..2])
        .join(hex)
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
/// extension (`image/png; charset=utf-8` counts as `image/png`).
pub fn image_extension(content_type: &str) -> Option<&'static str> {
    let media_type = content_type.split(';').next()?.trim().to_ascii_lowercase();
    match media_type.as_str() {
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some(".jpg"),
        "image/png" => Some(".png"),
        "image/gif" => Some(".gif"),
        "image/webp" => Some(".webp"),
        "image/bmp" | "image/x-ms-bmp" => Some(".bmp"),
        "image/svg+xml" => Some(".svg"),
        "image/tiff" => Some(".tiff"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(".ico"),
        "image/avif" => Some(".avif"),
        "image/jxl" => Some(".jxl"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {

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
}
