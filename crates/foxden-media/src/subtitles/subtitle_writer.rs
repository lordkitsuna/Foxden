//! `SubtitleWriter`: Jellyfin's subtitle writers (`SrtWriter`,
//! `VttWriter`, `AssWriter`, `SsaWriter`, `TtmlWriter`, `JsonWriter`).
//! The text formats start with a UTF-8 byte order mark (`StreamWriter`
//! with `Encoding.UTF8`) and end lines in `\n` (Jellyfin on Linux).

use std::fmt::Write;

use crate::subtitles::subtitle_track::SubtitleEvent;
use crate::subtitles::subtitle_track::SubtitleTrack;

const BOM: &str = "\u{FEFF}";
const TICKS_PER_MILLISECOND: i64 = 10_000;

/// An output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleWriter {
    Ass,
    Json,
    Srt,
    Ssa,
    Vtt,
    Ttml,
}

impl SubtitleWriter {
    /// `TryGetWriter`: the writer for a format name, any case.
    #[must_use]
    pub fn from_format(format: &str) -> Option<Self> {
        let lower = format.to_ascii_lowercase();
        match lower.as_str() {
            "ass" => Some(Self::Ass),
            "json" => Some(Self::Json),
            "srt" | "subrip" => Some(Self::Srt),
            "ssa" => Some(Self::Ssa),
            "vtt" | "webvtt" => Some(Self::Vtt),
            "ttml" => Some(Self::Ttml),
            _ => None,
        }
    }

    /// The file's bytes.
    #[must_use]
    pub fn write(self, track: &SubtitleTrack) -> Vec<u8> {
        let text = match self {
            Self::Srt => srt(track),
            Self::Vtt => vtt(track),
            Self::Ass => substation(track, &ASS_HEADER),
            Self::Ssa => substation(track, &SSA_HEADER),
            Self::Ttml => ttml(track),
            Self::Json => return json(track).into_bytes(),
        };
        format!("{BOM}{text}").into_bytes()
    }
}

/// A time's `hh`, `mm`, `ss` and milliseconds as `TimeSpan` custom
/// formats print them: absolute values, hours within a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clock {
    hours: u64,
    minutes: u64,
    seconds: u64,
    milliseconds: u64,
}

impl Clock {
    fn of(ticks: i64) -> Self {
        let ticks = ticks.unsigned_abs();
        let milliseconds_total = ticks / 10_000;
        Self {
            hours: milliseconds_total / 3_600_000 % 24,
            minutes: milliseconds_total / 60_000 % 60,
            seconds: milliseconds_total / 1000 % 60,
            milliseconds: milliseconds_total % 1000,
        }
    }

    /// `hh\:mm\:ss` and the millisecond `separator` and `fff`.
    fn with_milliseconds(self, separator: char) -> String {
        let Self {
            hours,
            minutes,
            seconds,
            milliseconds,
        } = self;
        format!("{hours:02}:{minutes:02}:{seconds:02}{separator}{milliseconds:03}")
    }

    /// `hh\:mm\:ss\.ff` (hundredths, truncated).
    fn with_hundredths(self) -> String {
        let Self {
            hours,
            minutes,
            seconds,
            milliseconds,
        } = self;
        let hundredths = milliseconds / 10;
        format!("{hours:02}:{minutes:02}:{seconds:02}.{hundredths:02}")
    }
}

/// `\n` or `\N` written out (the escaped line break of ASS text).
fn without_escaped_breaks(text: &str, replacement: &str) -> String {
    text.replace("\\n", replacement).replace("\\N", replacement)
}

fn srt(track: &SubtitleTrack) -> String {
    let mut text = String::new();
    for (position, event) in track.events.iter().enumerate() {
        let start = Clock::of(event.start_ticks).with_milliseconds(',');
        let end = Clock::of(event.end_ticks).with_milliseconds(',');
        let body = without_escaped_breaks(&event.text, " ");
        let _ = write!(text, "{}\n{start} --> {end}\n{body}\n\n", position + 1);
    }
    text
}

fn vtt(track: &SubtitleTrack) -> String {
    let mut text = String::from(
        "WEBVTT\n\nRegion: id:subtitle width:80% lines:3 regionanchor:50%,100% viewportanchor:50%,90%\n\n",
    );
    for event in &track.events {
        let start = event.start_ticks;
        // Start and end must differ and follow each other (compared in
        // whole milliseconds as `TotalMilliseconds`).
        let end = if event.end_ticks <= start {
            start + TICKS_PER_MILLISECOND
        } else {
            event.end_ticks
        };
        let start_text = Clock::of(start).with_milliseconds('.');
        let end_text = Clock::of(end).with_milliseconds('.');
        let body = without_escaped_breaks(&event.text, " ");
        let _ = write!(
            text,
            "{start_text} --> {end_text} region:subtitle line:90%\n{body}\n\n"
        );
    }
    text
}

/// The script header of an ASS or SSA file up to the events' format line.
const ASS_HEADER: [&str; 10] = [
    "[Script Info]",
    "Title: Jellyfin transcoded ASS subtitle",
    "ScriptType: v4.00+",
    "",
    "[V4+ Styles]",
    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
    "Style: Default,Arial,20,&H00FFFFFF,&H00FFFFFF,&H19333333,&H910E0807,0,0,0,0,100,100,0,0,0,1,0,2,10,10,10,1",
    "",
    "[Events]",
    "Format: Layer, Start, End, Style, Text",
];

const SSA_HEADER: [&str; 10] = [
    "[Script Info]",
    "Title: Jellyfin transcoded SSA subtitle",
    "ScriptType: v4.00",
    "",
    "[V4 Styles]",
    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding",
    "Style: Default,Arial,20,&H00FFFFFF,&H00FFFFFF,&H19333333,&H19333333,0,0,0,1,0,2,10,10,10,0,1",
    "",
    "[Events]",
    "Format: Layer, Start, End, Style, Text",
];

/// `AssWriter` and `SsaWriter`: one `Dialogue` line per event, line breaks
/// as `\n`.
fn substation(track: &SubtitleTrack, header: &[&str]) -> String {
    let mut text = String::new();
    for line in header {
        text.push_str(line);
        text.push('\n');
    }
    for event in &track.events {
        let start = Clock::of(event.start_ticks).with_hundredths();
        let end = Clock::of(event.end_ticks).with_hundredths();
        let body = event.text.replace('\n', "\\n");
        let _ = writeln!(text, "Dialogue: 0,{start},{end},Default,{body}");
    }
    text
}

fn ttml(track: &SubtitleTrack) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:tts=\"http://www.w3.org/2006/04/ttaf1#styling\" lang=\"no\">\n\
         <head>\n<styling>\n\
         <style id=\"italic\" tts:fontStyle=\"italic\" />\n\
         <style id=\"left\" tts:textAlign=\"left\" />\n\
         <style id=\"center\" tts:textAlign=\"center\" />\n\
         <style id=\"right\" tts:textAlign=\"right\" />\n\
         </styling>\n</head>\n<body>\n<div>\n",
    );
    for event in &track.events {
        let body = without_escaped_breaks(&ttml_text(&event.text), "<br/>");
        let duration = event.end_ticks - event.start_ticks;
        let _ = writeln!(
            text,
            "<p begin=\"{}\" dur=\"{duration}\">{body}</p>",
            event.start_ticks
        );
    }
    text.push_str("</div>\n</body>\n</tt>\n");
    text
}

/// Cue text as TTML character data. Jellyfin writes the text as it is,
/// so markup in a subtitle file became markup of the answer, which a
/// browser shows as an XML page of the server's origin (scripts in the
/// XHTML namespace run there). Everything is escaped here, except `<i>`
/// and `</i>`, which become spans of the header's `italic` style, kept
/// balanced so the document stays well formed.
fn ttml_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    let mut open_italics = 0_usize;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest
            .get(..3)
            .is_some_and(|tag| tag.eq_ignore_ascii_case("<i>"))
        {
            escaped.push_str("<span style=\"italic\">");
            open_italics += 1;
            rest = &rest[3..];
            continue;
        }
        if rest
            .get(..4)
            .is_some_and(|tag| tag.eq_ignore_ascii_case("</i>"))
        {
            if open_italics > 0 {
                escaped.push_str("</span>");
                open_italics -= 1;
            }
            rest = &rest[4..];
            continue;
        }
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            other => escaped.push(other),
        }
        rest = &rest[c.len_utf8()..];
    }
    for _ in 0..open_italics {
        escaped.push_str("</span>");
    }
    escaped
}

/// `JsonWriter` (`Utf8JsonWriter` with the default encoder).
fn json(track: &SubtitleTrack) -> String {
    let mut text = String::from("{\"TrackEvents\":[");
    for (position, event) in track.events.iter().enumerate() {
        if position > 0 {
            text.push(',');
        }
        json_event(&mut text, event);
    }
    text.push_str("]}");
    text
}

fn json_event(text: &mut String, event: &SubtitleEvent) {
    let _ = write!(
        text,
        "{{\"Id\":\"{}\",\"Text\":\"{}\",\"StartPositionTicks\":{},\"EndPositionTicks\":{}}}",
        json_escaped(&event.id),
        json_escaped(&event.text),
        event.start_ticks,
        event.end_ticks
    );
}

/// `JavaScriptEncoder.Default`: printable ASCII except the HTML-sensitive
/// characters stays; `\b \t \n \f \r \\` take their short escapes; the
/// rest (non-ASCII as UTF-16 units) becomes `\uXXXX`.
fn json_escaped(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\u{8}' => escaped.push_str("\\b"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\u{C}' => escaped.push_str("\\f"),
            '\r' => escaped.push_str("\\r"),
            '\\' => escaped.push_str("\\\\"),
            ' '..='~' if !matches!(c, '"' | '&' | '\'' | '+' | '<' | '>' | '`') => escaped.push(c),
            other => {
                let mut units = [0_u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    let _ = write!(escaped, "\\u{unit:04X}");
                }
            }
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::SubtitleWriter;
    use super::ttml_text;
    use crate::subtitles::subtitle_track::SubtitleEvent;
    use crate::subtitles::subtitle_track::SubtitleTrack;

    fn track() -> SubtitleTrack {
        SubtitleTrack {
            events: vec![
                SubtitleEvent {
                    id: "1".to_owned(),
                    text: "Senator, we're\nmaking \\N<i>it</i>".to_owned(),
                    start_ticks: 1_374_400_000,
                    end_ticks: 1_403_750_000,
                },
                SubtitleEvent {
                    id: "2".to_owned(),
                    text: "é".to_owned(),
                    start_ticks: 900_000_000_000,
                    end_ticks: 900_000_000_000,
                },
            ],
        }
    }

    fn written(writer: SubtitleWriter) -> String {
        String::from_utf8(writer.write(&track())).expect("UTF-8")
    }

    #[test]
    fn srt_and_vtt() {
        assert_eq!(
            written(SubtitleWriter::Srt),
            "\u{FEFF}1\n00:02:17,440 --> 00:02:20,375\nSenator, we're\nmaking  <i>it</i>\n\n\
             2\n01:00:00,000 --> 01:00:00,000\né\n\n",
            "25 hours print as 01"
        );
        let vtt = written(SubtitleWriter::Vtt);
        assert!(
            vtt.ends_with("01:00:00.000 --> 01:00:00.001 region:subtitle line:90%\né\n\n"),
            "an empty cue lasts a millisecond: {vtt}"
        );
    }

    #[test]
    fn substation_ttml_json() {
        let ass = written(SubtitleWriter::Ass);
        assert!(
            ass.contains("\nDialogue: 0,00:02:17.44,00:02:20.37,Default,Senator, we're\\nmaking \\N<i>it</i>\n"),
            "{ass}"
        );
        let ttml = written(SubtitleWriter::Ttml);
        assert!(
            ttml.contains("<p begin=\"1374400000\" dur=\"29350000\">Senator, we're\nmaking <br/><span style=\"italic\">it</span></p>\n"),
            "{ttml}"
        );
        assert_eq!(
            String::from_utf8(SubtitleWriter::Json.write(&track())).expect("UTF-8"),
            "{\"TrackEvents\":[{\"Id\":\"1\",\"Text\":\"Senator, we\\u0027re\\nmaking \\\\N\\u003Ci\\u003Eit\\u003C/i\\u003E\",\
             \"StartPositionTicks\":1374400000,\"EndPositionTicks\":1403750000},\
             {\"Id\":\"2\",\"Text\":\"\\u00E9\",\"StartPositionTicks\":900000000000,\"EndPositionTicks\":900000000000}]}"
        );
        assert_eq!(
            SubtitleWriter::from_format("WebVTT"),
            Some(SubtitleWriter::Vtt)
        );
        assert_eq!(SubtitleWriter::from_format("pgssub"), None);
    }

    #[test]
    fn ttml_cue_text_cannot_become_markup() {
        assert_eq!(
            ttml_text(
                "<html:script xmlns:html=\"http://www.w3.org/1999/xhtml\">alert(1)</html:script> & <b>"
            ),
            "&lt;html:script xmlns:html=\"http://www.w3.org/1999/xhtml\"&gt;alert(1)\
             &lt;/html:script&gt; &amp; &lt;b&gt;"
        );
        assert_eq!(
            ttml_text("</I>a <I>b<i>c</i> é"),
            "a <span style=\"italic\">b<span style=\"italic\">c</span> é</span>",
            "italics stay balanced"
        );
    }
}
