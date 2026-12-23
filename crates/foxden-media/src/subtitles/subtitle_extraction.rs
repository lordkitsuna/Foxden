//! `ExtractAllExtractableSubtitles` without ffmpeg: the tracks ffmpeg would
//! copy (`-map 0:N -an -vn -c:s copy`) into `.srt`, `.ass` or `.ssa`,
//! written as its muxers write them. ffmpeg runs without `-copyts`, so
//! every time moves back by the file's start time (the earliest stream
//! start, which may be negative), and a stream is copied from its first
//! key packet on. The text codecs ffmpeg converts (`-c:s srt`: `text`,
//! `webvtt`, `mov_text`) go through `SrtConversion`; PGS is copied to
//! `.sup` (`SupMuxer`).

use std::io;
use std::io::BufWriter;
use std::io::Write;
use std::path::Path;

use foxden_probe::Packet;
use foxden_probe::ProbeResult;
use foxden_probe::Rational;
use tempfile::NamedTempFile;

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
#[derive(Debug)]
pub struct ExtractedTrack {
    pub stream_index: usize,
    pub format: ExtractedFormat,
    pub content: TrackContent,
}

/// An extracted track's file.
#[derive(Debug)]
pub enum TrackContent {
    /// Held in memory (text tracks, and every track without a folder to
    /// spill to).
    Bytes(Vec<u8>),
    /// Written to a temporary file as it was extracted (a picture track
    /// past [`SPILL_BYTES`]: a disc's PGS tracks are tens of megabytes
    /// each).
    File(NamedTempFile),
}

impl ExtractedTrack {
    /// The track's bytes, read back when it was spilled.
    ///
    /// # Errors
    /// The spilled file cannot be read.
    pub fn read_bytes(&self) -> io::Result<Vec<u8>> {
        match &self.content {
            TrackContent::Bytes(bytes) => Ok(bytes.clone()),
            TrackContent::File(file) => std::fs::read(file.path()),
        }
    }
}

/// How much of a picture track is held before it goes to its file.
pub const SPILL_BYTES: usize = 4 * 1024 * 1024;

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
    /// Where a picture track's bytes went past [`SPILL_BYTES`].
    spilled: Option<BufWriter<NamedTempFile>>,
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
/// With `spill_folder`, picture tracks go to temporary files there as
/// they grow (put the folder on the file system they will be kept on).
///
/// # Errors
/// The file cannot be read or is not demuxed natively, or a spilled
/// track cannot be written.
pub fn extract(
    path: &Path,
    start_time_micros: Option<i64>,
    requests: &[ExtractionRequest],
    spill_folder: Option<&Path>,
) -> Result<Vec<ExtractedTrack>, RemuxError> {
    extract_spilling(path, start_time_micros, requests, spill_folder, SPILL_BYTES)
}

/// `extract`, spilling picture tracks past `spill_limit` bytes.
fn extract_spilling(
    path: &Path,
    start_time_micros: Option<i64>,
    requests: &[ExtractionRequest],
    spill_folder: Option<&Path>,
    spill_limit: usize,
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
            if let Some(folder) = spill_folder {
                track.spill_past(spill_limit, folder)?;
            }
        }
    }
    let mut extracted = Vec::with_capacity(tracks.len());
    for mut track in tracks {
        if track.spilled.is_some() {
            track.spill_past(0, Path::new(""))?;
        }
        let content = match (track.spilled, track.output) {
            (Some(file), _) => TrackContent::File(file.into_inner().map_err(|error| {
                RemuxError::Write(format!("a picture track: {}", error.error()))
            })?),
            (None, Output::Srt(muxer)) => TrackContent::Bytes(muxer.into_bytes()),
            (None, Output::Ass(muxer)) => TrackContent::Bytes(with_ass_font(muxer.into_bytes())),
            (None, Output::Sup(muxer)) => TrackContent::Bytes(muxer.into_bytes()),
            (None, Output::Converted(conversion)) => TrackContent::Bytes(conversion.into_bytes()),
        };
        extracted.push(ExtractedTrack {
            stream_index: track.stream_index,
            format: track.format,
            content,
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
            spilled: None,
        });
    }
    tracks
}

impl Track {
    /// One packet of the track: from the first key packet on, moved by
    /// the start time and handed to the muxer in its time base.
    /// Moves a picture track's bytes to its temporary file (made in
    /// `folder` the first time) once more than `limit` wait.
    fn spill_past(&mut self, limit: usize, folder: &Path) -> Result<(), RemuxError> {
        let Output::Sup(muxer) = &mut self.output else {
            return Ok(());
        };
        if muxer.buffered() <= limit || muxer.buffered() == 0 {
            return Ok(());
        }
        let failed = |error: io::Error| RemuxError::Write(format!("a picture track: {error}"));
        let file = match &mut self.spilled {
            Some(file) => file,
            None => self.spilled.insert(BufWriter::new(
                NamedTempFile::new_in(folder).map_err(failed)?,
            )),
        };
        file.write_all(&muxer.take_bytes()).map_err(failed)
    }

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
    use std::path::PathBuf;

    use foxden_probe::Rational;

    use super::TrackContent;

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

    #[test]
    fn a_spilled_picture_track_is_the_whole_track() {
        let media = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media");
        let path = media.join("pgs_subs.mkv");
        let probe = foxden_probe::probe_file(&path).expect("probe");
        let start = super::probe_start_time(&probe);
        let requests = super::requests(&probe, true);
        let folder = tempfile::tempdir().expect("temp dir");
        let tracks = super::extract_spilling(&path, start, &requests, Some(folder.path()), 1)
            .expect("extract");
        let track = tracks.first().expect("the PGS track");
        assert!(matches!(track.content, TrackContent::File(_)), "spilled");
        let expected = std::fs::read(media.join("pgs_subs.1.sup")).expect("oracle");
        assert_eq!(track.read_bytes().expect("read back"), expected);
    }
}
