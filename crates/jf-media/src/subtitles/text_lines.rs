//! `StreamExtensions.ReadAllLines`: a file's text as `StreamReader` reads
//! it (UTF-8 unless a byte order mark says otherwise; invalid bytes become
//! U+FFFD), split at `\r\n`, `\r` and `\n`.

/// The lines of `bytes`.
#[must_use]
pub fn read_all_lines(bytes: &[u8]) -> Vec<String> {
    split_lines(&decode(bytes))
}

/// `bytes` as text: UTF-32 and UTF-16 by their byte order marks, else
/// UTF-8 without its mark.
#[must_use]
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE, 0x00, 0x00]) {
        return utf32(rest, u32::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        return utf32(rest, u32::from_be_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(rest).into_owned()
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        match *pair {
            [first, second] => units.push(unit([first, second])),
            _ => units.push(0xFFFD),
        }
    }
    String::from_utf16_lossy(&units)
}

fn utf32(bytes: &[u8], unit: fn([u8; 4]) -> u32) -> String {
    let mut text = String::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks(4) {
        let value = match *chunk {
            [a, b, c, d] => unit([a, b, c, d]),
            _ => 0xFFFD,
        };
        text.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
    }
    text
}

/// `TextReader.ReadLine` until the end: no line for a final line break.
#[must_use]
pub fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let mut pending = false;
    while let Some(c) = chars.next() {
        match c {
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                lines.push(std::mem::take(&mut current));
                pending = false;
            }
            other => {
                current.push(other);
                pending = true;
            }
        }
    }
    if pending {
        lines.push(current);
    }
    lines
}

#[cfg(test)]
mod tests {

    #[test]
    fn lines_and_marks() {
        assert_eq!(
            super::read_all_lines(b"\xEF\xBB\xBFa\r\nb\rc\n\nd\n"),
            ["a", "b", "c", "", "d"]
        );
        assert_eq!(
            super::read_all_lines(b"\xFF\xFEa\x00\n\x00b\x00"),
            ["a", "b"]
        );
        assert_eq!(super::read_all_lines(b"x\xFFy"), ["x\u{FFFD}y"]);
        assert!(super::read_all_lines(b"").is_empty(), "no lines in nothing");
    }
}
