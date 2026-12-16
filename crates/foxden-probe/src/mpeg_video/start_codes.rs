//! `start_codes`: the units of an MPEG-1/2/4 video elementary stream, each
//! after a `00 00 01` start code (`avpriv_find_start_code`).

/// Each start code's value and the bytes up to the next start code.
#[must_use]
pub fn units(data: &[u8]) -> Vec<(u8, &[u8])> {
    let mut starts = Vec::new();
    let mut index = 0;
    while index + 3 < data.len() {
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
            let end = starts.get(position + 1).map_or(data.len(), |next| next - 3);
            (data[start], &data[start + 1..end.max(start + 1)])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_between_start_codes() {
        let data = [0, 0, 1, 0xB3, 1, 2, 0, 0, 1, 0xB5, 3];
        assert_eq!(units(&data), [(0xB3, &[1, 2][..]), (0xB5, &[3][..])]);
    }
}
