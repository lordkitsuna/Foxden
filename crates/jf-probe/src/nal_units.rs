//! Splitting codec data into NAL units: Annex B start codes or length
//! prefixes (`ff_h2645_packet_split`).

/// NAL units between Annex B start codes (`00 00 01`).
#[must_use]
pub fn annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 <= data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            starts.push(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(position, &start)| {
            let mut end = starts.get(position + 1).map_or(data.len(), |next| next - 3);
            // A four-byte start code's leading zero, and trailing zeros.
            while end > start && data[end - 1] == 0 {
                end -= 1;
            }
            &data[start..end]
        })
        .filter(|unit| !unit.is_empty())
        .collect()
}

/// NAL units each preceded by a big-endian length of `prefix` bytes; a
/// unit running past the end stops the split.
#[must_use]
pub fn length_prefixed(data: &[u8], prefix: usize) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut at = 0;
    while prefix > 0 && at + prefix <= data.len() {
        let length = data[at..at + prefix]
            .iter()
            .fold(0_usize, |length, byte| (length << 8) | usize::from(*byte));
        at += prefix;
        let Some(unit) = data.get(at..at + length) else {
            break;
        };
        units.push(unit);
        at += length;
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_codes_and_length_prefixes() {
        assert_eq!(
            annex_b(&[0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 0]),
            [&[0x40, 1][..], &[0x42]]
        );
        assert_eq!(
            length_prefixed(&[0, 2, 0x40, 1, 0, 9, 0x42], 2),
            [&[0x40, 1][..]],
            "a unit past the end stops the split"
        );
    }
}
