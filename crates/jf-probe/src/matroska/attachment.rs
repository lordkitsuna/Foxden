//! `Attachment`: an `AttachedFile`, read without its data.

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
    /// The start of an image's data, for its size.
    pub image_head: Vec<u8>,
}

/// Image bytes read for the size (past EXIF and ICC segments).
const IMAGE_HEAD_LIMIT: u64 = 1024 * 1024;

impl Attachment {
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
            let mut data_start = 0;
            for child in reader.children(&file)? {
                match child.id {
                    ids::FILE_DATA => {
                        attachment.data_size = child.size.unwrap_or(0);
                        data_start = child.data_start;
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
                attachment.image_head =
                    reader.read_at(data_start, attachment.data_size.min(IMAGE_HEAD_LIMIT))?;
            }
            found.push(attachment);
        }
        Ok(found)
    }
}
