//! `EbmlReader`: element headers read from a seekable file, so large
//! elements (clusters, attachment data) are skipped, not read.

use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use crate::ProbeError;
use crate::matroska::element;

/// The container name in errors.
pub const MATROSKA: &str = "Matroska";

/// An element's place in the file. `size` is `None` for unknown-size
/// elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementHeader {
    pub id: u32,
    pub position: u64,
    pub data_start: u64,
    pub size: Option<u64>,
}

impl ElementHeader {
    /// Where the element's data ends: its size, or `limit` when unknown or
    /// past it.
    #[must_use]
    pub fn end(&self, limit: u64) -> u64 {
        self.size.map_or(limit, |size| {
            self.data_start.saturating_add(size).min(limit)
        })
    }
}

/// Reads element headers and data from `reader` (of `file_size` bytes).
pub struct EbmlReader<'reader, R> {
    reader: &'reader mut R,
    file_size: u64,
}

impl<'reader, R: Read + Seek> EbmlReader<'reader, R> {
    pub fn new(reader: &'reader mut R, file_size: u64) -> Self {
        Self { reader, file_size }
    }

    #[must_use]
    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    /// The element header at `position`, or `None` when there is no room
    /// for one before `limit`.
    ///
    /// # Errors
    /// Reading fails, or the id or size is invalid.
    pub fn header_at(
        &mut self,
        position: u64,
        limit: u64,
    ) -> Result<Option<ElementHeader>, ProbeError> {
        let available = limit.min(self.file_size).saturating_sub(position).min(12);
        if available < 2 {
            return Ok(None);
        }
        let bytes = self.read_at(position, available)?;
        let (id, id_length) = element::element_id(&bytes)
            .ok_or_else(|| ProbeError::invalid(MATROSKA, "bad element id"))?;
        let (size, size_length) = element::element_size(&bytes[id_length..])
            .ok_or_else(|| ProbeError::invalid(MATROSKA, "bad element size"))?;
        Ok(Some(ElementHeader {
            id,
            position,
            data_start: position + (id_length + size_length) as u64,
            size,
        }))
    }

    /// The element's data, refused above `max` bytes.
    ///
    /// # Errors
    /// Reading fails, or the element is unknown-size or too large.
    pub fn data(&mut self, header: &ElementHeader, max: u64) -> Result<Vec<u8>, ProbeError> {
        let Some(size) = header.size else {
            return Err(ProbeError::invalid(MATROSKA, "unknown-size element"));
        };
        if size > max {
            return Err(ProbeError::invalid(
                MATROSKA,
                format!("element {:#x} too large", header.id),
            ));
        }
        let length = size.min(self.file_size.saturating_sub(header.data_start));
        self.read_at(header.data_start, length)
    }

    /// Up to `length` bytes at `position` (fewer at the end of the file).
    ///
    /// # Errors
    /// Reading fails.
    pub fn read_at(&mut self, position: u64, length: u64) -> Result<Vec<u8>, ProbeError> {
        let length = length.min(self.file_size.saturating_sub(position));
        let mut buffer = vec![0_u8; usize::try_from(length).unwrap_or(0)];
        self.reader.seek(SeekFrom::Start(position))?;
        self.reader.read_exact(&mut buffer)?;
        Ok(buffer)
    }

    /// The headers of the children of `parent`, without their data. A child
    /// of unknown size is the last one listed.
    ///
    /// # Errors
    /// Reading fails or a header is invalid.
    pub fn children(&mut self, parent: &ElementHeader) -> Result<Vec<ElementHeader>, ProbeError> {
        let end = parent.end(self.file_size);
        let mut position = parent.data_start;
        let mut found = Vec::new();
        while let Some(header) = self.header_at(position, end)? {
            found.push(header);
            match header.size {
                Some(size) => position = header.data_start.saturating_add(size),
                None => break,
            }
        }
        Ok(found)
    }
}
