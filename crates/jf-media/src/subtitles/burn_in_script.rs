//! `BurnInScript`: a text subtitle file as the ASS script ffmpeg's
//! `subtitles=` filter gives libass when Jellyfin burns it in (ADR 0058):
//! ASS and SSA as they are; SubRip and WebVTT through libavformat's
//! demuxer and libavcodec's decoder (`srtdec.c`, `webvttdec.c`) under
//! libavcodec's default header (`ff_ass_subtitle_header_default`: 384x288,
//! Arial 16, white with a black outline), times in milliseconds as libass
//! receives them. Other formats are left to ffmpeg.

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

/// A burn-in script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnInScript {
    text: String,
}

impl BurnInScript {
    /// The script for a file of `format` (its extension or codec),
    /// decoded with `charset` (a sidecar's `charenc`) when given; `None`
    /// for formats ffmpeg has to convert.
    #[must_use]
    pub fn from_file(bytes: &[u8], format: &str, charset: Option<&str>) -> Option<Self> {
        let text = text_reader::decode(bytes, charset);
        let lower = format.to_ascii_lowercase();
        let mut script = DEFAULT_HEADER.to_owned();
        match lower.as_str() {
            "ass" | "ssa" => return Some(Self { text }),
            "srt" | "subrip" => {
                for packet in subrip_demuxer::read(&text) {
                    push_dialogue(&mut script, &packet, &subrip_text(&packet));
                }
            }
            "vtt" | "webvtt" => {
                for packet in webvtt_demuxer::read(&text) {
                    if packet.text.is_empty() {
                        continue;
                    }
                    let event = text_decoders::webvtt_event(packet.text.as_bytes());
                    push_dialogue(&mut script, &packet, &String::from_utf8_lossy(&event));
                }
            }
            _ => return None,
        }
        Some(Self { text: script })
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

    /// The script's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// Appends `packet`'s dialogue line with `text` (none when it ends
/// before it starts).
fn push_dialogue(script: &mut String, packet: &TextPacket, text: &str) {
    use std::fmt::Write;
    if packet.duration_ms < 0 {
        return;
    }
    let start = time(packet.start_ms);
    let end = time(packet.start_ms + packet.duration_ms);
    writeln!(script, "Dialogue: 0,{start},{end},Default,,0,0,0,,{text}")
        .expect("writing to a String cannot fail");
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

/// `h:mm:ss.mmm`.
fn time(milliseconds: i64) -> String {
    let milliseconds = milliseconds.max(0);
    format!(
        "{}:{:02}:{:02}.{:03}",
        milliseconds / 3_600_000,
        milliseconds / 60_000 % 60,
        milliseconds / 1000 % 60,
        milliseconds % 1000
    )
}
