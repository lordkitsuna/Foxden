//! `ContentEncoding`: how a track's frames are stored
//! (`ContentEncodings`), and undoing it for a frame
//! (`matroska_decode_buffer`).

use std::io::Read;

use crate::ProbeError;
use crate::matroska::ebml_reader::MATROSKA;
use crate::matroska::element;
use crate::matroska::element::Element;
use crate::matroska::ids;

/// The largest frame inflated from zlib.
const INFLATED_LIMIT: u64 = 64 * 1024 * 1024;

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

    /// The frame as the codec sees it.
    ///
    /// # Errors
    /// The encoding is unsupported or the zlib stream is invalid.
    pub fn decode(&self, frame: Vec<u8>) -> Result<Vec<u8>, ProbeError> {
        match self {
            Self::Plain => Ok(frame),
            Self::HeaderStripping { prefix } => {
                let mut decoded = Vec::with_capacity(prefix.len() + frame.len());
                decoded.extend_from_slice(prefix);
                decoded.extend_from_slice(&frame);
                Ok(decoded)
            }
            Self::Zlib => {
                let mut decoded = Vec::new();
                flate2::read::ZlibDecoder::new(frame.as_slice())
                    .take(INFLATED_LIMIT)
                    .read_to_end(&mut decoded)
                    .map_err(|error| {
                        ProbeError::invalid(MATROSKA, format!("zlib frame: {error}"))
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
        assert_eq!(found.decode(b"lo".to_vec()).expect("decoded"), b"Hello");
        assert_eq!(
            ContentEncoding::of_track(&[]).expect("none"),
            ContentEncoding::Plain
        );
        assert!(
            ContentEncoding::Unsupported.decode(Vec::new()).is_err(),
            "never guessed"
        );
    }
}
