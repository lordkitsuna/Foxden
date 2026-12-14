//! Synchronized lyrics as Jellyfin 10.11's `LrcLyricParser` reads them
//! through LrcParser 2025.623.0, and its cues.
//!
//! - Lines are split at `\r\n`, `\r` and `\n`; blank ones are skipped.
//! - Every `[m:ss.xx]` or `[m:ss.xxx]` tag anywhere in a line is a start
//!   time (two fraction digits are hundredths); a line with several is
//!   one line per start time. Lines without one (`[ar:...]` and other
//!   metadata, plain text) are dropped; `[offset:]` changes nothing.
//! - A line with exactly one start time has its `<m:ss.xx>` word tags
//!   read into time tags; with several, they stay in its text.
//! - Lines are ordered by start time (stable). A line with time tags has
//!   a cue per non-blank part between them, the last ending at the next
//!   line's start; a line without has no cues.
//! - No timed line at all, or minutes past `i32`, is no LRC (the plain
//!   text parser reads the file then).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Captures;
use regex::Regex;

use crate::lyrics::LyricCue;
use crate::lyrics::LyricLine;
use crate::lyrics::Lyrics;
use crate::lyrics::split_lines;

/// `TimeTagUtils`' line time tag.
static LINE_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d{1,}):(\d{2})\.(\d{2,3})\]").expect("a valid pattern"));

/// `TimeTagUtils`' word time tag.
static WORD_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(\d{1,}):(\d{2})\.(\d{2,3})>").expect("a valid pattern"));

/// Ticks in a millisecond.
const TICKS_PER_MILLISECOND: i64 = 10_000;

/// LrcParser's `IndexState`: a tag before or after the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum IndexState {
    Start,
    End,
}

/// LrcParser's `TextIndex`, ordered by index, then start before end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TextIndex {
    /// In UTF-16 code units.
    index: i32,
    state: IndexState,
}

impl TextIndex {
    /// The position a cue starts or ends at.
    const fn position(self) -> i32 {
        match self.state {
            IndexState::Start => self.index,
            IndexState::End => self.index + 1,
        }
    }
}

/// One timed line (LrcParser's `Lyric`).
struct TimedLine {
    text: String,
    start: i32,
    /// In milliseconds.
    time_tags: BTreeMap<TextIndex, i32>,
}

/// The synchronized lyrics in `content`, or `None` when it has no timed
/// line or a time that does not parse.
pub fn parse(content: &str) -> Option<Lyrics> {
    let mut timed = Vec::new();
    for line in split_lines(content) {
        if line.trim().is_empty() {
            continue;
        }
        let mut starts = Vec::new();
        for found in LINE_TAG.captures_iter(line) {
            starts.push(milliseconds(&found)?);
        }
        let rest = LINE_TAG.replace_all(line, "");
        let rest = rest.trim();
        let (text, time_tags) = match starts.as_slice() {
            [start] => timed_text(rest, *start)?,
            _ => (rest.to_owned(), BTreeMap::new()),
        };
        for start in starts {
            timed.push(TimedLine {
                text: text.clone(),
                start,
                time_tags: time_tags.clone(),
            });
        }
    }
    if timed.is_empty() {
        return None;
    }
    timed.sort_by_key(|line| line.start);
    let mut lines = Vec::with_capacity(timed.len());
    for (at, line) in timed.iter().enumerate() {
        let next_start = timed.get(at + 1).map(|next| ticks(next.start));
        lines.push(LyricLine {
            text: line.text.clone(),
            start: Some(ticks(line.start)),
            cues: Some(cues(line, next_start)),
        });
    }
    Some(Lyrics { lines })
}

/// A tag's time in milliseconds (`ConvertTimeTagToMilliseconds`, with
/// .NET's unchecked `int` arithmetic); `None` where `int.Parse` throws.
fn milliseconds(found: &Captures<'_>) -> Option<i32> {
    let minutes: i32 = found[1].parse().ok()?;
    let seconds: i32 = found[2].parse().ok()?;
    let fraction = &found[3];
    let value: i32 = fraction.parse().ok()?;
    let millis = if fraction.len() > 2 {
        value
    } else {
        value * 10
    };
    Some(
        minutes
            .wrapping_mul(60)
            .wrapping_add(seconds)
            .wrapping_mul(1000)
            .wrapping_add(millis),
    )
}

fn ticks(milliseconds: i32) -> i64 {
    i64::from(milliseconds) * TICKS_PER_MILLISECOND
}

/// UTF-16 length, as .NET's `string.Length`.
fn utf16_len(text: &str) -> i32 {
    i32::try_from(text.encode_utf16().count()).unwrap_or(i32::MAX)
}

/// `LrcTimedTextUtils.TimedTextToObject`: the text without word tags and
/// the time tags of its parts, the first part timed by the line's start.
fn timed_text(raw: &str, line_start: i32) -> Option<(String, BTreeMap<TextIndex, i32>)> {
    let mut tags = BTreeMap::new();
    if raw.trim().is_empty() {
        return Some((String::new(), tags));
    }
    let mut text = String::new();
    let mut last_time = line_start;
    let mut insert_space = false;
    let mut part_open = false;
    let mut end_of_last = 0;
    for found in WORD_TAG.captures_iter(raw) {
        let whole = found.get(0).expect("a match has its whole text");
        let part = &raw[end_of_last..whole.start()];
        if part.trim().is_empty() {
            if part_open && !text.is_empty() {
                end_part(&mut tags, &text, last_time);
            }
            part_open = false;
        } else {
            insert_space = add_part(&mut text, &mut tags, part, last_time, insert_space);
            part_open = true;
        }
        last_time = milliseconds(&found)?;
        end_of_last = whole.end();
    }
    if end_of_last == 0 {
        return Some((raw.to_owned(), tags));
    }
    let rest = &raw[end_of_last..];
    if !rest.trim().is_empty() {
        add_part(&mut text, &mut tags, rest, last_time, insert_space);
    } else if !text.is_empty() {
        end_part(&mut tags, &text, last_time);
    }
    Some((text, tags))
}

/// Appends a part, trimmed, after a space where the text before ended or
/// the part starts with whitespace; whether the next part needs one.
fn add_part(
    text: &mut String,
    tags: &mut BTreeMap<TextIndex, i32>,
    part: &str,
    time: i32,
    insert_space: bool,
) -> bool {
    if !text.is_empty() && (insert_space || part.starts_with(char::is_whitespace)) {
        text.push(' ');
    }
    let start = TextIndex {
        index: utf16_len(text),
        state: IndexState::Start,
    };
    tags.entry(start).or_insert(time);
    text.push_str(part.trim());
    part.ends_with(char::is_whitespace)
}

/// Ends the part before at `time` (on its last character).
fn end_part(tags: &mut BTreeMap<TextIndex, i32>, text: &str, time: i32) {
    let end = TextIndex {
        index: utf16_len(text) - 1,
        state: IndexState::End,
    };
    tags.entry(end).or_insert(time);
}

/// `LrcLyricParser`'s cues of a line: one per non-blank part between its
/// time tags, the last ending at `next_start`.
fn cues(line: &TimedLine, next_start: Option<i64>) -> Vec<LyricCue> {
    let units: Vec<u16> = line.text.encode_utf16().collect();
    let blank = |from: i32, to: i32| {
        let range = usize::try_from(from).ok().zip(usize::try_from(to).ok());
        range
            .and_then(|(from, to)| units.get(from..to))
            .is_none_or(|part| String::from_utf16_lossy(part).trim().is_empty())
    };
    let tags: Vec<(TextIndex, i32)> = line
        .time_tags
        .iter()
        .map(|(key, time)| (*key, *time))
        .collect();
    let mut cues = Vec::new();
    for pair in tags.windows(2) {
        let [(key, time), (next_key, next_time)] = pair else {
            continue;
        };
        let (position, end_position) = (key.position(), next_key.position());
        if !blank(position, end_position) {
            cues.push(LyricCue {
                position,
                end_position,
                start: ticks(*time),
                end: Some(ticks(*next_time)),
            });
        }
    }
    if let Some((key, time)) = tags.last() {
        let position = key.position();
        let length = i32::try_from(units.len()).unwrap_or(i32::MAX);
        if !blank(position, length) {
            cues.push(LyricCue {
                position,
                end_position: length,
                start: ticks(*time),
                end: next_start,
            });
        }
    }
    cues
}

#[cfg(test)]
mod tests {
    use crate::lyrics::LyricCue;
    use crate::lyrics::LyricLine;

    const SECOND: i64 = 10_000_000;

    fn line(text: &str, start: i64, cues: Vec<LyricCue>) -> LyricLine {
        LyricLine {
            text: text.to_owned(),
            start: Some(start),
            cues: Some(cues),
        }
    }

    #[test]
    fn timed_lines_are_sorted_and_repeated() {
        let lyrics = super::parse(
            "[ar:Someone]\n[offset:+500]\n\n[00:05.00][00:01.50] Chorus \r\n[00:03.123]Verse\n[01:00.00]",
        )
        .expect("lrc");
        assert_eq!(
            lyrics.lines,
            [
                line("Chorus", 15 * SECOND / 10, Vec::new()),
                line("Verse", 3_123 * 10_000, Vec::new()),
                line("Chorus", 5 * SECOND, Vec::new()),
                line("", 60 * SECOND, Vec::new()),
            ]
        );
    }

    #[test]
    fn word_tags_become_cues() {
        let lyrics = super::parse(
            "[00:01.00]<00:01.00>Hel<00:01.50>lo <00:02.00>world<00:02.50>\n[00:03.00]Hello <00:04.00>world\n[00:06.00]Next",
        )
        .expect("lrc");
        let cue = |position, end_position, start, end| LyricCue {
            position,
            end_position,
            start,
            end,
        };
        assert_eq!(
            lyrics.lines[0],
            line(
                "Hello world",
                SECOND,
                vec![
                    cue(0, 3, SECOND, Some(15 * SECOND / 10)),
                    cue(3, 6, 15 * SECOND / 10, Some(2 * SECOND)),
                    cue(6, 11, 2 * SECOND, Some(25 * SECOND / 10)),
                ]
            ),
            "the end tag closes the last word"
        );
        assert_eq!(
            lyrics.lines[1],
            line(
                "Hello world",
                3 * SECOND,
                vec![
                    cue(0, 6, 3 * SECOND, Some(4 * SECOND)),
                    cue(6, 11, 4 * SECOND, Some(6 * SECOND)),
                ]
            ),
            "the last word ends where the next line starts"
        );
    }

    #[test]
    fn positions_count_utf16_units() {
        let lyrics = super::parse("[00:01.00]🎵<00:02.00>la").expect("lrc");
        let cues = lyrics.lines[0].cues.as_deref().expect("cues");
        assert_eq!((cues[1].position, cues[1].end_position), (2, 4), "{cues:?}");
    }

    #[test]
    fn several_start_times_keep_word_tags_as_text() {
        let lyrics = super::parse("[00:01.00][00:02.00]a<00:01.50>b").expect("lrc");
        assert_eq!(lyrics.lines[0].text, "a<00:01.50>b");
    }

    #[test]
    fn no_timed_line_or_a_huge_minute_is_no_lrc() {
        assert_eq!(super::parse("[ti:Song]\nWords"), None);
        assert_eq!(super::parse("[99999999999:00.00]Words"), None);
    }
}
