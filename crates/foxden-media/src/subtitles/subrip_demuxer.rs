//! `read`: libavformat's SubRip demuxer (`srtdec.c`, `srt_read_header`)
//! on a decoded file: each timing line (`hh:mm:ss,mmm --> hh:mm:ss,mmm`,
//! `,` or `.`, optionally `X1:… X2:… Y1:… Y2:…`) starts a cue, the
//! non-empty lines after it are its text. A line starting with a number
//! is held back as the next cue's index: it joins the text when more
//! text follows, and is dropped when a timing line follows unless the
//! cue has no other text (and it is not a lone number); after the last
//! cue it is kept.

use crate::subtitles::text_packet;
use crate::subtitles::text_packet::TextBox;
use crate::subtitles::text_packet::TextPacket;
use crate::subtitles::text_reader::TextReader;

/// A timing line's cue.
#[derive(Debug, Clone, Copy)]
struct Timing {
    start_ms: i64,
    duration_ms: i64,
    file_position: usize,
    text_box: Option<TextBox>,
}

/// The demuxer's state.
#[derive(Default)]
struct Cues {
    packets: Vec<TextPacket>,
    text: String,
    /// A line held back as a possible index.
    held: String,
}

/// The cues of a SubRip file, finished as libavformat's queue does.
#[must_use]
pub fn read(text: &str) -> Vec<TextPacket> {
    let mut reader = TextReader::new(text);
    let mut cues = Cues::default();
    let mut current: Option<Timing> = None;
    while !reader.is_at_end() {
        let file_position = reader.position();
        // libavformat stops at invalid data (a NUL) and keeps what it read.
        let Some(line) = reader.read_line() else {
            break;
        };
        if line.is_empty() {
            continue;
        }
        if let Some(mut timing) = timing(line) {
            if let Some(previous) = current {
                let keep_held = cues.text.is_empty() && !is_lone_number(&cues.held);
                cues.add(previous, keep_held);
            }
            timing.file_position = file_position;
            current = Some(timing);
        } else if current.is_some() {
            if !cues.held.is_empty() {
                let held = std::mem::take(&mut cues.held);
                cues.text.push_str(&held);
                cues.text.push('\n');
            }
            // `strtol(line) < 0 || line == pline`: a negative number is
            // text, not an index.
            if leading_integer(line).is_some_and(|number| number >= 0) {
                line.clone_into(&mut cues.held);
            } else {
                cues.text.push_str(line);
                cues.text.push('\n');
            }
        }
    }
    // A trailing number is more likely text (a year) than an index.
    if let Some(last) = current {
        cues.add(last, true);
    }
    let mut packets = cues.packets;
    text_packet::finalize(&mut packets);
    packets
}

impl Cues {
    /// `add_event`: the text so far as a cue (none when empty).
    fn add(&mut self, timing: Timing, keep_held: bool) {
        if keep_held && !self.held.is_empty() {
            self.text.push_str(&self.held);
            self.text.push('\n');
        }
        self.held.clear();
        let text = std::mem::take(&mut self.text);
        let text = text.trim_end_matches('\n');
        if !text.is_empty() {
            self.packets.push(TextPacket {
                start_ms: timing.start_ms,
                duration_ms: timing.duration_ms,
                file_position: timing.file_position,
                text: text.to_owned(),
                text_box: timing.text_box,
            });
        }
    }
}

/// `get_event_info`: `sscanf("%d:%d:%d%*1[,.]%d --> %d:%d:%d%*1[,.]%d
/// %*[ ]X1:%d X2:%d Y1:%d Y2:%d") >= 8`.
fn timing(line: &str) -> Option<Timing> {
    let mut scanner = Scanner { rest: line };
    let start_ms = scanner.time()?;
    scanner.skip_whitespace();
    scanner.literal("-->")?;
    let end_ms = scanner.time()?;
    let mut text_box = TextBox {
        x1: -1,
        x2: -1,
        y1: -1,
        y2: -1,
    };
    let has_spaces = scanner.rest.starts_with(' ');
    scanner.rest = scanner.rest.trim_start_matches(' ');
    if has_spaces {
        for (label, value) in [
            ("X1:", &mut text_box.x1),
            ("X2:", &mut text_box.x2),
            ("Y1:", &mut text_box.y1),
            ("Y2:", &mut text_box.y2),
        ] {
            scanner.skip_whitespace();
            let Some(number) = scanner.literal(label).and_then(|()| scanner.integer()) else {
                break;
            };
            *value = number;
        }
    }
    Some(Timing {
        start_ms,
        duration_ms: end_ms - start_ms,
        file_position: 0,
        text_box: (text_box.x1 != -1).then_some(text_box),
    })
}

/// `strtol` read something: blanks, a sign and digits start the line.
fn leading_integer(line: &str) -> Option<i64> {
    let mut scanner = Scanner { rest: line };
    scanner.integer()
}

/// `strtol(…) >= 0` with nothing after the number.
fn is_lone_number(text: &str) -> bool {
    let mut scanner = Scanner { rest: text };
    match scanner.integer() {
        Some(number) => number >= 0 && scanner.rest.is_empty(),
        // strtol("") is 0 and ends at once.
        None => text.is_empty(),
    }
}

/// A `sscanf` over a line.
struct Scanner<'a> {
    rest: &'a str,
}

impl Scanner<'_> {
    fn skip_whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(|character: char| {
            character.is_ascii_whitespace() || character == '\x0B'
        });
    }

    fn literal(&mut self, text: &str) -> Option<()> {
        self.rest = self.rest.strip_prefix(text)?;
        Some(())
    }

    /// `%d`: blanks, a sign, digits (saturating).
    fn integer(&mut self) -> Option<i64> {
        self.skip_whitespace();
        let negative = self.rest.starts_with('-');
        let unsigned = self.rest.strip_prefix(['-', '+']).unwrap_or(self.rest);
        let digits = unsigned.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let mut value: i64 = 0;
        for digit in unsigned[..digits].bytes() {
            value = value
                .saturating_mul(10)
                .saturating_add(i64::from(digit - b'0'));
        }
        self.rest = &unsigned[digits..];
        Some(if negative { -value } else { value })
    }

    /// `%d:%d:%d%*1[,.]%d` in milliseconds.
    fn time(&mut self) -> Option<i64> {
        let hours = self.integer()?;
        self.literal(":")?;
        let minutes = self.integer()?;
        self.literal(":")?;
        let seconds = self.integer()?;
        self.rest = self.rest.strip_prefix([',', '.'])?;
        let milliseconds = self.integer()?;
        Some((hours * 3600 + minutes * 60 + seconds) * 1000 + milliseconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_lines_read_as_sscanf_does() {
        let plain = timing("00:00:01,500 --> 00:00:03.25").expect("a timing line");
        assert_eq!(
            (plain.start_ms, plain.duration_ms),
            (1500, 1525),
            "ms digits as written"
        );
        assert!(plain.text_box.is_none(), "no box");
        let boxed = timing("0:0:1,0-->0:0:2,0  X1:10 X2:20 Y1:30").expect("a timing line");
        assert_eq!(
            boxed.text_box,
            Some(TextBox {
                x1: 10,
                x2: 20,
                y1: 30,
                y2: -1
            }),
            "coordinates as far as given"
        );
        assert!(timing("1").is_none(), "an index");
    }

    #[test]
    fn numbers_are_held_back_as_indexes() {
        let cues = read(
            "1\n00:00:01,000 --> 00:00:02,000\nkept\n7 dwarves\nsing\n\n2\n00:00:03,000 --> 00:00:04,000\nend\n2024\n",
        );
        let texts: Vec<&str> = cues.iter().map(|cue| cue.text.as_str()).collect();
        assert_eq!(
            texts,
            ["kept\n7 dwarves\nsing", "end\n2024"],
            "indexes dropped, text kept"
        );
        let cues = read(
            "1\n00:00:01,000 --> 00:00:02,000\ncold\n-5 degrees\n\n2\n00:00:03,000 --> 00:00:04,000\nend\n",
        );
        assert_eq!(
            cues[0].text, "cold\n-5 degrees",
            "a negative number is text"
        );
        let cues = read(
            "1\n00:00:01,000 --> 00:00:02,000\nkept\n\0\n2\n00:00:03,000 --> 00:00:04,000\nlost\n",
        );
        let texts: Vec<&str> = cues.iter().map(|cue| cue.text.as_str()).collect();
        assert_eq!(texts, ["kept"], "a NUL ends the file, its cue kept");
    }
}
