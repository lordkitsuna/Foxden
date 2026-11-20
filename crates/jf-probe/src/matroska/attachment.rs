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
}

impl Attachment {
    /// The files in an `Attachments` element; their data is skipped.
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
                    ids::FILE_DATA => attachment.data_size = child.size.unwrap_or(0),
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
            found.push(attachment);
        }
        Ok(found)
    }
}
