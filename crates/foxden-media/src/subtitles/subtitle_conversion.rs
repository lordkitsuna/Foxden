//! `SubtitleConversion`: what `SubtitleEncoder.GetSubtitles` does with a
//! readable subtitle file for a `Stream.{format}` request (the file as it
//! is when the formats match, else `ConvertSubtitles`: parse,
//! `FilterEvents`, write), and the `X-TIMESTAMP-MAP` header
//! `SubtitleController.GetSubtitle` adds to WebVTT for HLS.

use crate::subtitles::subtitle_error::SubtitleError;
use crate::subtitles::subtitle_parser;
use crate::subtitles::subtitle_writer::SubtitleWriter;
use crate::subtitles::text_lines;

/// The header line `AddVttTimeMap` puts after every `WEBVTT`.
const VTT_TIME_MAP: &str = "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000";

/// A subtitle request's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleConversion {
    /// The requested format (`json` for `js`, as the controller maps it).
    pub format: String,
    pub start_ticks: i64,
    /// 0 for no end.
    pub end_ticks: i64,
    /// `CopyTimestamps`: keep the events' times instead of moving them
    /// back by the start.
    pub preserve_timestamps: bool,
    /// `AddVttTimeMap` (used only for `vtt`).
    pub add_vtt_time_map: bool,
}

impl SubtitleConversion {
    /// The answer for the readable file `bytes` in `input_format`.
    ///
    /// # Errors
    /// The file cannot be parsed or the format has no writer (Jellyfin's
    /// `ArgumentException`).
    pub fn apply(&self, bytes: Vec<u8>, input_format: &str) -> Result<Vec<u8>, SubtitleError> {
        let output = if input_format.eq_ignore_ascii_case(&self.format) {
            bytes
        } else {
            let writer = SubtitleWriter::from_format(&self.format)
                .ok_or_else(|| SubtitleError::UnsupportedOutput(self.format.clone()))?;
            let mut track = subtitle_parser::parse(&bytes, input_format)?;
            track.filter(self.start_ticks, self.end_ticks, self.preserve_timestamps);
            writer.write(&track)
        };
        if self.add_vtt_time_map && self.format.eq_ignore_ascii_case("vtt") {
            // Read back as text (byte order mark dropped) and written as
            // UTF-8 without one.
            let text = text_lines::decode(&output);
            return Ok(text.replace("WEBVTT", VTT_TIME_MAP).into_bytes());
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::SubtitleConversion;

    const SRT: &str = "1\n00:00:01,000 --> 00:00:02,000\nOne\n\n\
                       2\n00:00:05,000 --> 00:00:06,500\nTwo\n\n\
                       3\n00:00:09,000 --> 00:00:10,000\nThree\n\n";

    fn conversion(format: &str) -> SubtitleConversion {
        SubtitleConversion {
            format: format.to_owned(),
            start_ticks: 0,
            end_ticks: 0,
            preserve_timestamps: false,
            add_vtt_time_map: false,
        }
    }

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).expect("UTF-8")
    }

    #[test]
    fn same_format_is_sent_as_it_is() {
        let mut same = conversion("SRT");
        same.start_ticks = 40_000_000;
        let bytes = same.apply(SRT.as_bytes().to_vec(), "srt").expect("raw");
        assert_eq!(text(bytes), SRT, "no filtering for the file as it is");
    }

    #[test]
    fn hls_segment_with_time_map() {
        let segment = SubtitleConversion {
            format: "vtt".to_owned(),
            start_ticks: 40_000_000,
            end_ticks: 80_000_000,
            preserve_timestamps: true,
            add_vtt_time_map: true,
        };
        let bytes = segment.apply(SRT.as_bytes().to_vec(), "srt").expect("vtt");
        assert_eq!(
            text(bytes),
            "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n\n\
             Region: id:subtitle width:80% lines:3 regionanchor:50%,100% viewportanchor:50%,90%\n\n\
             00:00:05.000 --> 00:00:06.500 region:subtitle line:90%\nTwo\n\n",
            "events in the segment at their own times, no byte order mark"
        );
    }

    #[test]
    fn shifted_and_unknown_formats() {
        let mut shifted = conversion("vtt");
        shifted.start_ticks = 40_000_000;
        let bytes = shifted.apply(SRT.as_bytes().to_vec(), "srt").expect("vtt");
        let vtt = text(bytes);
        assert!(
            vtt.starts_with("\u{FEFF}WEBVTT")
                && vtt.contains("00:00:01.000 --> 00:00:02.500 region:subtitle line:90%\nTwo"),
            "moved back by the start: {vtt:?}"
        );
        assert!(
            conversion("pgs")
                .apply(SRT.as_bytes().to_vec(), "srt")
                .is_err(),
            "no writer"
        );
    }
}
