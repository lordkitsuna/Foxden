//! `ExtractAllExtractableSubtitles` without ffmpeg: the tracks ffmpeg would
//! copy (`-map 0:N -an -vn -c:s copy`) into `.srt`, `.ass` or `.ssa`,
//! written as its muxers write them. ffmpeg runs without `-copyts`, so
//! every time moves back by the file's start time (the earliest stream
//! start, which may be negative), and a stream is copied from its first
//! key packet on. The text codecs ffmpeg converts (`-c:s srt`: `text`,
//! `webvtt`, `mov_text`) go through `SrtConversion`; PGS is copied to
//! `.sup` (`SupMuxer`).

use std::path::Path;

use foxden_probe::Packet;
use foxden_probe::ProbeResult;
use foxden_probe::Rational;

use crate::remux_error::RemuxError;
use crate::source_demuxer::SourceDemuxer;
use crate::subtitles::ass_muxer::AssMuxer;
use crate::subtitles::extracted_format::ExtractedFormat;
use crate::subtitles::srt_conversion::EventTiming;
use crate::subtitles::srt_conversion::SrtConversion;
use crate::subtitles::srt_muxer::SrtMuxer;
use crate::subtitles::sup_muxer;
use crate::subtitles::sup_muxer::SupMuxer;
use crate::subtitles::text_lines;

/// Microseconds, ffmpeg's `AV_TIME_BASE`.
const MICROSECONDS: Rational = Rational {
    num: 1,
    den: 1_000_000,
};
const MILLISECONDS: Rational = Rational { num: 1, den: 1000 };
const CENTISECONDS: Rational = Rational { num: 1, den: 100 };
const SUP_TIME_BASE: Rational = Rational {
    num: 1,
    den: sup_muxer::TIME_BASE_DENOMINATOR,
};

/// The read buffer of a walk through a Matroska file's clusters.
const WALK_BUFFER: usize = 4 * 1024 * 1024;

/// A track to extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionRequest {
    /// The ffprobe stream index.
    pub stream_index: usize,
    /// The probed codec name (`subrip`, `ass`, …).
    pub codec: String,
}

/// An extracted track: the cache file's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedTrack {
    pub stream_index: usize,
    pub format: ExtractedFormat,
    pub bytes: Vec<u8>,
}

/// One track being written.
#[derive(Debug)]
enum Output {
    Srt(SrtMuxer),
    Ass(AssMuxer),
    Sup(SupMuxer),
    Converted(SrtConversion),
}

#[derive(Debug)]
struct Track {
    stream_index: usize,
    format: ExtractedFormat,
    time_base: Rational,
    /// `-start_time` in the stream's time base.
    offset: i64,
    started: bool,
    output: Output,
}

/// Whether this extraction writes image tracks of `codec` natively (PGS,
/// copied to `.sup`). These are extracted only on request, not by scans
/// (ADR 0021).
#[must_use]
pub fn supports_image(codec: &str) -> bool {
    let lower = codec.to_ascii_lowercase();
    matches!(lower.as_str(), "pgssub" | "hdmv_pgs_subtitle")
}

/// Whether this extraction writes text tracks of `codec` natively.
#[must_use]
pub fn supports(codec: &str) -> bool {
    let lower = codec.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "subrip" | "srt" | "ass" | "ssa" | "text" | "webvtt" | "mov_text"
    )
}

/// Extracts the `requests` this module writes from the file at `path`;
/// `start_time_micros` is the file's start time (`format.start_time`).
///
/// # Errors
/// The file cannot be read or is not demuxed natively.
pub fn extract(
    path: &Path,
    start_time_micros: Option<i64>,
    requests: &[ExtractionRequest],
) -> Result<Vec<ExtractedTrack>, RemuxError> {
    let mut demuxer = SourceDemuxer::open(path)?;
    let mut tracks = open_tracks(&demuxer, start_time_micros, requests);
    if tracks.is_empty() {
        return Ok(Vec::new());
    }
    let selected: Vec<usize> = tracks.iter().map(|track| track.stream_index).collect();
    demuxer.select_streams(&selected);
    if !demuxer.read_through_index()? && demuxer.is_matroska() {
        // Walking the clusters reads the file nearly in full: in large
        // pieces it is one sequential pass, where a read per block
        // made a hard disk seek all the way (MP4 reads only the
        // selected samples, through its sample table).
        demuxer = SourceDemuxer::open_buffered(path, WALK_BUFFER)?;
        demuxer.select_streams(&selected);
    }
    while let Some(packet) = demuxer.next_packet()? {
        if let Some(track) = tracks
            .iter_mut()
            .find(|track| track.stream_index == packet.stream_index)
        {
            track.write(&packet);
        }
    }
    let mut extracted = Vec::with_capacity(tracks.len());
    for track in tracks {
        let bytes = match track.output {
            Output::Srt(muxer) => muxer.into_bytes(),
            Output::Ass(muxer) => with_ass_font(muxer.into_bytes()),
            Output::Sup(muxer) => muxer.into_bytes(),
            Output::Converted(conversion) => conversion.into_bytes(),
        };
        extracted.push(ExtractedTrack {
            stream_index: track.stream_index,
            format: track.format,
            bytes,
        });
    }
    Ok(extracted)
}

/// The tracks of `requests` the file has and this module writes.
fn open_tracks(
    demuxer: &SourceDemuxer,
    start_time_micros: Option<i64>,
    requests: &[ExtractionRequest],
) -> Vec<Track> {
    let mut tracks = Vec::new();
    for request in requests
        .iter()
        .filter(|request| supports(&request.codec) || supports_image(&request.codec))
    {
        let Some(stream) = demuxer
            .streams()
            .iter()
            .find(|stream| stream.index == request.stream_index)
        else {
            continue;
        };
        let format = ExtractedFormat::for_codec(&request.codec);
        let output = if ExtractedFormat::copies(&request.codec) {
            match format {
                ExtractedFormat::Ass | ExtractedFormat::Ssa => {
                    Output::Ass(AssMuxer::new(&stream.codec_private))
                }
                ExtractedFormat::PgsSub => Output::Sup(SupMuxer::new()),
                ExtractedFormat::Srt => Output::Srt(SrtMuxer::new()),
            }
        } else {
            match SrtConversion::new(&request.codec, &stream.codec_private, demuxer.is_matroska()) {
                Some(conversion) => Output::Converted(conversion),
                None => continue,
            }
        };
        tracks.push(Track {
            stream_index: request.stream_index,
            format,
            time_base: stream.time_base,
            offset: rescale(
                -start_time_micros.unwrap_or(0),
                MICROSECONDS,
                stream.time_base,
            ),
            started: false,
            output,
        });
    }
    tracks
}

impl Track {
    /// One packet of the track: from the first key packet on, moved by
    /// the start time and handed to the muxer in its time base.
    fn write(&mut self, packet: &Packet) {
        if let Output::Converted(conversion) = &mut self.output {
            // Decoded, not copied: every packet counts.
            let pts = packet.pts.map(|pts| pts + self.offset);
            let duration = packet.duration.unwrap_or(0);
            let timing = EventTiming {
                pts_micros: pts.map(|pts| rescale(pts, self.time_base, MICROSECONDS)),
                duration_millis: if duration == 0 {
                    0
                } else {
                    rescale(duration, self.time_base, MILLISECONDS)
                },
            };
            conversion.write(timing, &packet.data);
            return;
        }
        if !self.started && !packet.keyframe {
            return;
        }
        self.started = true;
        let pts = packet.pts.map(|pts| pts + self.offset);
        let duration = packet.duration.unwrap_or(0);
        match &mut self.output {
            Output::Srt(muxer) => muxer.write_packet(
                pts.map(|pts| rescale(pts, self.time_base, MILLISECONDS)),
                rescale(duration, self.time_base, MILLISECONDS),
                &packet.data,
            ),
            Output::Converted(_) => {}
            Output::Sup(muxer) => muxer.write_packet(
                pts.map(|pts| rescale(pts, self.time_base, SUP_TIME_BASE)),
                &packet.data,
            ),
            Output::Ass(muxer) => {
                if let Some(pts) = pts {
                    muxer.write_packet(
                        rescale(pts, self.time_base, CENTISECONDS),
                        rescale(duration, self.time_base, CENTISECONDS),
                        &packet.data,
                    );
                }
            }
        }
    }
}

/// The probed file's subtitle tracks this module writes: the text ones,
/// and with `images` the image ones too.
#[must_use]
pub fn requests(probe: &ProbeResult, images: bool) -> Vec<ExtractionRequest> {
    let mut requests = Vec::new();
    for stream in &probe.streams {
        if stream.codec_type.as_deref() != Some("subtitle") {
            continue;
        }
        let wanted = |codec: &&str| supports(codec) || images && supports_image(codec);
        if let Some(codec) = stream.codec_name.as_deref().filter(wanted) {
            requests.push(ExtractionRequest {
                stream_index: stream.index,
                codec: codec.to_owned(),
            });
        }
    }
    requests
}

/// The probed file's start time in microseconds (`format.start_time`).
#[must_use]
pub fn probe_start_time(probe: &ProbeResult) -> Option<i64> {
    probe
        .format
        .start_time
        .as_deref()
        .and_then(start_time_micros)
}

/// A probed `format.start_time` (seconds with six decimals, as ffprobe
/// prints `AV_TIME_BASE` values) in microseconds.
#[must_use]
pub fn start_time_micros(text: &str) -> Option<i64> {
    let (negative, digits) = match text.trim().strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.trim()),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if fraction.len() > 6 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let micros = whole
        .parse::<i64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(format!("{fraction:0<6}").parse::<i64>().ok()?)?;
    Some(if negative { -micros } else { micros })
}

/// `av_rescale_q`: `value` from `from` to `to`, rounded to the nearest
/// (halves away from zero).
#[must_use]
pub fn rescale(value: i64, from: Rational, to: Rational) -> i64 {
    let numerator = i128::from(value) * i128::from(from.num) * i128::from(to.den);
    let denominator = i128::from(from.den) * i128::from(to.num);
    if denominator == 0 {
        return value;
    }
    let (quotient, remainder) = (numerator / denominator, numerator % denominator);
    let rounded = if 2 * remainder.abs() >= denominator.abs() {
        quotient + numerator.signum() * denominator.signum()
    } else {
        quotient
    };
    i64::try_from(rounded).unwrap_or(if rounded < 0 { i64::MIN } else { i64::MAX })
}

/// `SetAssFont`: `,Arial,` becomes `,Arial Unicode MS,`; a changed file
/// is written back as UTF-8 with a byte order mark (`Encoding.UTF8`), an
/// unchanged one stays as it is.
#[must_use]
pub fn with_ass_font(bytes: Vec<u8>) -> Vec<u8> {
    let text = text_lines::decode(&bytes);
    if !text.contains(",Arial,") {
        return bytes;
    }
    let replaced = text.replace(",Arial,", ",Arial Unicode MS,");
    let mut rewritten = Vec::with_capacity(replaced.len() + 3);
    rewritten.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    rewritten.extend_from_slice(replaced.as_bytes());
    rewritten
}

#[cfg(test)]
mod tests {
    use foxden_probe::Rational;

    #[test]
    fn rounding_and_font() {
        let ms = Rational { num: 1, den: 1000 };
        let cs = Rational { num: 1, den: 100 };
        let us = Rational {
            num: 1,
            den: 1_000_000,
        };
        assert_eq!(super::rescale(21_000, us, ms), 21);
        assert_eq!(super::start_time_micros("-0.021000"), Some(-21_000));
        assert_eq!(super::start_time_micros("1.5"), Some(1_500_000));
        assert_eq!(super::rescale(525, ms, cs), 53, "halves round up");
        assert_eq!(super::rescale(-525, ms, cs), -53, "and away from zero");
        assert_eq!(
            super::with_ass_font(b"x,Arial,1".to_vec()),
            b"\xEF\xBB\xBFx,Arial Unicode MS,1"
        );
        assert_eq!(
            super::with_ass_font(b"x,Verdana,1".to_vec()),
            b"x,Verdana,1"
        );
    }

    #[test]
    fn start_times_past_i64_are_none() {
        assert_eq!(super::start_time_micros("9223372036854775807"), None);
        assert_eq!(super::start_time_micros("-1.5"), Some(-1_500_000));
    }
}
