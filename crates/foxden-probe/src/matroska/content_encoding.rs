//! `ContentEncoding`: how a track's frames are stored
//! (`ContentEncodings`), and undoing it for a frame
//! (`matroska_decode_buffer`).

use std::io::Read;

use crate::ProbeError;
use crate::matroska::ebml_reader::MATROSKA;
use crate::matroska::element;
use crate::matroska::element::Element;
use crate::matroska::ids;

/// The most bytes inflated from zlib, or added by header stripping, for
/// one block, all its laced frames together (a block may lace 256 frames;
/// a zlib frame of a few bytes may inflate to gigabytes, and a stripped
/// header may be as long as the track header, added to every frame).
pub const INFLATED_LIMIT: u64 = 64 * 1024 * 1024;

/// A track's frame encoding.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ContentEncoding {
    /// Frames are stored as they are.
    #[default]
    Plain,
    /// The bytes every frame starts with are left out ("header
    /// stripping").
    HeaderStripping { prefix: Vec<u8> },
    /// Frames are zlib streams.
    Zlib,
    /// Encryption, another compression, several encodings, or encodings
    /// that cover only the codec private data are not read.
    Unsupported,
}

impl ContentEncoding {
    /// The encoding a `TrackEntry`'s children declare.
    ///
    /// # Errors
    /// An encoding element is invalid.
    pub fn of_track(children: &[Element<'_>]) -> Result<Self, ProbeError> {
        let Some(encodings) = element::last(children, ids::CONTENT_ENCODINGS) else {
            return Ok(Self::Plain);
        };
        let entries = element::elements(encodings)?;
        let mut found = Vec::new();
        for entry in entries
            .iter()
            .filter(|entry| entry.id == ids::CONTENT_ENCODING)
        {
            found.push(element::elements(entry.data)?);
        }
        let [encoding] = found.as_slice() else {
            return Ok(if found.is_empty() {
                Self::Plain
            } else {
                Self::Unsupported
            });
        };
        let scope =
            element::last(encoding, ids::CONTENT_ENCODING_SCOPE).map_or(1, element::unsigned);
        let kind = element::last(encoding, ids::CONTENT_ENCODING_TYPE).map_or(0, element::unsigned);
        let Some(compression) = element::last(encoding, ids::CONTENT_COMPRESSION) else {
            return Ok(Self::Unsupported);
        };
        if scope & 1 == 0 || kind != 0 {
            return Ok(Self::Unsupported);
        }
        let compression = element::elements(compression)?;
        let algorithm =
            element::last(&compression, ids::CONTENT_COMP_ALGO).map_or(0, element::unsigned);
        Ok(match algorithm {
            0 => Self::Zlib,
            3 => Self::HeaderStripping {
                prefix: element::last(&compression, ids::CONTENT_COMP_SETTINGS)
                    .unwrap_or_default()
                    .to_vec(),
            },
            _ => Self::Unsupported,
        })
    }

    /// The frame as the codec sees it, inflating or adding no more than
    /// `budget` bytes (what is left of [`INFLATED_LIMIT`] for the block),
    /// which it takes from.
    ///
    /// # Errors
    /// The encoding is unsupported, the zlib stream is invalid, or the
    /// frame grows past the budget.
    pub fn decode(&self, frame: Vec<u8>, budget: &mut u64) -> Result<Vec<u8>, ProbeError> {
        match self {
            Self::Plain => Ok(frame),
            Self::HeaderStripping { prefix } => {
                let added = u64::try_from(prefix.len()).unwrap_or(u64::MAX);
                *budget = budget.checked_sub(added).ok_or_else(|| {
                    ProbeError::invalid(MATROSKA, "stripped headers past 64 MiB in one block")
                })?;
                let mut decoded = Vec::with_capacity(prefix.len() + frame.len());
                decoded.extend_from_slice(prefix);
                decoded.extend_from_slice(&frame);
                Ok(decoded)
            }
            Self::Zlib => {
                let mut decoded = Vec::new();
                // One byte past the budget tells a stream that fits from
                // one that does not.
                flate2::read::ZlibDecoder::new(frame.as_slice())
                    .take(budget.saturating_add(1))
                    .read_to_end(&mut decoded)
                    .map_err(|error| {
                        ProbeError::invalid(MATROSKA, format!("zlib frame: {error}"))
                    })?;
                let inflated = u64::try_from(decoded.len()).unwrap_or(u64::MAX);
                *budget = budget.checked_sub(inflated).ok_or_else(|| {
                    ProbeError::invalid(MATROSKA, "zlib frames inflate past 64 MiB in one block")
                })?;
                Ok(decoded)
            }
            Self::Unsupported => Err(ProbeError::invalid(
                MATROSKA,
                "unsupported content encoding",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ContentEncoding;
    use super::INFLATED_LIMIT;
    use crate::matroska::element;

    #[test]
    fn header_stripping_and_unknown_encodings() {
        // ContentEncodings > ContentEncoding > ContentCompression
        // (algorithm 3, settings "Hel").
        let compression = [
            0x50, 0x34, 0x8A, 0x42, 0x54, 0x81, 0x03, 0x42, 0x55, 0x83, b'H', b'e', b'l',
        ];
        let mut encoding = vec![0x62, 0x40, 0x80 | 13];
        encoding.extend_from_slice(&compression);
        let mut encodings = vec![0x6D, 0x80, 0x80 | 16];
        encodings.extend_from_slice(&encoding);
        let children = element::elements(&encodings).expect("elements");
        let found = ContentEncoding::of_track(&children).expect("encoding");
        assert_eq!(
            found,
            ContentEncoding::HeaderStripping {
                prefix: b"Hel".to_vec()
            }
        );
        let mut budget = INFLATED_LIMIT;
        assert_eq!(
            found.decode(b"lo".to_vec(), &mut budget).expect("decoded"),
            b"Hello"
        );
        assert_eq!(
            ContentEncoding::of_track(&[]).expect("none"),
            ContentEncoding::Plain
        );
        assert!(
            ContentEncoding::Unsupported
                .decode(Vec::new(), &mut budget)
                .is_err(),
            "never guessed"
        );
    }

    #[test]
    fn zlib_frames_share_the_blocks_budget() {
        use std::io::Write;

        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&[0; 1 << 20]).expect("compresses");
        let frame = encoder.finish().expect("compressed");
        let mut budget = 3 << 20;
        for _ in 0..3 {
            let decoded = ContentEncoding::Zlib
                .decode(frame.clone(), &mut budget)
                .expect("within the budget");
            assert_eq!(decoded.len(), 1 << 20);
        }
        assert_eq!(budget, 0);
        assert!(
            ContentEncoding::Zlib.decode(frame, &mut budget).is_err(),
            "past the budget"
        );
    }

    #[test]
    fn stripped_headers_share_the_blocks_budget() {
        let stripping = ContentEncoding::HeaderStripping {
            prefix: vec![0; 1 << 20],
        };
        let mut budget = 3 << 20;
        for _ in 0..3 {
            let decoded = stripping
                .decode(vec![1], &mut budget)
                .expect("within the budget");
            assert_eq!(decoded.len(), (1 << 20) + 1);
        }
        assert!(
            stripping.decode(vec![1], &mut budget).is_err(),
            "a 256-frame lace of a long prefix is refused"
        );
    }
}
