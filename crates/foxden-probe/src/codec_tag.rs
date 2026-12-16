//! `CodecTag`: a stream's codec tag (fourcc or format number) as ffprobe
//! prints it (`codec_tag_string`, `codec_tag`).

/// A codec tag; the fourcc's first character is the low byte.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodecTag(pub u32);

impl CodecTag {
    /// The tag of a fourcc as stored (`"avc1"`).
    #[must_use]
    pub fn from_fourcc(fourcc: [u8; 4]) -> Self {
        Self(u32::from_le_bytes(fourcc))
    }

    /// `codec_tag_string`.
    #[must_use]
    pub fn text(self) -> String {
        fourcc_text(self.0.to_le_bytes())
    }

    /// `codec_tag` (`0x%04x`).
    #[must_use]
    pub fn hex(self) -> String {
        format!("0x{:04x}", self.0)
    }
}

/// A four-character code as text, non-printable bytes as `[n]`
/// (`av_fourcc2str`: letters, digits, `.`, ` `, `-`, `_` stay).
#[must_use]
pub fn fourcc_text(fourcc: [u8; 4]) -> String {
    let mut text = String::new();
    for byte in fourcc {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b' ' | b'-' | b'_') {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("[{byte}]"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_like_ffprobe() {
        assert_eq!(CodecTag(0).text(), "[0][0][0][0]");
        assert_eq!(CodecTag(0).hex(), "0x0000");
        assert_eq!(CodecTag(0x55).text(), "U[0][0][0]");
        assert_eq!(CodecTag(0x55).hex(), "0x0055");
        assert_eq!(CodecTag::from_fourcc(*b"avc1").hex(), "0x31637661");
        assert_eq!(fourcc_text(*b"ac-3"), "ac-3");
    }
}
