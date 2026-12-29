//! `Attachment`: an `AttachedFile`; only images' data is read.

use std::collections::HashSet;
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
/// The most image bytes read from one file, all attachments together.
const IMAGE_BUDGET: u64 = 128 * 1024 * 1024;

/// What reading a file's `Attachments` element has read so far: a file
/// can name the same bytes more than once, and each is read once (the
/// probe reads only the first `Attachments` element, as ffmpeg does).
#[derive(Debug)]
pub struct AttachmentReading {
    seen: HashSet<u64>,
    image_bytes_left: u64,
}

impl Default for AttachmentReading {
    fn default() -> Self {
        Self {
            seen: HashSet::new(),
            image_bytes_left: IMAGE_BUDGET,
        }
    }
}

impl Attachment {
    /// The whole image, when it was read whole.
    #[must_use]
    pub fn complete_image(&self) -> Option<&[u8]> {
        let read = u64::try_from(self.image_data.len()).ok()?;
        (read > 0 && read == self.data_size).then_some(self.image_data.as_slice())
    }

    /// `complete_image`, moved out.
    #[must_use]
    pub fn into_complete_image(self) -> Option<Vec<u8>> {
        self.complete_image().is_some().then_some(self.image_data)
    }

    /// The files in an `Attachments` element not read before in
    /// `reading`; only images' data is read, while the file's image budget
    /// lasts.
    ///
    /// # Errors
    /// Reading fails or an element is invalid.
    pub fn read_all<R: Read + Seek>(
        reader: &mut EbmlReader<'_, R>,
        attachments: &ElementHeader,
        reading: &mut AttachmentReading,
    ) -> Result<Vec<Self>, ProbeError> {
        let mut found = Vec::new();
        // A top-level element: only its own size bounds it.
        for file in reader.children(attachments, u64::MAX)? {
            if file.id != ids::ATTACHED_FILE {
                continue;
            }
            let mut attachment = Self::default();
            for child in reader.children(&file, u64::MAX)? {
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
            // Data at a place already read is the same file named again;
            // files without data (none to share) are each kept.
            if attachment.data_size > 0 && !reading.seen.insert(attachment.data_start) {
                continue;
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
                if wanted <= reading.image_bytes_left {
                    reading.image_bytes_left -= wanted;
                    attachment.image_data = reader.read_at(attachment.data_start, wanted)?;
                }
            }
            found.push(attachment);
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::Attachment;
    use super::AttachmentReading;
    use crate::matroska::ebml_reader::EbmlReader;

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        let size = u64::try_from(payload.len()).expect("small") | (1 << 56);
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    /// An `Attachments` element of one PNG-typed file and one file without
    /// data.
    fn attachments() -> Vec<u8> {
        let picture = [
            element(&[0x46, 0x6E], b"cover.png"),
            element(&[0x46, 0x60], b"image/png"),
            element(&[0x46, 0x5C], &[1, 2, 3, 4]),
        ]
        .concat();
        let empty = element(&[0x46, 0x6E], b"empty.bin");
        let files = [
            element(&[0x61, 0xA7], &picture),
            element(&[0x61, 0xA7], &empty),
        ]
        .concat();
        element(&[0x19, 0x41, 0xA4, 0x69], &files)
    }

    #[test]
    fn files_named_again_are_read_once() {
        let bytes = attachments();
        let size = u64::try_from(bytes.len()).expect("small");
        let mut cursor = Cursor::new(bytes);
        let mut reader = EbmlReader::new(&mut cursor, size);
        let header = reader.header_at(0, size).expect("reads").expect("a header");
        let mut reading = AttachmentReading::default();
        let first = Attachment::read_all(&mut reader, &header, &mut reading).expect("reads");
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].complete_image(), Some([1, 2, 3, 4].as_slice()));
        let again = Attachment::read_all(&mut reader, &header, &mut reading).expect("reads");
        assert_eq!(
            again.len(),
            1,
            "only the file without data, which shares nothing"
        );
        assert_eq!(again[0].file_name.as_deref(), Some("empty.bin"));
    }

    #[test]
    fn images_past_the_budget_are_not_read() {
        let bytes = attachments();
        let size = u64::try_from(bytes.len()).expect("small");
        let mut cursor = Cursor::new(bytes);
        let mut reader = EbmlReader::new(&mut cursor, size);
        let header = reader.header_at(0, size).expect("reads").expect("a header");
        let mut reading = AttachmentReading {
            image_bytes_left: 3,
            ..AttachmentReading::default()
        };
        let found = Attachment::read_all(&mut reader, &header, &mut reading).expect("reads");
        assert!(
            found[0].image_data.is_empty(),
            "four bytes past a budget of three"
        );
    }
}
