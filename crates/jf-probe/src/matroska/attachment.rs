//! `Attachment`: an `AttachedFile`; only images' data is read.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::element;
use crate::matroska::ids;

/// The largest name, type or description read.
const TEXT_LIMIT: u64 = 64 * 1024;

/// One attached file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attachment {
    pub uid: u64,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub description: Option<String>,
    pub data_size: u64,
    /// Where the file's data starts in the Matroska file.
    pub data_start: u64,
    /// An image's data: whole up to `IMAGE_LIMIT`, else its start (for
    /// the size, past EXIF and ICC segments).
    pub image_data: Vec<u8>,
}

/// The largest image read whole.
const IMAGE_LIMIT: u64 = 32 * 1024 * 1024;
/// Bytes read of a larger image.
const IMAGE_HEAD_LIMIT: u64 = 1024 * 1024;

impl Attachment {
    /// The whole image, when it was read whole.
    #[must_use]
    pub fn complete_image(&self) -> Option<&[u8]> {
        let read = u64::try_from(self.image_data.len()).ok()?;
        (read > 0 && read == self.data_size).then_some(self.image_data.as_slice())
    }

    /// The files in an `Attachments` element; only images' data is read.
    ///
    /// # Errors
    /// Reading fails or an element is invalid.
    pub fn read_all<R: Read + Seek>(
        reader: &mut EbmlReader<'_, R>,
        attachments: &ElementHeader,
    ) -> Result<Vec<Self>, ProbeError> {
        let mut found = Vec::new();
        for file in reader.children(attachments)? {
            if file.id != ids::ATTACHED_FILE {
                continue;
            }
            let mut attachment = Self::default();
            for child in reader.children(&file)? {
                match child.id {
                    ids::FILE_DATA => {
                        attachment.data_size = child.size.unwrap_or(0);
                        attachment.data_start = child.data_start;
                    }
                    ids::FILE_UID => attachment.uid = element::unsigned(&reader.data(&child, 8)?),
                    ids::FILE_NAME => {
                        attachment.file_name =
                            Some(element::text(&reader.data(&child, TEXT_LIMIT)?))
                    }
                    ids::FILE_MEDIA_TYPE => {
                        attachment.mime_type =
                            Some(element::text(&reader.data(&child, TEXT_LIMIT)?));
                    }
                    ids::FILE_DESCRIPTION => {
                        attachment.description =
                            Some(element::text(&reader.data(&child, TEXT_LIMIT)?));
                    }
                    _ => {}
                }
            }
            if attachment
                .mime_type
                .as_deref()
                .is_some_and(|mime| mime.starts_with("image/"))
            {
                let wanted = if attachment.data_size <= IMAGE_LIMIT {
                    attachment.data_size
                } else {
                    IMAGE_HEAD_LIMIT
                };
                attachment.image_data = reader.read_at(attachment.data_start, wanted)?;
            }
            found.push(attachment);
        }
        Ok(found)
    }
}
