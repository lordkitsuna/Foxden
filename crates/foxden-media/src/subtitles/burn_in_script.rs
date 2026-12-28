//! `BurnInScript`: a text subtitle file as the ASS script ffmpeg's
//! `subtitles=` filter gives libass when Jellyfin burns it in (ADR 0058):
//! ASS and SSA as they are; SubRip and WebVTT through libavformat's
//! demuxer and libavcodec's decoder (`srtdec.c`, `webvttdec.c`) under
//! libavcodec's default header (`ff_ass_subtitle_header_default`: 384x288,
//! Arial 16, white with a black outline). Other formats are left to
//! ffmpeg.
//!
//! The filter hands libass each SubRip or WebVTT cue with its times in
//! milliseconds (`ass_process_chunk`), not as a script line: a line's
//! times are read in centiseconds (`h:mm:ss.cc`, libass's
//! `string2timecode`, as foxden-ass reads them too), so the cues are kept
//! beside the script's text with their own times.

use crate::subtitles::html_markup;
use crate::subtitles::subrip_demuxer;
use crate::subtitles::text_decoders;
use crate::subtitles::text_packet::TextBox;
use crate::subtitles::text_packet::TextPacket;
use crate::subtitles::text_reader;
use crate::subtitles::webvtt_demuxer;

/// libavcodec's default script header (`ASS_DEFAULT_*`).
const DEFAULT_HEADER: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 384
PlayResY: 288
ScaledBorderAndShadow: yes
YCbCr Matrix: None

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
";

/// `ASS_DEFAULT_PLAYRESX`/`Y`, and the DVD size SubRip boxes are in.
const PLAY_RES_X: i64 = 384;
const PLAY_RES_Y: i64 = 288;
const BOX_WIDTH: i64 = 720;
const BOX_HEIGHT: i64 = 480;
/// The range of `AVSubtitle.end_display_time` (unsigned 32 bits).
const DISPLAY_TIME_RANGE: i64 = 1 << 32;

/// A burn-in script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnInScript {
    /// An ASS or SSA file as it is, or libavcodec's default header.
    text: String,
    /// A SubRip or WebVTT file's cues, after `text`'s events.
    cues: Vec<BurnInCue>,
}

/// A cue as the `subtitles=` filter hands it to libass: its times and
/// the text of its `Dialogue` (layer 0, style `Default`, no margins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnInCue {
    pub start_ms: i64,
    /// How long it shows, as libavcodec keeps it: an unsigned 32-bit
    /// count of milliseconds (`AVSubtitle.end_display_time`), so the
    /// negative duration of a last cue ending before it starts (the
    /// demuxer's queue fixes only the others) is about 49.7 days, and
    /// the cue shows to the end.
    pub duration_ms: i64,
    /// As the decoder gives it (libass trims its end).
    pub text: String,
}

impl BurnInScript {
    /// The script for a file of `format` (its extension or codec),
    /// decoded with `charset` (a sidecar's `charenc`) when given; `None`
    /// for formats ffmpeg has to convert.
    #[must_use]
    pub fn from_file(bytes: &[u8], format: &str, charset: Option<&str>) -> Option<Self> {
        let text = text_reader::decode(bytes, charset);
        let lower = format.to_ascii_lowercase();
        let mut cues = Vec::new();
        match lower.as_str() {
            "ass" | "ssa" => return Some(Self { text, cues }),
            "srt" | "subrip" => {
                for packet in subrip_demuxer::read(&text) {
                    cues.push(BurnInCue::new(&packet, subrip_text(&packet)));
                }
            }
            "vtt" | "webvtt" => {
                for packet in webvtt_demuxer::read(&text) {
                    if packet.text.is_empty() {
                        continue;
                    }
                    let event = text_decoders::webvtt_event(packet.text.as_bytes());
                    let text = String::from_utf8_lossy(&event).into_owned();
                    cues.push(BurnInCue::new(&packet, text));
                }
            }
            _ => return None,
        }
        Some(Self {
            text: DEFAULT_HEADER.to_owned(),
            cues,
        })
    }

    /// Whether `from_file` reads files of `format` (an extension or a
    /// codec).
    #[must_use]
    pub fn reads(format: &str) -> bool {
        let lower = format.to_ascii_lowercase();
        matches!(
            lower.as_str(),
            "ass" | "ssa" | "srt" | "subrip" | "vtt" | "webvtt"
        )
    }

    /// The script's text: the file itself, or the header of its cues.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The cues shown over the script's own events, in time order.
    #[must_use]
    pub fn cues(&self) -> &[BurnInCue] {
        &self.cues
    }
}

impl BurnInCue {
    /// `packet` with the decoded `text`.
    fn new(packet: &TextPacket, text: String) -> Self {
        Self {
            start_ms: packet.start_ms,
            duration_ms: packet.duration_ms.rem_euclid(DISPLAY_TIME_RANGE),
            text,
        }
    }
}

/// `srt_to_ass`: the text box as a position, then the markup.
fn subrip_text(packet: &TextPacket) -> String {
    let mut text = String::new();
    if let Some(TextBox { x1, x2, y1, y2 }) = packet.text_box
        && x1 >= 0
        && y1 >= 0
    {
        if x2 >= 0 && y2 >= 0 && (x2 != x1 || y2 != y1) && x2 >= x1 && y2 >= y1 {
            let centre_x = x1 + (x2 - x1) / 2;
            let centre_y = y1 + (y2 - y1) / 2;
            let x = centre_x * PLAY_RES_X / BOX_WIDTH;
            let y = centre_y * PLAY_RES_Y / BOX_HEIGHT;
            text = format!("{{\\an5}}{{\\pos({x},{y})}}");
        } else {
            let x = x1 * PLAY_RES_X / BOX_WIDTH;
            let y = y1 * PLAY_RES_Y / BOX_HEIGHT;
            text = format!("{{\\an1}}{{\\pos({x},{y})}}");
        }
    }
    text.push_str(&html_markup::to_ass(&packet.text));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_keep_their_milliseconds() {
        let script = BurnInScript::from_file(
            b"1\n00:00:01,234 --> 00:00:02,005\nfirst\n\n2\n00:00:03,000 --> 00:00:02,500\nlast\n",
            "srt",
            None,
        )
        .expect("SubRip");
        let times: Vec<(i64, i64)> = script
            .cues()
            .iter()
            .map(|cue| (cue.start_ms, cue.duration_ms))
            .collect();
        assert_eq!(
            times,
            vec![(1234, 771), (3000, DISPLAY_TIME_RANGE - 500)],
            "a last cue ending before it starts shows on, as in ffmpeg"
        );
        assert_eq!(script.cues()[0].text, "first");
        assert!(
            !script.as_str().contains("Dialogue:"),
            "the cues are not script lines"
        );
    }
}
