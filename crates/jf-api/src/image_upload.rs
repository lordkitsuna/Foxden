//! Uploaded images: base64 bodies and their content types
//! (`ImageController`'s `GetFromBase64Stream` and
//! `TryGetImageExtensionFromContentType`).

use axum::http::StatusCode;
use base64::Engine;

use crate::ApiError;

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
    use super::decode_base64;
    use super::image_extension;

    #[test]
    fn content_types_and_base64() {
        assert_eq!(image_extension("image/png; charset=utf-8"), Some(".png"));
        assert_eq!(image_extension("IMAGE/JPEG"), Some(".jpg"));
        assert_eq!(image_extension("application/octet-stream"), None);
        assert_eq!(decode_base64(b"aGVs\r\nbG8=").expect("decodes"), b"hello");
        assert!(decode_base64(b"***").is_err());
    }
}
