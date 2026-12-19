//! `SegmentLayout`: where the segment's top-level elements are. Read in
//! order up to the first cluster, then through the seek heads for the ones
//! stored later (ffmpeg's `matroska_execute_seekhead`).

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::ebml_reader::ElementHeader;
use crate::matroska::ebml_reader::MATROSKA;
use crate::matroska::element;
use crate::matroska::ids;

/// The largest seek head read.
const SEEK_HEAD_LIMIT: u64 = 1024 * 1024;
/// The top-level elements kept: the ones the probe reads.
const WANTED: [u32; 7] = [
    ids::SEEK_HEAD,
    ids::INFO,
    ids::TRACKS,
    ids::CHAPTERS,
    ids::TAGS,
    ids::ATTACHMENTS,
    ids::CUES,
];
/// The most elements kept (ffmpeg's `level1_elems`, "too many level1
/// elements or circular seekheads"): a file of millions of small
/// elements, or of seek heads naming more seek heads, stays cheap.
const MAX_ELEMENTS: usize = 64;

/// The segment's top-level elements that the probe reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegmentLayout {
    /// `DocType` from the EBML header ("matroska" or "webm").
    pub doc_type: String,
    pub segment_start: u64,
    pub segment_end: u64,
    /// Each wanted element's headers in file order, first occurrence per
    /// position, at most [`MAX_ELEMENTS`].
    pub elements: Vec<ElementHeader>,
    pub first_cluster: Option<u64>,
}

impl SegmentLayout {
    /// The first element with `id`.
    #[must_use]
    pub fn first(&self, id: u32) -> Option<&ElementHeader> {
        self.elements.iter().find(|header| header.id == id)
    }

    /// Every element with `id`.
    pub fn all(&self, id: u32) -> impl Iterator<Item = &ElementHeader> {
        self.elements.iter().filter(move |header| header.id == id)
    }

    /// Reads the layout of the first segment.
    ///
    /// # Errors
    /// The EBML header or segment is missing or invalid.
    pub fn read<R: Read + Seek>(reader: &mut EbmlReader<'_, R>) -> Result<Self, ProbeError> {
        let file_size = reader.file_size();
        let ebml = reader
            .header_at(0, file_size)?
            .filter(|header| header.id == ids::EBML)
            .ok_or_else(|| ProbeError::invalid(MATROSKA, "no EBML header"))?;
        let ebml_data = reader.data(&ebml, 4096)?;
        let doc_type = element::child(&element::elements(&ebml_data)?, 0x4282)
            .map(element::text)
            .unwrap_or_default();
        let mut position = ebml.end(file_size);
        let segment = loop {
            let header = reader
                .header_at(position, file_size)?
                .ok_or_else(|| ProbeError::invalid(MATROSKA, "no segment"))?;
            if header.id == ids::SEGMENT {
                break header;
            }
            position = header.end(file_size);
        };
        let mut layout = Self {
            doc_type,
            segment_start: segment.data_start,
            segment_end: segment.end(file_size),
            ..Self::default()
        };
        layout.walk(reader)?;
        layout.follow_seek_heads(reader)?;
        layout.elements.sort_by_key(|header| header.position);
        Ok(layout)
    }

    /// Top-level elements in order, up to the first cluster.
    fn walk<R: Read + Seek>(&mut self, reader: &mut EbmlReader<'_, R>) -> Result<(), ProbeError> {
        let mut position = self.segment_start;
        while let Some(header) = reader.header_at(position, self.segment_end)? {
            if header.id == ids::CLUSTER {
                self.first_cluster = Some(header.position);
                break;
            }
            self.add(header);
            let Some(size) = header.size else { break };
            position = header.data_start.saturating_add(size);
        }
        Ok(())
    }

    /// Elements listed in seek heads (seek heads may list more seek heads).
    fn follow_seek_heads<R: Read + Seek>(
        &mut self,
        reader: &mut EbmlReader<'_, R>,
    ) -> Result<(), ProbeError> {
        let mut index = 0;
        loop {
            let Some(seek_head) = self.all(ids::SEEK_HEAD).nth(index).copied() else {
                break;
            };
            index += 1;
            let Ok(data) = reader.data(&seek_head, SEEK_HEAD_LIMIT) else {
                continue;
            };
            for seek in element::elements(&data)?
                .iter()
                .filter(|found| found.id == ids::SEEK)
            {
                let entry = element::elements(seek.data)?;
                let (Some(id), Some(offset)) = (
                    element::child(&entry, ids::SEEK_ID).map(element::unsigned),
                    element::child(&entry, ids::SEEK_POSITION).map(element::unsigned),
                ) else {
                    continue;
                };
                let Ok(id) = u32::try_from(id) else { continue };
                if !WANTED.contains(&id) {
                    continue;
                }
                let position = self.segment_start.saturating_add(offset);
                // A broken seek entry is skipped, as ffmpeg does.
                if let Ok(Some(header)) = reader.header_at(position, self.segment_end)
                    && header.id == id
                {
                    self.add(header);
                }
            }
        }
        Ok(())
    }

    fn add(&mut self, header: ElementHeader) {
        if !WANTED.contains(&header.id) || self.elements.len() >= MAX_ELEMENTS {
            return;
        }
        if !self
            .elements
            .iter()
            .any(|known| known.position == header.position)
        {
            self.elements.push(header);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn many_elements_keep_only_the_wanted_few() {
        let mut file = vec![0x1A, 0x45, 0xDF, 0xA3, 0x80];
        // A segment of unknown size.
        file.extend_from_slice(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF]);
        file.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        for _ in 0..100 {
            file.extend_from_slice(&[0x12, 0x54, 0xC3, 0x67, 0x80]);
        }
        for _ in 0..200_000 {
            file.extend_from_slice(&[0xEC, 0x80]);
        }
        file.extend_from_slice(&[0x1F, 0x43, 0xB6, 0x75, 0x80]);
        let size = u64::try_from(file.len()).expect("small");
        let mut cursor = Cursor::new(file);
        let mut reader = EbmlReader::new(&mut cursor, size);
        let layout = SegmentLayout::read(&mut reader).expect("a layout");
        assert_eq!(layout.elements.len(), MAX_ELEMENTS);
        assert!(layout.elements.iter().all(|header| header.id == ids::TAGS));
        assert!(layout.first_cluster.is_some(), "walked past the voids");
    }
}
