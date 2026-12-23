//! `probe_sidecar`: an external subtitle or audio file as ffprobe reads
//! it for Jellyfin's `MediaInfoResolver`. Text subtitle formats are
//! recognised by content as ffmpeg's demuxers probe them (an `.ssa` file
//! is `ass`, an `.srt` holding WebVTT is `webvtt`), PGS and VobSub by
//! their start; anything else (`.mks`, audio) goes through `probe_reader`.

use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::path::Path;

use crate::ProbeError;
use crate::probe_result::FormatInfo;
use crate::probe_result::ProbeResult;
use crate::probe_result::StreamInfo;

/// Bytes read to recognise a text format.
const HEAD_LENGTH: u64 = 64 * 1024;

/// A recognised subtitle-only file: its single stream and format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SubtitleFormat {
    codec: &'static str,
    codec_long_name: &'static str,
    format: &'static str,
    format_long_name: &'static str,
}

const ASS: SubtitleFormat = SubtitleFormat {
    codec: "ass",
    codec_long_name: "ASS (Advanced SSA) subtitle",
    format: "ass",
    format_long_name: "SSA (SubStation Alpha) subtitle",
};
const WEBVTT: SubtitleFormat = SubtitleFormat {
    codec: "webvtt",
    codec_long_name: "WebVTT subtitle",
    format: "webvtt",
    format_long_name: "WebVTT subtitle",
};
const SAMI: SubtitleFormat = SubtitleFormat {
    codec: "sami",
    codec_long_name: "SAMI subtitle",
    format: "sami",
    format_long_name: "SAMI subtitle",
};
const SUBRIP: SubtitleFormat = SubtitleFormat {
    codec: "subrip",
    codec_long_name: "SubRip subtitle",
    format: "srt",
    format_long_name: "SubRip subtitle",
};
const MICRODVD: SubtitleFormat = SubtitleFormat {
    codec: "microdvd",
    codec_long_name: "MicroDVD subtitle",
    format: "microdvd",
    format_long_name: "MicroDVD subtitle format",
};
const PGS: SubtitleFormat = SubtitleFormat {
    codec: "hdmv_pgs_subtitle",
    codec_long_name: "HDMV Presentation Graphic Stream subtitles",
    format: "sup",
    format_long_name: "raw HDMV Presentation Graphic Stream subtitles",
};
const VOBSUB: SubtitleFormat = SubtitleFormat {
    codec: "dvd_subtitle",
    codec_long_name: "DVD subtitles",
    format: "mpeg",
    format_long_name: "MPEG-PS (MPEG-2 Program Stream)",
};

/// Probes the sidecar file at `path`.
///
/// # Errors
/// The file cannot be read, or neither a subtitle format nor a container
/// this crate reads is recognised.
pub fn probe_sidecar(path: &Path) -> Result<ProbeResult, ProbeError> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut head = Vec::new();
    (&mut reader).take(HEAD_LENGTH).read_to_end(&mut head)?;
    let Some((format, time_base)) = recognise(&head) else {
        return crate::probe_reader(&mut reader, size);
    };
    let stream = StreamInfo {
        index: 0,
        codec_name: Some(format.codec.to_owned()),
        codec_long_name: Some(format.codec_long_name.to_owned()),
        codec_type: Some("subtitle".to_owned()),
        codec_tag_string: Some("[0][0][0][0]".to_owned()),
        codec_tag: Some("0x0000".to_owned()),
        r_frame_rate: Some("0/0".to_owned()),
        avg_frame_rate: Some("0/0".to_owned()),
        time_base: Some(time_base),
        ..StreamInfo::default()
    };
    Ok(ProbeResult {
        streams: vec![stream],
        format: FormatInfo {
            nb_streams: 1,
            format_name: Some(format.format.to_owned()),
            format_long_name: Some(format.format_long_name.to_owned()),
            size: Some(size.to_string()),
            ..FormatInfo::default()
        },
        ..ProbeResult::default()
    })
}

/// The subtitle format at the start of a file and its stream's time base.
fn recognise(head: &[u8]) -> Option<(SubtitleFormat, String)> {
    if head.starts_with(b"PG") {
        return Some((PGS, "1/90000".to_owned()));
    }
    if head.starts_with(&[0, 0, 1, 0xBA]) {
        return Some((VOBSUB, "1/90000".to_owned()));
    }
    let text = text_of(head)?;
    if text.starts_with("[Script Info]") {
        return Some((ASS, "1/100".to_owned()));
    }
    if text
        .strip_prefix("WEBVTT")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\r', '\n']))
    {
        return Some((WEBVTT, "1/1000".to_owned()));
    }
    if text
        .get(..6)
        .is_some_and(|start| start.eq_ignore_ascii_case("<SAMI>"))
    {
        return Some((SAMI, "1/1000".to_owned()));
    }
    if is_subrip(&text) {
        return Some((SUBRIP, "1/1000".to_owned()));
    }
    microdvd_time_base(&text).map(|time_base| (MICRODVD, time_base))
}

/// The head as text without its byte order mark (UTF-8 or UTF-16); `None`
/// for binary data.
fn text_of(head: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| from(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = head.strip_prefix(&[0xFF, 0xFE]) {
        return Some(utf16(rest, u16::from_le_bytes));
    }
    if let Some(rest) = head.strip_prefix(&[0xFE, 0xFF]) {
        return Some(utf16(rest, u16::from_be_bytes));
    }
    let rest = head.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(head);
    if rest.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(rest).into_owned())
}

/// `srt_probe`: the first non-empty line a number, the next a time line.
fn is_subrip(text: &str) -> bool {
    let mut lines = text
        .lines()
        .map(str::trim_end)
        .skip_while(|line| line.is_empty());
    let counter = lines.next().unwrap_or_default();
    let times = lines.next().unwrap_or_default();
    !counter.is_empty()
        && counter.bytes().all(|byte| byte.is_ascii_digit())
        && times.contains("-->")
        && times
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_digit())
}

/// `microdvd_probe` (three `{start}{end}` lines) and the time base
/// `microdvd_read_header` sets: one frame of the rate a `{1}{1}<rate>`
/// line gives, else of 23.976 (24000/1001).
fn microdvd_time_base(text: &str) -> Option<String> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let first = lines.next()?;
    let frames = [first, lines.next()?, lines.next()?];
    if !frames.iter().all(|line| frame_line(line).is_some()) {
        return None;
    }
    let rate = frame_line(first)
        .filter(|(start, end, _)| start == end && matches!(start, 0 | 1))
        .and_then(|(_, _, rest)| decimal_rate(rest.trim()));
    Some(match rate {
        Some((numerator, denominator)) => format!("{denominator}/{numerator}"),
        None => "1001/24000".to_owned(),
    })
}

/// `{start}{end}rest` (an empty end allowed): the frame numbers and the
/// rest.
fn frame_line(line: &str) -> Option<(u64, u64, &str)> {
    let rest = line.trim_start().strip_prefix('{')?;
    let (start, rest) = rest.split_once('}')?;
    let rest = rest.strip_prefix('{')?;
    let (end, rest) = rest.split_once('}')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = if end.trim().is_empty() {
        start
    } else {
        end.trim().parse::<u64>().ok()?
    };
    Some((start, end, rest))
}

/// A frame rate like `25` or `23.976` as a reduced fraction.
fn decimal_rate(text: &str) -> Option<(u64, u64)> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let scale = 10_u64.checked_pow(u32::try_from(fraction.len()).ok()?)?;
    let fraction_value = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    let numerator = whole
        .parse::<u64>()
        .ok()?
        .checked_mul(scale)?
        .checked_add(fraction_value)?;
    if numerator == 0 {
        return None;
    }
    let divisor = gcd(numerator, scale);
    Some((numerator / divisor, scale / divisor))
}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

#[cfg(test)]
mod tests {

    fn codec(text: &str) -> Option<&'static str> {
        super::recognise(text.as_bytes()).map(|(format, _)| format.codec)
    }

    #[test]
    fn text_formats_by_content() {
        assert_eq!(
            codec("1\n00:00:01,000 --> 00:00:02,000\nHi\n"),
            Some("subrip")
        );
        assert_eq!(
            codec("\u{FEFF}\n\n12\r\n00:00:01,000 --> 00:00:02,000\r\n"),
            Some("subrip")
        );
        assert_eq!(
            codec("WEBVTT\n\n00:01.000 --> 00:02.000\nHi\n"),
            Some("webvtt")
        );
        assert_eq!(codec("WEBVTTX\n"), None, "WEBVTT must end its word");
        assert_eq!(
            codec("[Script Info]\nScriptType: v4.00\n"),
            Some("ass"),
            "SSA too"
        );
        assert_eq!(codec("<sami><body>"), Some("sami"));
        assert_eq!(
            codec("{1}{1}25.000\n{25}{50}A\n{60}{80}B\n"),
            Some("microdvd")
        );
        assert_eq!(codec("{0}{25}A\n{60}{80}B\n"), None, "three lines needed");
        assert_eq!(codec("hello"), None);
        assert_eq!(
            super::recognise(b"PG\x00\x00").map(|(format, _)| format.codec),
            Some("hdmv_pgs_subtitle")
        );
    }

    #[test]
    fn microdvd_rates() {
        let lines = "{25}{50}A\n{60}{80}B\n";
        assert_eq!(
            super::microdvd_time_base(&format!("{{1}}{{1}}25.000\n{lines}")).as_deref(),
            Some("1/25")
        );
        assert_eq!(
            super::microdvd_time_base(&format!("{{1}}{{1}}23.976\n{lines}")).as_deref(),
            Some("125/2997")
        );
        assert_eq!(
            super::microdvd_time_base(&format!("{{0}}{{10}}x\n{lines}")).as_deref(),
            Some("1001/24000")
        );
    }

    #[test]
    fn rates_past_u64_are_none() {
        assert_eq!(super::decimal_rate("18446744073709551615.5"), None);
        assert_eq!(super::decimal_rate("23.976"), Some((2997, 125)));
    }
}
