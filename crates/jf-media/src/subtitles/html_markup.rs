//! `to_ass`: ffmpeg's SubRip decoder markup conversion (libavcodec
//! `htmlsubtitles.c`, `ff_htmlmarkup_to_ass`): HTML-like tags as ASS
//! override codes. `<b>`, `<i>`, `<s>`, `<u>` open and close as flags
//! whatever their nesting; `<font>` keeps a stack of size, colour and
//! face, closing back to the outer values; `<br>` is `\N`; other tags
//! that look like tags are dropped. The first `{\anN}` block is kept,
//! other `{\…}` and MicroDVD `{y:…}` blocks are dropped. Line breaks are
//! `\N`, leading spaces of a line dropped, and an empty line ends the
//! event.

use crate::subtitles::html_colors_table;

/// libavcodec's font stack depth.
const STACK_SIZE: usize = 16;

/// The longest tag body `sscanf("%127[^<>]>")` reads.
const MAX_TAG: usize = 127;

/// The longest face name kept (`char face[128]`).
const MAX_FACE: usize = 127;

/// MicroDVD style blocks (`{y:i}`) start with one of these.
const MICRO_DVD_KEYS: &[u8] = b"CcFfoPSsYy";

/// A `<font>` level's settings (0, `None`, empty: not set).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FontTag {
    size: u32,
    color: Option<u32>,
    face: Vec<u8>,
}

/// The conversion's state over one event.
struct Converter {
    out: Vec<u8>,
    stack: Vec<FontTag>,
    /// `{\anN}` blocks seen.
    alignments: usize,
    closing_brace_missing: bool,
}

/// `text` (a SubRip event, lines joined by `\n`) as ASS event text.
#[must_use]
pub fn to_ass(text: &str) -> String {
    let input = text.as_bytes();
    let mut converter = Converter {
        out: Vec::with_capacity(input.len()),
        stack: vec![FontTag::default()],
        alignments: 0,
        closing_brace_missing: false,
    };
    let mut line_start = true;
    let mut at = 0;
    while at < input.len() {
        let byte = input[at];
        match byte {
            b'\r' => {}
            b'\n' => {
                if line_start {
                    break;
                }
                converter.strip_trailing_spaces();
                converter.out.extend_from_slice(b"\\N");
                line_start = true;
            }
            b' ' => {
                if !line_start {
                    converter.out.push(b' ');
                }
            }
            b'{' => at = converter.open_brace(input, at),
            b'<' => at = converter.open_angle(input, at),
            _ => converter.out.push(byte),
        }
        if !matches!(input[at], b' ' | b'\r' | b'\n') {
            line_start = false;
        }
        at += 1;
    }
    while converter.out.ends_with(b"\\N") {
        converter.out.truncate(converter.out.len() - 2);
    }
    converter.strip_trailing_spaces();
    String::from_utf8_lossy(&converter.out).into_owned()
}

impl Converter {
    fn strip_trailing_spaces(&mut self) {
        while self.out.last() == Some(&b' ') {
            self.out.pop();
        }
    }

    /// `handle_open_brace`: where the block ends when it is dropped, else
    /// the `{` is written.
    fn open_brace(&mut self, input: &[u8], at: usize) -> usize {
        let rest = &input[at..];
        if rest.starts_with(b"{\\an")
            && rest.get(4).is_some_and(u8::is_ascii_digit)
            && rest.get(5) == Some(&b'}')
        {
            self.alignments += 1;
        }
        if !self.closing_brace_missing {
            let next = rest.get(1).copied();
            let is_override = self.alignments != 1 && next == Some(b'\\');
            let is_micro_dvd =
                next.is_some_and(|key| MICRO_DVD_KEYS.contains(&key)) && rest.get(2) == Some(&b':');
            if is_override || is_micro_dvd {
                match rest.iter().skip(2).position(|byte| *byte == b'}') {
                    Some(close) => return at + 2 + close,
                    None => self.closing_brace_missing = true,
                }
            }
        }
        self.out.push(b'{');
        at
    }

    /// A `<`: a tag converted or dropped (returns where it ends), or the
    /// `<` written.
    fn open_angle(&mut self, input: &[u8], mut at: usize) -> usize {
        let mut likely_a_tag = true;
        // "<<" are likely guillemets.
        while input.get(at + 1) == Some(&b'<') {
            self.out.push(b'<');
            likely_a_tag = false;
            at += 1;
        }
        let closing = input.get(at + 1) == Some(&b'/');
        if closing {
            likely_a_tag = true;
        }
        let start = at + 1 + usize::from(closing);
        let Some(body) = tag_body(&input[start.min(input.len())..]) else {
            self.out.push(b'<');
            return at;
        };
        let end = start + body.len();
        let mut name = body;
        while name.first() == Some(&b' ') {
            likely_a_tag = false;
            name = &name[1..];
        }
        let (name, parameters) = match name.iter().position(|byte| *byte == b' ') {
            Some(space) => (&name[..space], Some(&name[space + 1..])),
            None => (name, None),
        };
        if !name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'/'))
        {
            likely_a_tag = false;
        }
        if name.eq_ignore_ascii_case(b"font") {
            if closing {
                self.close_font();
            } else {
                self.open_font(parameters);
            }
        } else if let [letter] = name
            && b"bisu".contains(&letter.to_ascii_lowercase())
        {
            let flag = if closing { b'0' } else { b'1' };
            self.out
                .extend_from_slice(&[b'{', b'\\', letter.to_ascii_lowercase(), flag, b'}']);
        } else if name.eq_ignore_ascii_case(b"br") || name.eq_ignore_ascii_case(b"br/") {
            self.out.extend_from_slice(b"\\N");
        } else if !likely_a_tag {
            self.out.push(b'<');
            return at;
        }
        end
    }

    fn close_font(&mut self) {
        if self.stack.len() < 2 {
            return;
        }
        let Some(current) = self.stack.pop() else {
            return;
        };
        let Some(last) = self.stack.last() else {
            return;
        };
        let mut codes = Vec::new();
        if current.size != 0 {
            if last.size == 0 {
                codes.extend_from_slice(b"{\\fs}");
            } else if last.size != current.size {
                codes.extend_from_slice(format!("{{\\fs{}}}", last.size).as_bytes());
            }
        }
        if current.color.is_some() {
            match last.color {
                None => codes.extend_from_slice(b"{\\c}"),
                Some(color) if Some(color) != current.color => {
                    codes.extend_from_slice(format!("{{\\c&H{color:X}&}}").as_bytes());
                }
                Some(_) => {}
            }
        }
        if !current.face.is_empty() {
            if last.face.is_empty() {
                codes.extend_from_slice(b"{\\fn}");
            } else if last.face != current.face {
                codes.extend_from_slice(b"{\\fn");
                codes.extend_from_slice(&last.face);
                codes.push(b'}');
            }
        }
        self.out.extend_from_slice(&codes);
    }

    fn open_font(&mut self, parameters: Option<&[u8]>) {
        if self.stack.len() >= STACK_SIZE {
            return;
        }
        let mut tag = self.stack.last().cloned().unwrap_or_default();
        let mut rest = parameters;
        while let Some(parameter) = rest {
            let mut next_from = 0;
            if let Some(value) = strip_prefix_ignore_case(parameter, b"size=") {
                let value = skip_quote(value);
                if let Some(size) = leading_unsigned(value) {
                    tag.size = size;
                    self.out
                        .extend_from_slice(format!("{{\\fs{size}}}").as_bytes());
                }
                next_from = parameter.len() - value.len();
            } else if let Some(value) = strip_prefix_ignore_case(parameter, b"color=") {
                let value = skip_quote(value);
                if let Some(color) = html_color(value) {
                    tag.color = Some(color);
                    self.out
                        .extend_from_slice(format!("{{\\c&H{color:X}&}}").as_bytes());
                }
                next_from = parameter.len() - value.len();
            } else if let Some(value) = strip_prefix_ignore_case(parameter, b"face=") {
                let quoted = value.first() == Some(&b'"');
                let value = skip_quote(value);
                let stop: &[u8] = if quoted { b"\"" } else { b" " };
                let length = value
                    .iter()
                    .position(|byte| stop.contains(byte))
                    .unwrap_or(value.len());
                tag.face = value[..length.min(MAX_FACE)].to_vec();
                self.out.extend_from_slice(b"{\\fn");
                self.out.extend_from_slice(&tag.face);
                self.out.push(b'}');
                next_from = parameter.len() - value.len() + length;
            }
            rest = parameter[next_from..]
                .iter()
                .position(|byte| *byte == b' ')
                .map(|space| &parameter[next_from + space + 1..]);
        }
        self.stack.push(tag);
    }
}

/// `sscanf("%127[^<>]>")`: a tag's body up to its `>` (which is
/// included), when one comes before another `<` and within the limit.
fn tag_body(rest: &[u8]) -> Option<&[u8]> {
    let length = rest
        .iter()
        .take(MAX_TAG)
        .position(|byte| matches!(byte, b'<' | b'>'))
        .unwrap_or(rest.len().min(MAX_TAG));
    (length > 0 && rest.get(length) == Some(&b'>')).then(|| &rest[..length])
}

fn strip_prefix_ignore_case<'a>(text: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// One opening quote skipped.
fn skip_quote(value: &[u8]) -> &[u8] {
    value.strip_prefix(b"\"").unwrap_or(value)
}

/// `sscanf("%u")`: leading blanks, then digits.
fn leading_unsigned(text: &[u8]) -> Option<u32> {
    let text = text.trim_ascii_start();
    let digits = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let value: u64 = std::str::from_utf8(&text[..digits]).ok()?.parse().ok()?;
    #[expect(clippy::cast_possible_truncation, reason = "scanf's %u wraps too")]
    let value = value as u32;
    Some(value)
}

/// `html_color_parse`: a colour as ASS's `BBGGRR` (av_parse_color:
/// `#RRGGBB`, `0xRRGGBB`, either with alpha, or a colour name).
fn html_color(value: &[u8]) -> Option<u32> {
    let sharps = value.iter().take_while(|byte| **byte == b'#').count();
    let value = &value[sharps.saturating_sub(1)..];
    let length = value
        .iter()
        .position(|byte| matches!(byte, b'"' | b' ' | b'>'))
        .unwrap_or(value.len());
    let text = std::str::from_utf8(&value[..length]).ok()?;
    let text = text.split('@').next().unwrap_or_default();
    let hex = text
        .strip_prefix('#')
        .or_else(|| text.strip_prefix("0x"))
        .or_else(|| text.strip_prefix("0X"));
    let rgb = match hex {
        Some(digits) if digits.len() == 6 => u32::from_str_radix(digits, 16).ok()?,
        Some(digits) if digits.len() == 8 => u32::from_str_radix(digits, 16).ok()? >> 8,
        Some(_) => return None,
        None => {
            let mut found = None;
            for (name, rgb) in html_colors_table::COLORS {
                if name.eq_ignore_ascii_case(text) {
                    found = Some(rgb);
                    break;
                }
            }
            found?
        }
    };
    let (red, green, blue) = (rgb >> 16, (rgb >> 8) & 0xFF, rgb & 0xFF);
    Some(red | green << 8 | blue << 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_as_av_parse_color() {
        assert_eq!(
            html_color(b"#ff8000\""),
            Some(0x0080FF),
            "hex, up to the quote"
        );
        assert_eq!(html_color(b"##abcdef"), Some(0xEFCDAB), "extra sharps");
        assert_eq!(html_color(b"0x0000ff"), Some(0xFF0000), "0x prefix");
        assert_eq!(html_color(b"red>"), Some(0x0000FF), "a name");
        assert_eq!(
            html_color(b"LightGoldenRodYellow"),
            Some(0xD2FAFA),
            "any case"
        );
        assert_eq!(html_color(b"#ff000080"), Some(0x0000FF), "alpha ignored");
        assert_eq!(html_color(b"nocolor"), None, "unknown name");
        assert_eq!(html_color(b"#fff"), None, "short hex");
    }

    #[test]
    fn markup_converts_as_ffmpeg_does() {
        assert_eq!(
            to_ass("<b>a</i> <x>b</x> <<c>> 1<2 <br/>d"),
            "{\\b1}a{\\i0} b <<c>> 1<2 \\Nd",
            "flags, unknown tags, guillemets"
        );
        assert_eq!(
            to_ass("{\\i1}x {\\an8}y {\\b1}z\n  w  \n\nlost"),
            "x {\\an8}y {\\b1}z\\Nw",
            "override blocks, line starts, an empty line ends"
        );
    }
}
