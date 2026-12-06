//! `SrtEncoder`: ffmpeg's `srt` subtitle encoder (libavcodec `srtenc.c`)
//! with the override-code splitter it runs (`ff_ass_split_override_codes`
//! in `ass_split.c`): an ASS event's text as SubRip with `<b>`, `<i>`,
//! `<u>` and `<font>` tags, `\N` as `\r\n`, `{\anN}` kept.

/// libavcodec's `ASS_DEFAULT_*`.
const DEFAULT_FONT: &str = "Arial";
const DEFAULT_FONT_SIZE: i32 = 16;
const DEFAULT_COLOR: i32 = 0x00FF_FFFF;
const DEFAULT_ALIGNMENT: i32 = 2;
/// `SRT_STACK_SIZE`.
const STACK_SIZE: usize = 64;

/// The `Default` style of the decoder's subtitle header, as `ass_split`
/// reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssStyle {
    pub font_name: Option<String>,
    pub font_size: i32,
    pub primary_color: i32,
    pub bold: i32,
    pub italic: i32,
    pub underline: i32,
    pub alignment: i32,
}

/// What `ff_ass_subtitle_header_full` is given for the default style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderStyle {
    pub font: String,
    pub font_size: i32,
    pub primary_color: i32,
    pub back_color: i32,
    pub bold: i32,
    pub italic: i32,
    pub underline: i32,
    pub alignment: i32,
}

impl HeaderStyle {
    /// `ff_ass_subtitle_header_default`.
    #[must_use]
    pub fn default_header() -> Self {
        Self {
            font: DEFAULT_FONT.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            primary_color: DEFAULT_COLOR,
            back_color: 0,
            bold: 0,
            italic: 0,
            underline: 0,
            alignment: DEFAULT_ALIGNMENT,
        }
    }

    /// The header's `Style:` line read back by `ass_split` (a comma in the
    /// font name shifts the fields, as there).
    #[must_use]
    pub fn to_style(&self) -> AssStyle {
        #[expect(clippy::cast_sign_loss, reason = "C prints the int with %x")]
        let (primary, back) = (self.primary_color as u32, self.back_color as u32);
        let line = format!(
            "Default,{},{},&H{primary:x},&H{primary:x},&H{back:x},&H{back:x},{},{},{},0,100,100,0,0,1,1,0,{},10,10,10,1",
            self.font, self.font_size, -self.bold, -self.italic, -self.underline, self.alignment
        );
        let fields: Vec<&str> = split_fields(&line, 23);
        let field = |index: usize| fields.get(index).copied();
        AssStyle {
            font_name: field(1).map(str::to_owned),
            font_size: field(2).and_then(scan_int).unwrap_or(0),
            primary_color: field(3).and_then(scan_color).unwrap_or(0),
            bold: field(7).and_then(scan_int).unwrap_or(0),
            italic: field(8).and_then(scan_int).unwrap_or(0),
            underline: field(9).and_then(scan_int).unwrap_or(0),
            alignment: field(18).and_then(scan_int).unwrap_or(0),
        }
    }
}

/// `ass_split`'s field split: leading spaces skipped, `,` between fields,
/// the last field to the end of the line.
fn split_fields(line: &str, count: usize) -> Vec<&str> {
    let mut fields = Vec::with_capacity(count);
    let mut rest = line;
    for index in 0..count {
        if rest.is_empty() {
            break;
        }
        rest = rest.trim_start_matches(' ');
        let last = index == count - 1;
        let end = if last {
            rest.len()
        } else {
            rest.find(',').unwrap_or(rest.len())
        };
        fields.push(&rest[..end]);
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    fields
}

/// `sscanf("%d")`.
fn scan_int(text: &str) -> Option<i32> {
    let (value, consumed) = scan_signed(text.as_bytes())?;
    (consumed > 0).then(|| truncate_i32(value))
}

/// `sscanf("&H%8x")`, else `sscanf("%d")`.
fn scan_color(text: &str) -> Option<i32> {
    if let Some(hex) = text.strip_prefix("&H") {
        let digits: String = hex
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .take(8)
            .collect();
        if let Ok(value) = u32::from_str_radix(&digits, 16) {
            #[expect(clippy::cast_possible_wrap, reason = "stored in an int")]
            return Some(value as i32);
        }
    }
    scan_int(text)
}

/// `strtol`-style: white space, sign, digits; the value and the bytes read.
fn scan_signed(bytes: &[u8]) -> Option<(i64, usize)> {
    let mut at = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count();
    let negative = match bytes.get(at) {
        Some(b'-') => {
            at += 1;
            true
        }
        Some(b'+') => {
            at += 1;
            false
        }
        _ => false,
    };
    let digits = bytes[at.min(bytes.len())..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for byte in &bytes[at..at + digits] {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    Some((if negative { -value } else { value }, at + digits))
}

fn truncate_i32(value: i64) -> i32 {
    #[expect(clippy::cast_possible_truncation, reason = "C stores into an int")]
    let truncated = value as i32;
    truncated
}

/// The encoder: one per output track, its tag stack carried across events
/// (an event whose codes break off leaves its tags open).
#[derive(Debug)]
pub struct SrtEncoder {
    style: AssStyle,
    stack: Vec<u8>,
    alignment_applied: bool,
    out: Vec<u8>,
}

impl SrtEncoder {
    /// An encoder for a decoder whose header has `style` as `Default`.
    #[must_use]
    pub fn new(style: AssStyle) -> Self {
        Self {
            style,
            stack: Vec::new(),
            alignment_applied: false,
            out: Vec::new(),
        }
    }

    /// `srt_encode_frame` for one event's ASS text.
    #[must_use]
    pub fn encode(&mut self, text: &[u8]) -> Vec<u8> {
        self.out.clear();
        self.alignment_applied = false;
        self.apply_style();
        self.split_override_codes(text);
        std::mem::take(&mut self.out)
    }

    fn print(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    /// `srt_stack_push_pop` with `close` (any non-zero C value).
    fn push_pop(&mut self, tag: u8, close: bool) {
        if close {
            let target = if tag == 0 {
                0
            } else {
                match self.stack.iter().rposition(|open| *open == tag) {
                    Some(position) => position,
                    None => return,
                }
            };
            while self.stack.len() > target {
                if let Some(open) = self.stack.pop() {
                    self.close_tag(open);
                }
            }
        } else if self.stack.len() < STACK_SIZE {
            self.stack.push(tag);
        }
    }

    fn close_tag(&mut self, tag: u8) {
        let suffix = if tag == b'f' { "ont" } else { "" };
        self.print(&format!("</{}{suffix}>", char::from(tag)));
    }

    /// `srt_style_apply` with the `Default` style.
    fn apply_style(&mut self) {
        let style = self.style.clone();
        let color = style.primary_color & 0x00FF_FFFF;
        let custom_font = style
            .font_name
            .as_deref()
            .filter(|name| *name != DEFAULT_FONT);
        if custom_font.is_some() || style.font_size != DEFAULT_FONT_SIZE || color != DEFAULT_COLOR {
            let mut tag = String::from("<font");
            if let Some(name) = custom_font {
                tag.push_str(&format!(" face=\"{name}\""));
            }
            if style.font_size != DEFAULT_FONT_SIZE {
                tag.push_str(&format!(" size=\"{}\"", style.font_size));
            }
            if color != DEFAULT_COLOR {
                tag.push_str(&format!(" color=\"#{:06x}\"", bgr_to_rgb(color)));
            }
            tag.push('>');
            self.print(&tag);
            self.push_pop(b'f', false);
        }
        for (value, letter) in [
            (style.bold, b'b'),
            (style.italic, b'i'),
            (style.underline, b'u'),
        ] {
            if value != 0 {
                self.print(&format!("<{}>", char::from(letter)));
                self.push_pop(letter, false);
            }
        }
        if style.alignment != DEFAULT_ALIGNMENT {
            self.print(&format!("{{\\an{}}}", style.alignment));
            self.alignment_applied = true;
        }
    }

    /// `ff_ass_split_override_codes` with the SRT callbacks.
    fn split_override_codes(&mut self, text: &[u8]) {
        let mut at = 0;
        let mut run_start: Option<usize> = None;
        while at < text.len() && text[at] != 0 {
            let rest = &text[at..];
            let is_break = rest.first() == Some(&b'\\') && matches!(rest.get(1), Some(b'n' | b'N'));
            let is_codes = rest.starts_with(b"{\\");
            if let Some(start) = run_start.filter(|_| is_break || is_codes) {
                self.out.extend_from_slice(&text[start..at]);
                run_start = None;
            }
            if is_break {
                self.print("\r\n");
                at += 2;
            } else if is_codes {
                match self.override_block(text, at + 1) {
                    Some(next) => at = next,
                    None => return,
                }
            } else {
                run_start.get_or_insert(at);
                at += 1;
            }
        }
        if let Some(start) = run_start {
            self.out.extend_from_slice(&text[start..at]);
        }
        self.push_pop(0, true);
    }

    /// The codes of a `{…}` block from its first `\`; the position after
    /// its `}`, `None` where ffmpeg gives up (`AVERROR_INVALIDDATA`).
    fn override_block(&mut self, text: &[u8], mut at: usize) -> Option<usize> {
        while text.get(at) == Some(&b'\\') {
            let len = self.override_code(&text[at..]);
            at += len - 1;
        }
        (text.get(at) == Some(&b'}')).then_some(at + 1)
    }

    /// One code at `code` (starting at `\`); the `%n` length ffmpeg moves
    /// by (it then steps back one).
    fn override_code(&mut self, code: &[u8]) -> usize {
        let byte = |index: usize| code.get(index).copied().unwrap_or(0);
        let is_sep = |value: u8| matches!(value, b'\\' | b'}');
        if b"bisu".contains(&byte(1)) && byte(1) != 0 && b"01\\}".contains(&byte(2)) && byte(2) != 0
        {
            let close = match byte(2) {
                b'0' => Some(true),
                b'1' => Some(false),
                _ => None,
            };
            self.style_code(byte(1), close.unwrap_or(true));
            return 3 + usize::from(close.is_some());
        }
        if let Some((color, id, len)) = color_code(code) {
            self.color_code(color, id);
            return len;
        }
        if let Some((name, len)) = named_code(code, b"\\fn") {
            self.font_name_code(name.as_deref());
            return len;
        }
        if let Some((size, len)) = font_size_code(code) {
            self.font_size_code(size);
            return len;
        }
        if let Some((alignment, len)) = alignment_code(code) {
            if !self.alignment_applied && alignment >= 0 {
                self.print(&format!("{{\\an{alignment}}}"));
                self.alignment_applied = true;
            }
            return len;
        }
        if let Some((style, len)) = named_code(code, b"\\r") {
            self.push_pop(0, true);
            // `ff_ass_style_get`: only the header's `Default` style exists.
            if style.as_deref().is_none_or(|name| name == "Default") {
                self.apply_style();
            }
            return len;
        }
        // Unknown codes (and those the SRT encoder ignores) up to the next
        // `\` or `}`.
        let skip = code[1..]
            .iter()
            .take_while(|byte| !is_sep(**byte) && **byte != 0)
            .count();
        skip + 2
    }

    fn style_code(&mut self, style: u8, close: bool) {
        self.push_pop(style, close);
        if !close {
            self.print(&format!("<{}>", char::from(style)));
        }
    }

    fn color_code(&mut self, color: u32, id: u8) {
        if id > 1 {
            return;
        }
        self.push_pop(b'f', color == u32::MAX);
        if color != u32::MAX {
            #[expect(clippy::cast_possible_wrap, reason = "C's int arithmetic")]
            let rgb = bgr_to_rgb(color as i32);
            self.print(&format!("<font color=\"#{rgb:06x}\">"));
        }
    }

    fn font_name_code(&mut self, name: Option<&str>) {
        self.push_pop(b'f', name.is_none());
        if let Some(name) = name {
            self.print(&format!("<font face=\"{name}\">"));
        }
    }

    fn font_size_code(&mut self, size: i32) {
        self.push_pop(b'f', size < 0);
        if size >= 0 {
            self.print(&format!("<font size=\"{size}\">"));
        }
    }
}

/// `(c & 0xFF0000) >> 16 | c & 0xFF00 | (c & 0xFF) << 16`, as C computes
/// it on an int.
fn bgr_to_rgb(color: i32) -> i32 {
    ((color & 0x00FF_0000) >> 16) | (color & 0xFF00) | ((color & 0xFF) << 16)
}

fn is_sep(byte: Option<&u8>) -> bool {
    matches!(byte, Some(b'\\' | b'}'))
}

/// `\c`, `\c&H…&`, `\1c`…`\4c`, `\1c&H…&`, each before `\` or `}`: the
/// colour (`0xFFFFFFFF` for none), its number and the `%n` length.
fn color_code(code: &[u8]) -> Option<(u32, u8, usize)> {
    let (id, after) = match code.get(1) {
        Some(b'c') => (0, 2),
        Some(digit @ b'1'..=b'4') if code.get(2) == Some(&b'c') => (digit - b'0', 3),
        _ => return None,
    };
    if is_sep(code.get(after)) {
        return Some((u32::MAX, id, after + 1));
    }
    let rest = code.get(after..)?.strip_prefix(b"&H")?;
    let (value, consumed) = scan_hex(rest, usize::MAX)?;
    let close = after + 2 + consumed;
    (code.get(close) == Some(&b'&') && is_sep(code.get(close + 1))).then_some((
        value,
        id,
        close + 2,
    ))
}

/// `%X` (and `%2X` with a width): white space, sign, `0x`, hex digits.
fn scan_hex(bytes: &[u8], width: usize) -> Option<(u32, usize)> {
    let mut at = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count();
    let start = at;
    let negative = bytes.get(at) == Some(&b'-');
    if matches!(bytes.get(at), Some(b'+' | b'-')) {
        at += 1;
    }
    if bytes.get(at) == Some(&b'0') && matches!(bytes.get(at + 1), Some(b'x' | b'X')) {
        at += 2;
    }
    let limit = width.saturating_add(start).saturating_sub(at);
    let digits = bytes[at.min(bytes.len())..]
        .iter()
        .take(limit)
        .take_while(|byte| byte.is_ascii_hexdigit())
        .count();
    if digits == 0 {
        return None;
    }
    let mut value: u64 = 0;
    for byte in &bytes[at..at + digits] {
        let digit = char::from(*byte).to_digit(16).unwrap_or(0);
        value = value.saturating_mul(16).saturating_add(u64::from(digit));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "scanf stores an unsigned int"
    )]
    let value = if negative {
        (value as u32).wrapping_neg()
    } else {
        value as u32
    };
    Some((value, at + digits))
}

/// `\fn` or `\r` and a name before `\` or `}`: the name (`None` when
/// empty) and the `%n` length.
fn named_code(code: &[u8], prefix: &[u8]) -> Option<(Option<String>, usize)> {
    let rest = code.strip_prefix(prefix)?;
    if is_sep(rest.first()) {
        return Some((None, prefix.len() + 1));
    }
    let name_len = rest
        .iter()
        .take_while(|byte| !matches!(byte, b'\\' | b'}' | 0))
        .count();
    if name_len == 0 || name_len > 127 || !is_sep(rest.get(name_len)) {
        return None;
    }
    let name = String::from_utf8_lossy(&rest[..name_len]).into_owned();
    Some((Some(name), prefix.len() + name_len + 1))
}

/// `\fs` or `\fs%u` before `\` or `}`.
fn font_size_code(code: &[u8]) -> Option<(i32, usize)> {
    let rest = code.strip_prefix(b"\\fs")?;
    if is_sep(rest.first()) {
        return Some((-1, 4));
    }
    let (value, consumed) = scan_signed(rest)?;
    is_sep(rest.get(consumed)).then(|| (truncate_i32(value), 3 + consumed + 1))
}

/// `\a`, `\a%2u`, `\an`, `\an%1u` before `\` or `}`; legacy `\a`
/// numbers become numpad ones.
fn alignment_code(code: &[u8]) -> Option<(i32, usize)> {
    let rest = code.strip_prefix(b"\\a")?;
    if is_sep(rest.first()) {
        return Some((-1, 3));
    }
    if let Some((value, consumed)) = scan_unsigned_width(rest, 2)
        && is_sep(rest.get(consumed))
    {
        let converted = if value == -1 {
            value
        } else {
            (value & 3)
                + if value & 4 != 0 {
                    6
                } else if value & 8 != 0 {
                    3
                } else {
                    0
                }
        };
        return Some((converted, 2 + consumed + 1));
    }
    let numbered = rest.strip_prefix(b"n")?;
    if is_sep(numbered.first()) {
        return Some((-1, 4));
    }
    let (value, consumed) = scan_unsigned_width(numbered, 1)?;
    is_sep(numbered.get(consumed)).then_some((value, 3 + consumed + 1))
}

/// `%Nu` with field width `width`: white space, then up to `width`
/// characters of sign and digits.
fn scan_unsigned_width(bytes: &[u8], width: usize) -> Option<(i32, usize)> {
    let space = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count();
    let field = &bytes[space..];
    let field = &field[..field.len().min(width)];
    let (value, consumed) = scan_signed(field)?;
    Some((truncate_i32(value), space + consumed))
}

#[cfg(test)]
mod tests {
    use super::HeaderStyle;
    use super::SrtEncoder;

    fn encode(text: &str) -> String {
        let mut encoder = SrtEncoder::new(HeaderStyle::default_header().to_style());
        String::from_utf8(encoder.encode(text.as_bytes())).expect("UTF-8")
    }

    #[test]
    fn codes_become_tags() {
        assert_eq!(
            encode("{\\i1}One{\\i0} & two\\Nthree"),
            "<i>One</i> & two\r\nthree"
        );
        assert_eq!(encode("{\\b1}open"), "<b>open</b>", "closed at the end");
        assert_eq!(
            encode("{\\1c&HFF0000&}blue{\\c}"),
            "<font color=\"#0000ff\">blue</font>"
        );
        assert_eq!(
            encode("{\\an8}top{\\an2}"),
            "{\\an8}top",
            "the first alignment only"
        );
        assert_eq!(
            encode("{\\q1}{\\fs20\\fnSerif}x"),
            "<font size=\"20\"><font face=\"Serif\">x</font></font>"
        );
        assert_eq!(encode("a\\{{}b"), "a\\{{}b", "escaped braces stay text");
        assert_eq!(
            encode("x{\\b1"),
            "x<b>",
            "an unclosed block ends the event, its tag left open"
        );
    }

    #[test]
    fn styled_header() {
        let mut header = HeaderStyle::default_header();
        header.font = "Serif".to_owned();
        header.font_size = 18;
        header.italic = 1;
        let mut encoder = SrtEncoder::new(header.to_style());
        assert_eq!(
            String::from_utf8(encoder.encode(b"hi")).expect("UTF-8"),
            "<font face=\"Serif\" size=\"18\"><i>hi</i></font>"
        );
    }
}
