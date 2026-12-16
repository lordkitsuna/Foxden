//! `read`: libavformat's WebVTT demuxer (`webvttdec.c`,
//! `webvtt_read_header`) on a decoded file: blocks between empty lines;
//! the header, `STYLE`, `REGION` and `NOTE` blocks skipped; a cue is an
//! optional identifier line, a timing line (`hh:mm:ss.mmm` or
//! `mm:ss.mmm`, settings after the end time ignored) and its text. A
//! block whose times do not read ends the file.

use crate::subtitles::text_packet;
use crate::subtitles::text_packet::TextPacket;
use crate::subtitles::text_reader::TextReader;

/// Blocks that are not cues.
const SKIPPED: [&str; 5] = ["\u{feff}WEBVTT", "WEBVTT", "STYLE", "REGION", "NOTE"];

/// The cues of a WebVTT file, finished as libavformat's queue does.
#[must_use]
pub fn read(text: &str) -> Vec<TextPacket> {
    let mut reader = TextReader::new(text);
    let mut packets = Vec::new();
    loop {
        let block = reader.read_chunk();
        if block.is_empty() {
            break;
        }
        if SKIPPED.iter().any(|prefix| block.starts_with(prefix)) {
            continue;
        }
        let Some(packet) = cue(&block, reader.position()) else {
            break;
        };
        packets.push(packet);
    }
    text_packet::finalize(&mut packets);
    packets
}

/// A cue block, or `None` when its times do not read.
fn cue(block: &str, file_position: usize) -> Option<TextPacket> {
    let first_line = &block[..block.find(['\r', '\n']).unwrap_or(block.len())];
    let mut rest = block;
    if !first_line.contains("-->") {
        rest = skip_line_break(&block[first_line.len()..]);
    }
    let start_ms = timestamp(rest)?;
    let arrow = rest.find("-->")?;
    let after_arrow = rest[arrow + 3..].trim_start_matches([' ', '\t']);
    let end_ms = timestamp(after_arrow)?;
    let after_end = &after_arrow[after_arrow
        .find(['\n', '\r', '\t', ' '])
        .unwrap_or(after_arrow.len())..];
    let settings = after_end.trim_start_matches([' ', '\t']);
    let text = skip_line_break(&settings[settings.find(['\r', '\n']).unwrap_or(settings.len())..]);
    Some(TextPacket {
        start_ms,
        duration_ms: end_ms - start_ms,
        file_position,
        text: text.to_owned(),
        text_box: None,
    })
}

/// One `\r`, then one `\n`, skipped if there.
fn skip_line_break(text: &str) -> &str {
    let text = text.strip_prefix('\r').unwrap_or(text);
    text.strip_prefix('\n').unwrap_or(text)
}

/// `read_ts`: `%u:%u:%u.%u`, else `%u:%u.%u`, in milliseconds.
fn timestamp(text: &str) -> Option<i64> {
    let numbers = |separators: &[char]| -> Option<Vec<i64>> {
        let mut rest = text;
        let mut values = Vec::new();
        for index in 0..=separators.len() {
            let trimmed = rest.trim_start();
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            values.push(trimmed[..digits].parse::<i64>().ok()?);
            rest = &trimmed[digits..];
            if let Some(separator) = separators.get(index) {
                rest = rest.strip_prefix(*separator)?;
            }
        }
        Some(values)
    };
    if let Some(values) = numbers(&[':', ':', '.']) {
        return Some((values[0] * 3600 + values[1] * 60 + values[2]) * 1000 + values[3]);
    }
    let values = numbers(&[':', '.'])?;
    Some((values[0] * 60 + values[1]) * 1000 + values[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_read_with_or_without_hours() {
        let cues = read(
            "WEBVTT\n\nNOTE skipped\n\nid\n01:02.500 --> 01:03.000 align:start\nfirst\nlines\n\n00:01:00.000 --> 00:01:01.000\nsecond\n\nbroken --> times\n\n00:02:00.000 --> 00:02:01.000\nnever read\n",
        );
        let summary: Vec<(i64, i64, &str)> = cues
            .iter()
            .map(|cue| (cue.start_ms, cue.duration_ms, cue.text.as_str()))
            .collect();
        assert_eq!(
            summary,
            [(60_000, 1000, "second"), (62_500, 500, "first\nlines")],
            "sorted cues; a broken block ends the file"
        );
    }
}
