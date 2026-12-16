//! `AssMuxer`: ffmpeg's `ass` muxer (libavformat `assenc.c`) for copied
//! ASS/SSA packets in Matroska form (`ReadOrder,Layer,Style,…,Text`): the
//! codec private header up to the events' format line, `Dialogue:` lines
//! in read order (times in centiseconds, hours above 9 clamped), then the
//! rest of the header.

/// A dialogue waiting for its read order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Dialogue {
    read_order: i64,
    line: String,
}

/// The muxer's state.
#[derive(Debug, Default)]
pub struct AssMuxer {
    out: Vec<u8>,
    trailer: Vec<u8>,
    ssa_mode: bool,
    expected_read_order: i64,
    cache: Vec<Dialogue>,
}

impl AssMuxer {
    /// `write_header` with the track's `CodecPrivate`.
    #[must_use]
    pub fn new(codec_private: &[u8]) -> Self {
        let mut muxer = Self::default();
        // ffmpeg reads the extradata as a C string.
        let extradata = codec_private
            .iter()
            .position(|byte| *byte == 0)
            .map_or(codec_private, |end| &codec_private[..end]);
        if extradata.is_empty() {
            return muxer;
        }
        let events = find(extradata, b"\n[Events]");
        let header_end = events
            .and_then(|at| find(&extradata[at..], b"Format:").map(|format| at + format))
            .and_then(|at| find(&extradata[at..], b"\n").map(|newline| at + newline + 1));
        let (header, trailer) =
            header_end.map_or((extradata, &[][..]), |end| extradata.split_at(end));
        write_lines(&mut muxer.out, header);
        muxer.trailer = trailer.to_vec();
        muxer.ssa_mode = find(extradata, b"\n[V4+ Styles]").is_none();
        if events.is_none() {
            let first = if muxer.ssa_mode { "Marked" } else { "Layer" };
            muxer.out.extend_from_slice(
                format!("[Events]\nFormat: {first}, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n")
                    .as_bytes(),
            );
        }
        muxer
    }

    /// One packet starting at `start_cs` and lasting `duration_cs`
    /// centiseconds.
    pub fn write_packet(&mut self, start_cs: i64, duration_cs: i64, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        let (read_order, rest) = strtol(&text);
        let mut rest = rest.strip_prefix(',').unwrap_or(rest);
        if self.ssa_mode {
            rest = rest.strip_prefix("Marked=").unwrap_or(rest);
        }
        let (layer, rest) = strtol(rest);
        let rest = rest.strip_prefix(',').unwrap_or(rest);
        let body = rest.trim_end_matches(['\r', '\n']);
        let marked = if self.ssa_mode { "Marked=" } else { "" };
        let line = format!(
            "{marked}{layer},{},{},{body}",
            clock(start_cs),
            clock(start_cs + duration_cs)
        );
        let position = self
            .cache
            .partition_point(|cached| cached.read_order <= read_order);
        self.cache.insert(position, Dialogue { read_order, line });
        self.purge(false);
    }

    /// Writes the cached dialogues from the expected read order on (all of
    /// them when `force`).
    fn purge(&mut self, force: bool) {
        let mut written = 0;
        for dialogue in &self.cache {
            if dialogue.read_order != self.expected_read_order {
                if !force {
                    break;
                }
                self.expected_read_order = dialogue.read_order;
            }
            self.out
                .extend_from_slice(format!("Dialogue: {}\n", dialogue.line).as_bytes());
            self.expected_read_order += 1;
            written += 1;
        }
        self.cache.drain(..written);
    }

    /// `write_trailer`: the waiting dialogues and the rest of the header.
    #[must_use]
    pub fn into_bytes(mut self) -> Vec<u8> {
        self.purge(true);
        let trailer = std::mem::take(&mut self.trailer);
        if !trailer.is_empty() {
            write_lines(&mut self.out, &trailer);
        }
        self.out
    }
}

/// `strtol(text, &end, 10)`: leading white space, a sign and digits;
/// 0 and the whole text when there are no digits.
fn strtol(text: &str) -> (i64, &str) {
    let trimmed = text.trim_start_matches([' ', '\t', '\n', '\r', '\u{B}', '\u{C}']);
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let digits = unsigned.len()
        - unsigned
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    if digits == 0 {
        return (0, text);
    }
    let end = trimmed.len() - unsigned.len() + digits;
    let value = trimmed[..end]
        .parse::<i64>()
        .unwrap_or(if trimmed.starts_with('-') {
            i64::MIN
        } else {
            i64::MAX
        });
    (value, &trimmed[end..])
}

/// `H:MM:SS.CC` of centiseconds, `9:59:59.99` past ten hours.
fn clock(centiseconds: i64) -> String {
    #[expect(clippy::cast_possible_truncation, reason = "C's (int) casts")]
    let (mut hours, mut minutes, mut seconds, mut hundredths) = (
        (centiseconds / 360_000) as i32,
        ((centiseconds / 6000) as i32) % 60,
        ((centiseconds / 100) as i32) % 60,
        (centiseconds % 100) as i32,
    );
    if hours > 9 {
        (hours, minutes, seconds, hundredths) = (9, 59, 59, 99);
    }
    format!("{hours}:{minutes:02}:{seconds:02}.{hundredths:02}")
}

/// `ffio_write_lines`: every line ended by `\n` (`\r\n` and `\r` too).
fn write_lines(out: &mut Vec<u8>, mut buffer: &[u8]) {
    while !buffer.is_empty() {
        let len = buffer
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .unwrap_or(buffer.len());
        let last = buffer.get(len).copied();
        out.extend_from_slice(&buffer[..len]);
        out.push(b'\n');
        buffer = buffer.get(len + 1..).unwrap_or_default();
        if last == Some(b'\r') && buffer.first() == Some(&b'\n') {
            buffer = &buffer[1..];
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::AssMuxer;

    const HEADER: &[u8] = b"[Script Info]\r\nScriptType: v4.00+\r\n\r\n[V4+ Styles]\r\nStyle: Default,Arial,20\r\n\r\n[Events]\r\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n";

    #[test]
    fn read_order_and_header() {
        let mut muxer = AssMuxer::new(HEADER);
        muxer.write_packet(250, 100, b"1,0,Default,,0,0,0,,second");
        muxer.write_packet(52, 150, b"0,0,Default,,0,0,0,,first\r\n");
        let text = String::from_utf8(muxer.into_bytes()).expect("UTF-8");
        assert_eq!(
            text,
            "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nStyle: Default,Arial,20\n\n[Events]\n\
             Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
             Dialogue: 0,0:00:00.52,0:00:02.02,Default,,0,0,0,,first\n\
             Dialogue: 0,0:00:02.50,0:00:03.50,Default,,0,0,0,,second\n"
        );
    }
}
