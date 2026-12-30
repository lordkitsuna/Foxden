//! `TextReader`: libavformat's text subtitle reader (`FFTextReader`,
//! `ff_subtitles_read_line`, `ff_subtitles_read_text_chunk` in
//! `subtitles.c`) over a file decoded as its demuxers and decoder see it:
//! a UTF-16 or UTF-8 byte order mark first, then the `charenc` character
//! set, else UTF-8.

use encoding_rs::Encoding;

/// A decoded text file and how far it was read.
#[derive(Debug, Clone)]
pub struct TextReader<'a> {
    text: &'a str,
    at: usize,
}

/// `bytes` as text: UTF-16 by its byte order mark, `charset` (a sidecar's
/// `charenc`) when given, else UTF-8 (invalid sequences replaced).
#[must_use]
pub fn decode(bytes: &[u8], charset: Option<&str>) -> String {
    if let Some((encoding, length)) = Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[length..]);
        return text.into_owned();
    }
    let encoding = charset
        .and_then(|label| Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    text.into_owned()
}

impl<'a> TextReader<'a> {
    /// A reader at the start of `text`.
    pub fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    /// Whether all of the text has been read.
    pub fn is_at_end(&self) -> bool {
        self.at >= self.text.len()
    }

    /// Bytes read so far (`ff_text_pos`).
    pub fn position(&self) -> usize {
        self.at
    }

    /// `ff_subtitles_read_line`: up to the next `\r` or `\n`, then any
    /// `\r`s and one `\n` skipped; `None` (and the reader at the end)
    /// when a NUL comes first, which libavformat reports as invalid data
    /// and its demuxers stop at.
    pub fn read_line(&mut self) -> Option<&'a str> {
        let rest = &self.text[self.at..];
        let length = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let line = &rest[..length];
        if line.contains('\0') {
            self.at = self.text.len();
            return None;
        }
        self.at += length;
        while self.text[self.at..].starts_with('\r') {
            self.at += 1;
        }
        if self.text[self.at..].starts_with('\n') {
            self.at += 1;
        }
        Some(line)
    }

    /// `ff_subtitles_read_text_chunk`: lines up to an empty line (a
    /// second line break counted, where each `\n` and each break after a
    /// `\r` counts, or four line break characters) or a NUL (read, so the
    /// next chunk starts after it), leading line breaks skipped and
    /// trailing ones left out; inner ones kept as they are.
    pub fn read_chunk(&mut self) -> String {
        let mut chunk = String::new();
        let mut breaks = String::new();
        let mut newlines = 0;
        let mut last_was_cr = false;
        let mut has_data = false;
        let rest = &self.text[self.at..];
        let mut consumed = rest.len();
        for (index, character) in rest.char_indices() {
            if character == '\0' {
                consumed = index + 1;
                break;
            }
            let is_break = matches!(character, '\r' | '\n');
            if !has_data && is_break {
                continue;
            }
            if is_break {
                // `nb_eol += c == '\n' || last_was_cr`.
                if character == '\n' || last_was_cr {
                    newlines += 1;
                }
                if newlines == 2 {
                    consumed = index + 1;
                    break;
                }
                breaks.push(character);
                if breaks.len() == 4 {
                    consumed = index + 1;
                    break;
                }
                last_was_cr = character == '\r';
                continue;
            }
            if !breaks.is_empty() {
                chunk.push_str(&breaks);
                breaks.clear();
                newlines = 0;
            }
            chunk.push(character);
            has_data = true;
        }
        self.at += consumed;
        chunk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_at_any_line_break() {
        let mut reader = TextReader::new("a\r\nb\rc\r\r\nd\n\ne");
        let mut lines = Vec::new();
        while !reader.is_at_end() {
            lines.push(reader.read_line().expect("no NUL"));
        }
        assert_eq!(
            lines,
            ["a", "b", "c", "d", "", "e"],
            "ffmpeg's line splitting"
        );
        let mut reader = TextReader::new("a\nb\0c\nd\n");
        assert_eq!(reader.read_line(), Some("a"));
        assert_eq!(reader.read_line(), None, "a NUL is invalid data");
        assert!(reader.is_at_end(), "and ends the reading");
    }

    #[test]
    fn chunks_end_as_libavformat_counts_line_breaks() {
        let mut reader = TextReader::new("first\r\n\nsecond\n\r\nthird\r\rfourth\r\r\rfifth");
        assert_eq!(reader.read_chunk(), "first", "a CRLF then an LF line");
        assert_eq!(reader.read_chunk(), "second", "a break after a CR counts");
        assert_eq!(reader.read_chunk(), "third\r\rfourth", "two CRs count once");
        assert_eq!(reader.read_chunk(), "fifth");
        let mut reader = TextReader::new("one\0\n\ntwo");
        assert_eq!(reader.read_chunk(), "one", "a NUL ends a chunk");
        assert_eq!(reader.read_chunk(), "two", "and is read");
    }

    #[test]
    fn chunks_end_at_empty_lines() {
        let mut reader = TextReader::new("\r\n\r\nfirst\r\nsecond\r\n\r\nthird\n\nfourth");
        assert_eq!(
            reader.read_chunk(),
            "first\r\nsecond",
            "leading breaks skipped"
        );
        assert_eq!(reader.read_chunk(), "third", "an empty LF line ends it");
        assert_eq!(reader.read_chunk(), "fourth", "the end of the text ends it");
        assert_eq!(reader.read_chunk(), "", "nothing left");
    }

    #[test]
    fn text_decodes_by_mark_then_character_set() {
        assert_eq!(decode(b"\xFF\xFEa\0", None), "a", "UTF-16LE mark");
        assert_eq!(
            decode(b"\xEF\xBB\xBFa", Some("windows-1252")),
            "a",
            "UTF-8 mark wins"
        );
        assert_eq!(decode(b"\xE9", Some("windows-1252")), "\u{e9}", "charenc");
        assert_eq!(decode(b"\xE9", None), "\u{fffd}", "invalid UTF-8 replaced");
    }
}
