//! `BitReader`: most-significant-bit-first reading with Exp-Golomb codes
//! (`GetBitContext`, `get_ue_golomb`), for codec headers.

/// Reads bits from a byte slice; reads past the end fail.
#[derive(Debug, Clone)]
pub struct BitReader<'data> {
    data: &'data [u8],
    position: usize,
}

impl<'data> BitReader<'data> {
    #[must_use]
    pub fn new(data: &'data [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Bits not yet read.
    #[must_use]
    pub fn left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.position)
    }

    pub fn skip(&mut self, count: usize) -> Option<()> {
        (self.left() >= count).then(|| self.position += count)
    }

    /// Up to 32 bits.
    pub fn read(&mut self, count: usize) -> Option<u32> {
        if count > 32 || self.left() < count {
            return None;
        }
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = self.data[self.position / 8];
            value = (value << 1) | u32::from((byte >> (7 - self.position % 8)) & 1);
            self.position += 1;
        }
        Some(value)
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.read(1).map(|bit| bit == 1)
    }

    /// An unsigned Exp-Golomb code (`ue(v)`), up to 32 leading zeros.
    pub fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let rest = if zeros == 0 { 0 } else { self.read(zeros)? };
        u32::try_from((1_u64 << zeros) - 1 + u64::from(rest)).ok()
    }

    /// A signed Exp-Golomb code (`se(v)`).
    pub fn se(&mut self) -> Option<i32> {
        let code = i64::from(self.ue()?);
        let value = if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        };
        i32::try_from(value).ok()
    }
}

/// A NAL unit's payload without emulation-prevention bytes (`00 00 03`).
#[must_use]
pub fn unescape_nal(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        output.push(byte);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golomb_codes() {
        // 1 | 010 | 011 | 00100 | 00101 → ue 0, 1, 2, 3, 4.
        let data = [0b1010_0110, 0b0100_0010, 0b1000_0000];
        let mut bits = BitReader::new(&data);
        let values: Vec<u32> = (0..5).filter_map(|_| bits.ue()).collect();
        assert_eq!(values, [0, 1, 2, 3, 4]);
        let mut bits = BitReader::new(&data);
        let signed: Vec<i32> = (0..5).filter_map(|_| bits.se()).collect();
        assert_eq!(signed, [0, 1, -1, 2, -2]);
        assert_eq!(unescape_nal(&[0, 0, 3, 1, 0, 0, 3]), [0, 0, 1, 0, 0]);
    }
}
