//! `embedded_lyrics`: the lyrics Jellyfin extracts to an `.lrc` file
//! (`AudioFileProber`): the first synchronized lyrics as LRC, else the
//! first plain text; SRT text is never used. Text is classified like ATL's
//! `LyricsInfo.Parse`.

use crate::metadata::audio_tags::tag_data::LyricsSource;
use crate::metadata::audio_tags::tag_data::SyncedLine;

/// Lyrics as ATL classifies them.
enum Lyrics {
    Synchronized {
        metadata: Vec<LrcTag>,
        lines: Vec<SyncedLine>,
    },
    Unsynchronized(String),
    Srt,
}

/// An LRC `[key:value]` line.
struct LrcTag {
    key: String,
    value: String,
}

/// The lyrics to extract: LRC text for synchronized lyrics, else plain
/// text.
#[must_use]
pub fn embedded_lyrics(sources: &[LyricsSource]) -> Option<String> {
    let mut classified = Vec::new();
    for source in sources {
        classified.push(match source {
            LyricsSource::Text(text) => parse(text),
            LyricsSource::Synchronized(lines) => Lyrics::Synchronized {
                metadata: Vec::new(),
                lines: lines.clone(),
            },
        });
    }
    let synchronized = classified.iter().find_map(|lyrics| match lyrics {
        Lyrics::Synchronized { metadata, lines } => Some(to_lrc(metadata, lines)),
        _ => None,
    });
    let chosen = synchronized.or_else(|| {
        classified.into_iter().find_map(|lyrics| match lyrics {
            Lyrics::Unsynchronized(text) => Some(text),
            _ => None,
        })
    });
    // Blank lyrics are not saved (and do not fall back to the others).
    chosen.filter(|text| !text.trim().is_empty())
}

/// `LyricsInfo.Parse`: LRC when it has "[0" and parses, SRT when it has
/// "--> 0", otherwise plain text. (LRC A2 beats are kept as plain line
/// text.)
fn parse(text: &str) -> Lyrics {
    if text.contains("[0")
        && let Some(lyrics) = parse_lrc(text)
    {
        return lyrics;
    }
    if text.contains("--> 0") || text.contains("-->0") {
        return Lyrics::Srt;
    }
    Lyrics::Unsynchronized(text.to_owned())
}

/// `ParseLRC`; `None` where .NET would throw on a bad timestamp.
fn parse_lrc(text: &str) -> Option<Lyrics> {
    let mut joined: Vec<String> = Vec::new();
    for line in text.split('\n').map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            joined.push(line.to_owned());
        } else if let Some(previous) = joined.last_mut() {
            previous.push_str(line);
        }
    }
    let mut metadata = Vec::new();
    let mut lines = Vec::new();
    for line in &joined {
        let Some(end) = line.find(']') else { continue };
        if end == line.len() - 1 {
            if let Some(colon) = line.find(':') {
                let key = line[1..colon].trim().to_owned();
                let value = line
                    .get(colon + 1..end)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                metadata.retain(|tag: &LrcTag| tag.key != key);
                metadata.push(LrcTag { key, value });
            }
            continue;
        }
        lines.push(SyncedLine {
            milliseconds: timecode_ms(&line[1..end])?,
            text: line[end + 1..].trim().to_owned(),
        });
    }
    Some(Lyrics::Synchronized { metadata, lines })
}

/// `DecodeTimecodeToMs`: `[[d]h:]m:s[.fff|,fff]`, two fraction digits as
/// centiseconds; no colon is -1, which wraps like .NET's cast.
fn timecode_ms(code: &str) -> Option<u32> {
    if !code.contains(':') {
        return Some(u32::MAX);
    }
    let mut parts: Vec<&str> = code.split(':').collect();
    let last = parts.pop()?;
    let (seconds, fraction) = match last.split_once(['.', ',']) {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (last, None),
    };
    let parse = |text: &str| text.trim().parse::<i64>().ok();
    let mut milliseconds = match fraction {
        Some(fraction) if fraction.len() == 2 => parse(fraction)? * 10,
        Some(fraction) => parse(fraction)?,
        None => 0,
    };
    milliseconds += parse(seconds)? * 1000;
    milliseconds += parse(parts.pop()?)? * 60_000;
    if let Some(hours) = parts.pop() {
        match hours.split_once('d') {
            Some((days, hours)) => {
                milliseconds += parse(days)? * 86_400_000 + parse(hours)? * 3_600_000
            }
            None => milliseconds += parse(hours)? * 3_600_000,
        }
    }
    u32::try_from(milliseconds).ok()
}

/// `FormatSynchToLRC`: metadata lines, a blank line, then
/// `[mm:ss.xx]text` lines.
fn to_lrc(metadata: &[LrcTag], lines: &[SyncedLine]) -> String {
    let mut text = String::new();
    for tag in metadata {
        text.push_str(&format!("[{}:{}]\n", tag.key, tag.value));
    }
    if !lines.is_empty() {
        text.push('\n');
    }
    for line in lines {
        let milliseconds = u64::from(line.milliseconds);
        let seconds = milliseconds / 1000;
        let hundredths = (milliseconds - seconds * 1000 + 5) / 10;
        text.push_str(&format!(
            "[{:02}:{:02}.{hundredths:02}]{}\n",
            seconds / 60,
            seconds % 60,
            line.text
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchronized_first_then_text() {
        let plain = LyricsSource::Text("Just words".to_owned());
        let lrc = LyricsSource::Text("[ar:Me]\n[00:01.50]Hello\nworld\n[01:02.345]Bye".to_owned());
        assert_eq!(
            embedded_lyrics(&[plain.clone(), lrc]).as_deref(),
            Some("[ar:Me]\n\n[00:01.50]Helloworld\n[01:02.35]Bye\n")
        );
        let srt = LyricsSource::Text("1\n00:00:01,000 --> 00:00:02,000\nHi".to_owned());
        assert_eq!(
            embedded_lyrics(&[srt, plain]).as_deref(),
            Some("Just words"),
            "SRT is skipped"
        );
        let sylt = LyricsSource::Synchronized(vec![SyncedLine {
            milliseconds: 61_000,
            text: "A".to_owned(),
        }]);
        assert_eq!(embedded_lyrics(&[sylt]).as_deref(), Some("\n[01:01.00]A\n"));
        assert_eq!(embedded_lyrics(&[]), None);
    }
}
