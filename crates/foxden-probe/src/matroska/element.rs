//! `Element`: an EBML element held in memory, and its value decodings.

use crate::ProbeError;
use crate::matroska::ebml_reader::MATROSKA;

/// The most children [`elements`] lists. Its largest real list is the
/// cue points (one per video keyframe: a million is twelve days at one a
/// second); an empty child is two bytes of data but a 24-byte entry, so a
/// 64 MiB element of them would otherwise take 768 MiB.
pub const MAX_CHILDREN: usize = 1 << 20;

/// An element inside a master element read into memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element<'data> {
    pub id: u32,
    pub data: &'data [u8],
}

/// The children of a master element's data: the first [`MAX_CHILDREN`]. A
/// child of unknown size runs to the end; one that claims more than is
/// left is cut there.
///
/// # Errors
/// An id or size is not a valid EBML number.
pub fn elements(data: &[u8]) -> Result<Vec<Element<'_>>, ProbeError> {
    let mut found = Vec::new();
    let mut rest = data;
    while found.len() < MAX_CHILDREN && !rest.is_empty() {
        let Some((id, id_length)) = element_id(rest) else {
            return Err(ProbeError::invalid(MATROSKA, "bad element id"));
        };
        let Some((size, size_length)) = element_size(&rest[id_length..]) else {
            return Err(ProbeError::invalid(MATROSKA, "bad element size"));
        };
        let body = &rest[id_length + size_length..];
        let length = size.map_or(body.len(), |size| {
            usize::try_from(size).unwrap_or(usize::MAX).min(body.len())
        });
        found.push(Element {
            id,
            data: &body[..length],
        });
        rest = &body[length..];
    }
    Ok(found)
}

/// The first child with `id`.
#[must_use]
pub fn child<'data>(children: &[Element<'data>], id: u32) -> Option<&'data [u8]> {
    children
        .iter()
        .find(|element| element.id == id)
        .map(|element| element.data)
}

/// The last child with `id`: ffmpeg keeps the last value of a repeated
/// non-list element.
#[must_use]
pub fn last<'data>(children: &[Element<'data>], id: u32) -> Option<&'data [u8]> {
    children
        .iter()
        .rev()
        .find(|element| element.id == id)
        .map(|element| element.data)
}

/// An EBML element id (1–4 bytes, marker kept) and its length.
#[must_use]
pub fn element_id(bytes: &[u8]) -> Option<(u32, usize)> {
    let first = *bytes.first()?;
    let length = usize::try_from(first.leading_zeros()).ok()? + 1;
    if length > 4 || bytes.len() < length {
        return None;
    }
    let id = bytes[..length]
        .iter()
        .fold(0_u32, |id, byte| (id << 8) | u32::from(*byte));
    Some((id, length))
}

/// An EBML size (1–8 bytes, marker removed; all ones is unknown) and its
/// length.
#[must_use]
pub fn element_size(bytes: &[u8]) -> Option<(Option<u64>, usize)> {
    let (value, length) = vint(bytes)?;
    let all_ones = (1_u64 << (7 * length)) - 1;
    Some(((value != all_ones).then_some(value), length))
}

/// A variable-length integer with its marker removed (block track numbers,
/// sizes).
#[must_use]
pub fn vint(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let length = usize::try_from(first.leading_zeros()).ok()? + 1;
    if length > 8 || bytes.len() < length {
        return None;
    }
    let marker_cleared = u64::from(first) & (0xFF >> length);
    let value = bytes[1..length].iter().fold(marker_cleared, |value, byte| {
        (value << 8) | u64::from(*byte)
    });
    Some((value, length))
}

/// An unsigned integer element (big-endian, up to 8 bytes; empty is 0).
#[must_use]
pub fn unsigned(data: &[u8]) -> u64 {
    data.iter()
        .take(8)
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

/// A float element (4 or 8 bytes; anything else is 0).
#[must_use]
pub fn float(data: &[u8]) -> f64 {
    match data.len() {
        4 => f64::from(f32::from_be_bytes([data[0], data[1], data[2], data[3]])),
        8 => f64::from_be_bytes([
            data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
        ]),
        _ => 0.0,
    }
}

/// A string element up to its first NUL, as UTF-8.
#[must_use]
pub fn text(data: &[u8]) -> String {
    let end = data
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sizes_and_values() {
        assert_eq!(
            element_id(&[0x1A, 0x45, 0xDF, 0xA3]),
            Some((0x1A45_DFA3, 4))
        );
        assert_eq!(element_id(&[0x00]), None);
        assert_eq!(element_size(&[0x81]), Some((Some(1), 1)));
        assert_eq!(element_size(&[0x40, 0x02]), Some((Some(2), 2)));
        assert_eq!(element_size(&[0xFF]), Some((None, 1)), "unknown size");
        assert_eq!(
            element_size(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]).map(|found| found.0),
            Some(None)
        );
        assert_eq!(unsigned(&[0x0F, 0x42, 0x40]), 1_000_000);
        assert!((float(&2000.0_f64.to_be_bytes()) - 2000.0).abs() < f64::EPSILON);
        assert!((float(&2.5_f32.to_be_bytes()) - 2.5).abs() < f64::EPSILON);
        assert_eq!(text(b"eng\0\0"), "eng");
    }

    #[test]
    fn children_are_cut_at_the_parent_end() {
        let data = [0x86, 0x82, b'V', b'_', 0xB0, 0x88, 1];
        let found = elements(&data).expect("elements");
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0],
            Element {
                id: 0x86,
                data: b"V_"
            }
        );
        assert_eq!(found[1].data, &[1]);
        assert!(elements(&[0x00, 0x81]).is_err());
    }

    #[test]
    fn children_are_listed_to_the_limit() {
        // Two million empty Void elements (id 0xEC).
        let data = [0xEC, 0x80].repeat(2_000_000);
        assert_eq!(elements(&data).expect("elements").len(), MAX_CHILDREN);
    }
}
