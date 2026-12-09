//! The framing of one OBU in the low overhead bitstream format (5.3),
//! read before cros-codecs' parser sees it: the parser panics on a
//! reserved bit, a missing size field or a size past the data's end.

use std::borrow::Cow;

use crate::decode_error::DecodeError;

/// `obu_forbidden_bit`.
const FORBIDDEN_BIT: u8 = 0x80;
/// `obu_extension_flag`.
const EXTENSION_FLAG: u8 = 0x04;
/// `obu_has_size_field`.
const HAS_SIZE_FIELD: u8 = 0x02;
/// `obu_reserved_1bit`.
const RESERVED_BIT: u8 = 0x01;
/// The most bytes a `leb128()` value takes (4.10.5).
const MAX_LEB128_BYTES: usize = 8;

/// Where the parts of one OBU are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObuFraming {
    /// `obu_type`.
    pub(crate) kind: u8,
    /// The header's length, its extension included.
    header_length: usize,
    /// Whether `obu_size` is there. AV1 in ISOBMFF lets the last OBU of
    /// a sample leave it out; it then runs to the sample's end.
    has_size_field: bool,
    /// Where the payload starts.
    pub(crate) payload_start: usize,
    /// The whole OBU's length.
    pub(crate) length: usize,
}

impl ObuFraming {
    /// Reads the framing of the OBU `data` starts with.
    pub(crate) fn read(data: &[u8]) -> Result<Self, DecodeError> {
        let first = *data
            .first()
            .ok_or_else(|| DecodeError::InvalidStream("an empty OBU".to_owned()))?;
        if first & (FORBIDDEN_BIT | RESERVED_BIT) != 0 {
            return Err(DecodeError::InvalidStream(format!(
                "OBU header {first:#04x} sets a zero bit"
            )));
        }
        let kind = (first >> 3) & 0x0F;
        let header_length = if first & EXTENSION_FLAG == 0 { 1 } else { 2 };
        if data.len() < header_length {
            return Err(DecodeError::InvalidStream(
                "a truncated OBU header".to_owned(),
            ));
        }
        let has_size_field = first & HAS_SIZE_FIELD != 0;
        if !has_size_field {
            return Ok(Self {
                kind,
                header_length,
                has_size_field,
                payload_start: header_length,
                length: data.len(),
            });
        }
        let mut size: u64 = 0;
        let mut size_length = 0;
        loop {
            let byte = *data
                .get(header_length + size_length)
                .ok_or_else(|| DecodeError::InvalidStream("a truncated OBU size".to_owned()))?;
            size |= u64::from(byte & 0x7F) << (7 * size_length);
            size_length += 1;
            if byte & 0x80 == 0 {
                break;
            }
            if size_length == MAX_LEB128_BYTES {
                return Err(DecodeError::InvalidStream(
                    "an OBU size over 8 bytes".to_owned(),
                ));
            }
        }
        let payload_start = header_length + size_length;
        let length = usize::try_from(size)
            .ok()
            .and_then(|size| size.checked_add(payload_start))
            .filter(|length| *length <= data.len())
            .ok_or_else(|| {
                DecodeError::InvalidStream(format!("an OBU of {size} bytes past the data's end"))
            })?;
        Ok(Self {
            kind,
            header_length,
            has_size_field,
            payload_start,
            length,
        })
    }

    /// The OBU from `data` (the bytes it was read from) with its size
    /// field, written in if it had none.
    pub(crate) fn with_size_field<'data>(&self, data: &'data [u8]) -> Cow<'data, [u8]> {
        let obu = &data[..self.length];
        if self.has_size_field {
            return Cow::Borrowed(obu);
        }
        let payload = &obu[self.header_length..];
        let mut written = Vec::with_capacity(obu.len() + MAX_LEB128_BYTES);
        written.push(obu[0] | HAS_SIZE_FIELD);
        written.extend_from_slice(&obu[1..self.header_length]);
        let mut size = payload.len();
        loop {
            let low = u8::try_from(size & 0x7F).expect("seven bits fit in a byte");
            size >>= 7;
            if size == 0 {
                written.push(low);
                break;
            }
            written.push(low | 0x80);
        }
        written.extend_from_slice(payload);
        Cow::Owned(written)
    }
}

#[cfg(test)]
mod tests {
    use super::ObuFraming;

    #[test]
    fn sized_obus_are_measured() {
        // A temporal delimiter, then a padding OBU with an extension and
        // a two byte size (130).
        let mut data = vec![0x12, 0x00, 0x7E, 0x00, 0x82, 0x01];
        data.extend_from_slice(&[0; 130]);
        let delimiter = ObuFraming::read(&data).expect("an OBU");
        assert_eq!((delimiter.kind, delimiter.length), (2, 2));
        let padding = ObuFraming::read(&data[2..]).expect("an OBU");
        assert_eq!(
            (padding.kind, padding.payload_start, padding.length),
            (15, 4, 134)
        );
    }

    #[test]
    fn bad_framing_is_an_error() {
        assert!(
            ObuFraming::read(&[0x13, 0x00]).is_err(),
            "a set reserved bit"
        );
        assert!(ObuFraming::read(&[0x92, 0x00]).is_err(), "forbidden bit");
        assert!(
            ObuFraming::read(&[0x32, 0x05, 0, 0]).is_err(),
            "past the end"
        );
        assert!(ObuFraming::read(&[0x32, 0x80]).is_err(), "truncated size");
    }

    #[test]
    fn a_missing_size_field_is_written_in() {
        let data = [0x30, 1, 2, 3];
        let framing = ObuFraming::read(&data).expect("an OBU");
        assert_eq!(framing.length, 4);
        assert_eq!(framing.with_size_field(&data).as_ref(), [0x32, 3, 1, 2, 3]);
    }
}
