//! AV1 OBUs (open bitstream units) one after another (AV1 specification
//! 5.3): the low overhead format, and MP4 and Matroska samples.

/// One OBU of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Obu<'data> {
    /// `obu_type`.
    pub kind: u8,
    /// The whole unit: header, size field and payload.
    pub whole: &'data [u8],
    /// The payload alone.
    pub payload: &'data [u8],
}

/// The OBUs of `data` in order, each with a size field or running to
/// the end; `None` if one is truncated or its size cannot be read.
#[must_use]
pub fn split(data: &[u8]) -> Option<Vec<Obu<'_>>> {
    let mut units = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let header = data[at];
        let mut start = at + 1 + usize::from((header >> 2) & 1);
        let size = if header & 2 != 0 {
            let (size, length) = leb128(data.get(start..)?)?;
            start += length;
            size
        } else {
            data.len().checked_sub(start)?
        };
        let end = start.checked_add(size)?;
        units.push(Obu {
            kind: (header >> 3) & 0xF,
            whole: data.get(at..end)?,
            payload: data.get(start..end)?,
        });
        at = end;
    }
    Some(units)
}

/// A `leb128()` value and the bytes it took (at most eight).
fn leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0_u64;
    for (index, byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (index * 7);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, index + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leb128_sizes() {
        assert_eq!(leb128(&[0x05]), Some((5, 1)));
        assert_eq!(leb128(&[0x80, 0x01]), Some((128, 2)));
        assert_eq!(leb128(&[0x80]), None);
    }

    #[test]
    fn units_split_by_their_sizes() {
        // A temporal delimiter, a sequence header (shortened), a frame
        // with a two-byte size, then a padding OBU without a size field.
        let mut data = vec![0x12, 0x00, 0x0A, 0x03, 1, 2, 3, 0x32, 0x81, 0x01];
        data.extend_from_slice(&[0xAB; 129]);
        data.extend_from_slice(&[0x78, 9, 9]);
        let units = split(&data).expect("whole units");
        let kinds: Vec<u8> = units.iter().map(|unit| unit.kind).collect();
        assert_eq!(kinds, [2, 1, 6, 15]);
        assert_eq!(units[1].whole, [0x0A, 0x03, 1, 2, 3]);
        assert_eq!(units[1].payload, [1, 2, 3]);
        assert_eq!(units[2].payload.len(), 129);
        assert_eq!(units[3].payload, [9, 9]);
        assert_eq!(split(&data[..20]), None, "the frame is cut");
    }
}
