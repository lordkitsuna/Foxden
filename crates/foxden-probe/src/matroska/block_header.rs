//! `BlockHeader`: the start of a `SimpleBlock` or `Block`.

use crate::matroska::element;

/// Bytes enough for any block header (an 8-byte track number, the
/// timestamp and the flags).
pub const MAX_LENGTH: u64 = 11;

/// The start of a block: track number, relative timestamp and flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockHeader {
    pub track: u64,
    /// Signed offset from the cluster timestamp.
    pub relative: i16,
    /// Bytes before the frame data.
    pub length: u64,
    /// The flags byte (lacing in bits 1–2).
    pub flags: u8,
    /// The `SimpleBlock` keyframe flag (always unset in a `Block`, where
    /// the absence of `ReferenceBlock` marks a keyframe).
    pub keyframe: bool,
}

impl BlockHeader {
    /// Parses the header at the start of `head`; `None` when it is cut
    /// short or the track number is invalid.
    #[must_use]
    pub fn parse(head: &[u8]) -> Option<Self> {
        let (track, length) = element::vint(head)?;
        let bytes = head.get(length..length + 3)?;
        Some(Self {
            track,
            relative: i16::from_be_bytes([bytes[0], bytes[1]]),
            length: u64::try_from(length + 3).ok()?,
            flags: bytes[2],
            keyframe: bytes[2] & 0x80 != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::BlockHeader;

    #[test]
    fn simple_block_flags() {
        let header = BlockHeader::parse(&[0x81, 0xFF, 0xFE, 0x86]).expect("header");
        assert_eq!(header.track, 1);
        assert_eq!(header.relative, -2);
        assert_eq!(header.length, 4);
        assert!(header.keyframe, "0x80 is the keyframe flag");
        assert_eq!((header.flags >> 1) & 3, 3, "0x06 is EBML lacing");
        assert_eq!(BlockHeader::parse(&[0x81, 0x00]), None);
    }
}
