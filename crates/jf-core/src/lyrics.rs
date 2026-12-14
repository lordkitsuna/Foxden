//! `Lyrics`: a lyrics file read as Jellyfin 10.11 reads it
//! (`LyricManager`: `LrcLyricParser`, then `TxtLyricParser`). An `.lrc` or
//! `.elrc` file with timed lines is synchronized lyrics; one without, and
//! a `.txt` file, are plain lines.

use std::path::Path;

use crate::lrc_lyrics;

/// Parsed lyrics (`LyricDto.Lyrics`; Jellyfin's own parsers set no
/// metadata).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

/// One line (`LyricLine`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LyricLine {
    pub text: String,
    /// When it starts, in ticks (synchronized lyrics only).
    pub start: Option<i64>,
    /// Its timed words (synchronized lyrics: empty without word tags).
    pub cues: Option<Vec<LyricCue>>,
}

/// A timed part of a line (`LyricLineCue`): positions count UTF-16 code
/// units of the text, as .NET strings do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LyricCue {
    pub position: i32,
    pub end_position: i32,
    /// In ticks.
    pub start: i64,
    /// In ticks; the next line's start for a line's last cue.
    pub end: Option<i64>,
}

impl Lyrics {
    /// The lyrics in `content`, read by the extension of `file_name`
    /// (`lrc`, `elrc` or `txt`, any case); `None` for another extension.
    #[must_use]
    pub fn parse(file_name: &str, content: &str) -> Option<Self> {
        let extension = Path::new(file_name)
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase();
        let synchronized = matches!(extension.as_str(), "lrc" | "elrc");
        if synchronized && let Some(lyrics) = lrc_lyrics::parse(content) {
            return Some(lyrics);
        }
        (synchronized || extension == "txt").then(|| Self::from_text(content))
    }

    /// `TxtLyricParser`: every line (blank ones too), trimmed, untimed.
    #[must_use]
    pub fn from_text(content: &str) -> Self {
        let mut lines = Vec::new();
        for line in split_lines(content) {
            lines.push(LyricLine {
                text: line.trim().to_owned(),
                start: None,
                cues: None,
            });
        }
        Self { lines }
    }
}

/// The lines of `content`, split at `\r\n`, `\r` and `\n`.
pub(crate) fn split_lines(content: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = content;
    while let Some(at) = rest.find(['\r', '\n']) {
        lines.push(&rest[..at]);
        let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + skip..];
    }
    lines.push(rest);
    lines
}

#[cfg(test)]
mod tests {
    use super::LyricLine;
    use super::Lyrics;

    fn plain(text: &str) -> LyricLine {
        LyricLine {
            text: text.to_owned(),
            start: None,
            cues: None,
        }
    }

    #[test]
    fn text_files_keep_every_line() {
        let lyrics = Lyrics::parse("song.TXT", " One \r\n\r\nTwo\rThree\n").expect("text");
        assert_eq!(
            lyrics.lines,
            [
                plain("One"),
                plain(""),
                plain("Two"),
                plain("Three"),
                plain("")
            ]
        );
    }

    #[test]
    fn untimed_lrc_files_are_plain_lines() {
        let lyrics = Lyrics::parse("song.lrc", "[ar:Someone]\nWords").expect("text");
        assert_eq!(lyrics.lines, [plain("[ar:Someone]"), plain("Words")]);
    }

    #[test]
    fn other_files_are_no_lyrics() {
        assert_eq!(
            Lyrics::parse("song.srt", "1\n00:00:01,000 --> 00:00:02,000"),
            None
        );
        assert_eq!(Lyrics::parse("song", "Words"), None);
    }
}
