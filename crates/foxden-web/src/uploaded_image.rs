//! `UploadedImage`: an image posted in a form's `file` field, encoded as
//! the API's image uploads take it (base64, with its type).

use axum::extract::Multipart;

/// A posted image.
pub struct UploadedImage {
    pub content_type: String,
    pub base64: String,
}

impl UploadedImage {
    /// The form's `file`; `None` when there is none or it is empty.
    pub async fn read(multipart: &mut Multipart) -> Option<Self> {
        let mut file = None;
        while let Ok(Some(field)) = multipart.next_field().await {
            if field.name() == Some("file") {
                let content_type = field.content_type().unwrap_or_default().to_owned();
                if let Ok(bytes) = field.bytes().await {
                    file = Some((content_type, bytes));
                }
            }
        }
        let (content_type, bytes) = file.filter(|(_, bytes)| !bytes.is_empty())?;
        let base64 = {
            use base64::Engine;

            base64::engine::general_purpose::STANDARD.encode(&bytes)
        };
        Some(Self {
            content_type,
            base64,
        })
    }
}
