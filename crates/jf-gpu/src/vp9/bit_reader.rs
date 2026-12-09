//! `BitReader`: the VP9 header's bit reading (`f(n)`, `s(n)`, 4.4).

use crate::decode_error::DecodeError;

/// Reads bits most significant first from a byte slice; reads past the
/// end fail.
pub(crate) struct BitReader<'data> {
    data: &'data [u8],
    position: usize,
}

impl<'data> BitReader<'data> {
    pub(crate) fn new(data: &'data [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// `f(n)`: up to 16 bits as an unsigned number.
    pub(crate) fn read(&mut self, count: u32) -> Result<u16, DecodeError> {
        let mut value = 0_u16;
        for _ in 0..count {
            value = (value << 1) | u16::from(self.flag()?);
        }
        Ok(value)
    }

    /// `f(n)` of at most 8 bits.
    pub(crate) fn read_byte(&mut self, count: u32) -> Result<u8, DecodeError> {
        debug_assert!(count <= 8, "a byte has 8 bits");
        Ok(u8::try_from(self.read(count)?).unwrap_or(u8::MAX))
    }

    /// `s(n)`: `n` bits of magnitude, then a sign bit.
    pub(crate) fn read_signed(&mut self, count: u32) -> Result<i16, DecodeError> {
        let magnitude = i16::try_from(self.read(count)?).unwrap_or(i16::MAX);
        Ok(if self.flag()? { -magnitude } else { magnitude })
    }

    /// One bit.
    pub(crate) fn flag(&mut self) -> Result<bool, DecodeError> {
        let byte = self.data.get(self.position / 8).ok_or_else(|| {
            DecodeError::InvalidStream("a VP9 frame header runs out of data".to_owned())
        })?;
        let bit = (byte >> (7 - self.position % 8)) & 1;
        self.position += 1;
        Ok(bit == 1)
    }

    /// The bytes read so far, the last one counted when partly read.
    pub(crate) fn bytes_read(&self) -> usize {
        self.position.div_ceil(8)
    }
}

#[cfg(test)]
mod tests {
    use super::BitReader;

    #[test]
    fn bits_are_read_most_significant_first() {
        let mut reader = BitReader::new(&[0b1011_0001, 0b1100_0000]);
        assert_eq!(reader.read(3), Ok(0b101), "f(3)");
        assert_eq!(reader.read_signed(4), Ok(-0b1000), "s(4)");
        assert_eq!(reader.bytes_read(), 1, "eight bits read");
        assert_eq!(reader.read_byte(2), Ok(0b11), "f(2)");
        assert_eq!(reader.bytes_read(), 2, "a partly read byte counts");
        assert!(reader.read(7).is_err(), "past the end");
    }
}
