//! `ByteCursor`: big-endian reads from a byte slice that fail instead of
//! panicking on truncated input.

use thiserror::Error;

/// The data ended before a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("truncated: needed {needed} bytes at offset {offset}")]
pub struct Truncated {
    pub offset: usize,
    pub needed: usize,
}

/// A read position in a byte slice.
#[derive(Debug, Clone)]
pub struct ByteCursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> ByteCursor<'a> {
    #[must_use]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    #[must_use]
    pub fn position(&self) -> usize {
        self.position
    }

    #[must_use]
    pub fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    /// The next `length` bytes.
    ///
    /// # Errors
    /// Fewer remain.
    pub fn take(&mut self, length: usize) -> Result<&'a [u8], Truncated> {
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or(Truncated {
                offset: self.position,
                needed: length,
            })?;
        let bytes = &self.data[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    /// Everything left.
    pub fn rest(&mut self) -> &'a [u8] {
        let bytes = &self.data[self.position..];
        self.position = self.data.len();
        bytes
    }

    /// Skips `length` bytes.
    ///
    /// # Errors
    /// Fewer remain.
    pub fn skip(&mut self, length: usize) -> Result<(), Truncated> {
        self.take(length).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Truncated> {
        let mut array = [0_u8; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    /// # Errors
    /// Truncated input.
    pub fn u8(&mut self) -> Result<u8, Truncated> {
        Ok(self.array::<1>()?[0])
    }

    /// # Errors
    /// Truncated input.
    pub fn u16(&mut self) -> Result<u16, Truncated> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    /// # Errors
    /// Truncated input.
    pub fn u24(&mut self) -> Result<u32, Truncated> {
        let [high, middle, low] = self.array()?;
        Ok(u32::from_be_bytes([0, high, middle, low]))
    }

    /// # Errors
    /// Truncated input.
    pub fn u32(&mut self) -> Result<u32, Truncated> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    /// # Errors
    /// Truncated input.
    pub fn i32(&mut self) -> Result<i32, Truncated> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    /// # Errors
    /// Truncated input.
    pub fn u64(&mut self) -> Result<u64, Truncated> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    /// # Errors
    /// Truncated input.
    pub fn i64(&mut self) -> Result<i64, Truncated> {
        Ok(i64::from_be_bytes(self.array()?))
    }

    /// A four-character code.
    ///
    /// # Errors
    /// Truncated input.
    pub fn fourcc(&mut self) -> Result<[u8; 4], Truncated> {
        self.array()
    }
}

/// Up to `length` bytes at `position` of a seekable reader (fewer at the
/// end of the file).
///
/// # Errors
/// Seeking or reading fails.
pub fn read_at<R: std::io::Read + std::io::Seek>(
    reader: &mut R,
    position: u64,
    length: u64,
) -> Result<Vec<u8>, crate::ProbeError> {
    use std::io::Read;
    reader.seek(std::io::SeekFrom::Start(position))?;
    let mut buffer = Vec::new();
    reader.take(length).read_to_end(&mut buffer)?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_reports_truncation() {
        let mut cursor = ByteCursor::new(&[0, 1, 0, 0, 0, 2, 0xFF]);
        assert_eq!(cursor.u16(), Ok(1));
        assert_eq!(cursor.u32(), Ok(2));
        assert_eq!(cursor.remaining(), 1);
        assert_eq!(
            cursor.u16(),
            Err(Truncated {
                offset: 6,
                needed: 2
            })
        );
        assert_eq!(cursor.u8(), Ok(0xFF), "a failed read consumes nothing");
    }
}
