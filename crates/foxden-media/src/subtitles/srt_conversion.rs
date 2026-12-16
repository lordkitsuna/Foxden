//! `SrtConversion`: ffmpeg's `-c:s srt` path for one text track (decoder
//! to ASS events, `srt` encoder, `srt` muxer), with the timing the ffmpeg
//! CLI gives the packets: the decoder's `pts` in microseconds, its
//! duration in whole milliseconds (`end_display_time`, zero without a
//! packet duration), both rounded to the muxer's milliseconds.

use crate::subtitles::mov_text_decoder::MovTextDecoder;
use crate::subtitles::srt_encoder::HeaderStyle;
use crate::subtitles::srt_encoder::SrtEncoder;
use crate::subtitles::srt_muxer::SrtMuxer;
use crate::subtitles::text_decoders;

/// Bytes before the `tx3g` fields in a sample entry (size, type,
/// reserved, data reference), which ffmpeg leaves out of the extradata.
const SAMPLE_ENTRY_HEAD: usize = 16;

/// A track's decoder.
#[derive(Debug, Clone)]
enum Decoder {
    Text,
    /// WebVTT; from Matroska the blocks hold `identifier\nsettings\ntext`.
    WebVtt {
        matroska: bool,
    },
    MovText(MovTextDecoder),
}

/// One converted track.
#[derive(Debug)]
pub struct SrtConversion {
    decoder: Decoder,
    encoder: SrtEncoder,
    muxer: SrtMuxer,
}

/// A decoded packet's timing, in ffmpeg's units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventTiming {
    /// `AVSubtitle.pts` in microseconds; `None` is dropped ("Subtitle
    /// packets must have a pts").
    pub pts_micros: Option<i64>,
    /// `end_display_time` in milliseconds.
    pub duration_millis: i64,
}

impl SrtConversion {
    /// The conversion of a track of `codec` with its codec private data,
    /// read from a Matroska file when `matroska`; `None` for codecs not
    /// converted natively.
    #[must_use]
    pub fn new(codec: &str, codec_private: &[u8], matroska: bool) -> Option<Self> {
        let lower = codec.to_ascii_lowercase();
        let decoder = match lower.as_str() {
            "text" => Decoder::Text,
            "webvtt" => Decoder::WebVtt { matroska },
            "mov_text" => Decoder::MovText(MovTextDecoder::new(
                codec_private.get(SAMPLE_ENTRY_HEAD..).unwrap_or_default(),
            )),
            _ => return None,
        };
        let header = match &decoder {
            Decoder::MovText(mov_text) => mov_text.header_style(),
            Decoder::Text | Decoder::WebVtt { .. } => HeaderStyle::default_header(),
        };
        Some(Self {
            decoder,
            encoder: SrtEncoder::new(header.to_style()),
            muxer: SrtMuxer::new(),
        })
    }

    /// One packet: decoded, checked (ffmpeg drops events that are not
    /// valid UTF-8), encoded and muxed.
    pub fn write(&mut self, timing: EventTiming, data: &[u8]) {
        let event = match &self.decoder {
            Decoder::Text => text_decoders::text_event(data),
            Decoder::WebVtt { matroska } => {
                let text = if *matroska {
                    matroska_webvtt_text(data)
                } else {
                    Some(data)
                };
                text.filter(|text| !text.is_empty())
                    .map(text_decoders::webvtt_event)
            }
            Decoder::MovText(decoder) => decoder.decode(data).ok().flatten(),
        };
        let Some(event) = event else {
            return;
        };
        let event = event.split(|byte| *byte == 0).next().unwrap_or_default();
        let valid = std::str::from_utf8(event).is_ok_and(|text| !text.contains('\u{FFFE}'));
        if !valid {
            return;
        }
        let Some(pts) = timing.pts_micros else {
            return;
        };
        let encoded = self.encoder.encode(dialog_text(event));
        let start = round_to_millis(pts);
        self.muxer
            .write_packet(Some(start), timing.duration_millis, &encoded);
    }

    /// The `.srt` file.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.muxer.into_bytes()
    }
}

/// `matroska_parse_webvtt`: the cue text after the identifier and
/// settings lines, without trailing line breaks; `None` for a block ffmpeg
/// rejects (no such lines, or no text).
fn matroska_webvtt_text(data: &[u8]) -> Option<&[u8]> {
    let mut rest = data;
    for _ in 0..2 {
        let line_end = rest.iter().position(|byte| matches!(byte, b'\r' | b'\n'))?;
        let mut after = line_end;
        if rest[after] == b'\r' {
            after += 1;
        }
        if rest.get(after) != Some(&b'\n') {
            return None;
        }
        rest = &rest[after + 1..];
    }
    let text_len = rest.len()
        - rest
            .iter()
            .rev()
            .take_while(|byte| matches!(byte, b'\r' | b'\n'))
            .count();
    (text_len > 0).then(|| &rest[..text_len])
}

/// The `Text` field `ass_split` reads back from the dialogue line: leading
/// spaces skipped, cut at the first line break.
fn dialog_text(event: &[u8]) -> &[u8] {
    let start = event.iter().take_while(|byte| **byte == b' ').count();
    let rest = &event[start..];
    let end = rest
        .iter()
        .position(|byte| matches!(byte, b'\r' | b'\n'))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// Microseconds to milliseconds, rounded to the nearest (halves away from
/// zero).
fn round_to_millis(micros: i64) -> i64 {
    let (quotient, remainder) = (micros / 1000, micros % 1000);
    if remainder.abs() * 2 >= 1000 {
        quotient + micros.signum()
    } else {
        quotient
    }
}

#[cfg(test)]
mod tests {
    use super::EventTiming;
    use super::SrtConversion;

    #[test]
    fn matroska_webvtt_blocks() {
        let mut conversion = SrtConversion::new("webvtt", &[], true).expect("converted");
        let timing = EventTiming {
            pts_micros: Some(0),
            duration_millis: 10,
        };
        conversion.write(timing, b"cue-1\r\nline:10%\r\nText\r\n\n");
        conversion.write(timing, b"no settings line");
        conversion.write(timing, b"\n\n\r\n");
        assert_eq!(
            String::from_utf8(conversion.into_bytes()).expect("UTF-8"),
            "1\n00:00:00,000 --> 00:00:00,010\nText\n\n",
            "identifier and settings dropped; blocks without text rejected"
        );
    }

    #[test]
    fn webvtt_to_srt() {
        let mut conversion = SrtConversion::new("webvtt", &[], false).expect("converted");
        let timing = |pts: i64, duration: i64| EventTiming {
            pts_micros: Some(pts),
            duration_millis: duration,
        };
        conversion.write(timing(250_000, 650), b"<i>One</i> &amp; two");
        conversion.write(timing(1_000_499, 600), b"  Three\nsecond line");
        conversion.write(timing(2_000_000, 0), b"bad \xFF");
        assert_eq!(
            String::from_utf8(conversion.into_bytes()).expect("UTF-8"),
            "1\n00:00:00,250 --> 00:00:00,900\n<i>One</i> & two\n\n\
             2\n00:00:01,000 --> 00:00:01,600\nThree\r\nsecond line\n\n"
        );
    }
}
