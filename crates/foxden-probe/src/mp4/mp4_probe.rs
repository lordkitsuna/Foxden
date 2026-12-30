//! `probe`: an ISO base media file (MP4, MOV, M4A) to a `ProbeResult` as
//! ffprobe reports it with ffmpeg's `mov` demuxer.

use std::collections::BTreeMap;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use foxden_core::KeyframeData;

use crate::ByteCursor;
use crate::ChapterInfo;
use crate::EmbeddedPicture;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::attached_picture;
use crate::bitrate_buckets::BitrateBuckets;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::mp4::boxes;
use crate::mp4::boxes::MP4;
use crate::mp4::metadata;
use crate::mp4::metadata::MovieMetadata;
use crate::mp4::mp4_audio;
use crate::mp4::mp4_keyframes;
use crate::mp4::mp4_stream;
use crate::mp4::mp4_video;
use crate::mp4::timing;
use crate::mp4::track;
use crate::mp4::track::Track;
use crate::picture_size;
use crate::probe_result;
use crate::rational::Rational;
use crate::raw_tags::RawTags;

/// The largest `moov` read into memory.
const MOOV_LIMIT: u64 = 256 * 1024 * 1024;
/// Chapter titles read per track.
const CHAPTER_LIMIT: usize = 4096;

/// `mvhd`: timescale and creation time (its duration is not used).
#[derive(Debug, Clone, Copy)]
struct MovieHeader {
    timescale: u32,
    creation_time: Option<u64>,
    /// The movie display matrix, applied after each track's.
    matrix: [i32; 9],
}

impl MovieHeader {
    /// No `mvhd`: an identity matrix, so track matrices apply unchanged.
    fn identity() -> Self {
        Self {
            timescale: 0,
            creation_time: None,
            matrix: IDENTITY,
        }
    }
}

/// The identity display matrix.
pub const IDENTITY: [i32; 9] = [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30];

/// The movie's time scale and tracks (for the demuxer).
#[derive(Debug, Clone)]
pub struct Movie {
    pub timescale: u32,
    pub tracks: Vec<Track>,
}

impl Movie {
    /// Reads the `moov` box of an MP4/MOV file of `file_size` bytes.
    ///
    /// # Errors
    /// Reading fails, there is no `moov`, or a box is invalid.
    pub fn read<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<Self, ProbeError> {
        let top = boxes::file_boxes(reader, file_size)?;
        let moov_box = top
            .iter()
            .find(|found| &found.kind == b"moov")
            .ok_or_else(|| ProbeError::invalid(MP4, "no moov box"))?;
        let moov = boxes::read_payload(reader, moov_box, MOOV_LIMIT)?;
        let header = boxes::child(&moov, b"mvhd")?
            .map(read_mvhd)
            .transpose()?
            .unwrap_or_else(MovieHeader::identity);
        Ok(Self {
            timescale: header.timescale,
            tracks: read_tracks(&moov)?,
        })
    }

    /// The ids of the tracks other tracks name as their chapters.
    #[must_use]
    pub fn chapter_track_ids(&self) -> Vec<u32> {
        let mut ids = Vec::new();
        for track in &self.tracks {
            ids.extend_from_slice(&track.chapter_tracks);
        }
        ids
    }
}

/// Probes an MP4/MOV file of `file_size` bytes.
///
/// # Errors
/// Reading fails, there is no `moov`, or a box is invalid;
/// [`ProbeError::Unsupported`] for a fragmented file.
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let top = boxes::file_boxes(reader, file_size)?;
    let moov_box = top
        .iter()
        .find(|found| &found.kind == b"moov")
        .ok_or_else(|| ProbeError::invalid(MP4, "no moov box"))?;
    let moov = boxes::read_payload(reader, moov_box, MOOV_LIMIT)?;
    // A fragmented file (`mvex`: samples in `moof`/`trun`, OBS recordings,
    // DASH downloads) has empty sample tables here and usually no
    // durations: ffprobe reads its fragments.
    if boxes::child(&moov, b"mvex")?.is_some() {
        return Err(ProbeError::Unsupported("fragmented MP4"));
    }
    let mut format_tags = BTreeMap::new();
    if let Some(ftyp) = top.iter().find(|found| &found.kind == b"ftyp") {
        brand_tags(&boxes::read_payload(reader, ftyp, 4096)?, &mut format_tags);
    }
    let header = boxes::child(&moov, b"mvhd")?
        .map(read_mvhd)
        .transpose()?
        .unwrap_or_else(MovieHeader::identity);
    let tracks = read_tracks(&moov)?;
    let MovieMetadata {
        tags,
        chapters: nero,
        covers,
        raw_items,
    } = metadata::read(&moov)?;
    if let Some(created) = header.creation_time.and_then(metadata::creation_time) {
        format_tags.insert("creation_time".to_owned(), created);
    }
    format_tags.extend(tags);
    let chapter_ids: Vec<u32> = tracks
        .iter()
        .flat_map(|track| track.chapter_tracks.clone())
        .collect();
    let mut streams = Vec::with_capacity(tracks.len());
    for (index, track) in tracks.iter().enumerate() {
        let is_chapters = chapter_ids.contains(&track.track_id);
        let mut stream = mp4_stream::stream_info(index, track, header.timescale, is_chapters);
        match stream.codec_type.as_deref() {
            Some("video") => mp4_video::apply(reader, &mut stream, track, header.matrix)?,
            Some("audio") => mp4_audio::apply(reader, &mut stream, track)?,
            _ => {}
        }
        streams.push(stream);
    }
    let pictures = add_covers(&mut streams, covers);
    let format = format_info(&mut streams, file_size, format_tags);
    let chapter_track = tracks
        .iter()
        .find(|track| chapter_ids.contains(&track.track_id) && track.locations.is_some());
    let chapters = match chapter_track {
        Some(track) => track_chapters(reader, track, header.timescale)?,
        None => nero_chapters(&nero, &format),
    };
    let keyframes = keyframes(&tracks, header.timescale, &format);
    Ok(ProbeResult {
        raw_tags: RawTags::from_mp4(raw_items),
        pictures,
        streams,
        chapters,
        format,
        peak_bitrate: peak_bitrate(&tracks),
        keyframes,
    })
}

/// The first video track's keyframes (ADR 0019), in a file lasting the
/// format's duration.
fn keyframes(tracks: &[Track], movie_timescale: u32, format: &FormatInfo) -> Option<KeyframeData> {
    let track = tracks.iter().find(|track| &track.handler == b"vide")?;
    let seconds: f64 = format.duration.as_deref()?.parse().ok()?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a file's duration in ticks fits"
    )]
    let duration_ticks = (seconds * 1e7).round() as i64;
    mp4_keyframes::keyframes(track, movie_timescale, duration_ticks)
}

/// The peak bitrate over the video and audio tracks' samples (ADR 0019).
fn peak_bitrate(tracks: &[Track]) -> Option<i64> {
    let mut buckets = BitrateBuckets::default();
    for track in tracks {
        buckets.merge(&track.buckets);
    }
    buckets.peak()
}

/// Every `trak` of the `moov`.
fn read_tracks(moov: &[u8]) -> Result<Vec<Track>, ProbeError> {
    let mut tracks = Vec::new();
    for found in boxes::children(moov)? {
        if &found.kind == b"trak" {
            tracks.push(track::parse(found.payload)?);
        }
    }
    Ok(tracks)
}

fn read_mvhd(mvhd: &[u8]) -> Result<MovieHeader, ProbeError> {
    let error = boxes::truncated("mvhd");
    let mut cursor = ByteCursor::new(mvhd);
    let version = cursor.u8().map_err(&error)?;
    cursor.skip(3).map_err(&error)?;
    let (creation, timescale) = if version == 1 {
        let creation = cursor.u64().map_err(&error)?;
        cursor.skip(8).map_err(&error)?;
        let timescale = cursor.u32().map_err(&error)?;
        cursor.skip(8).map_err(&error)?;
        (creation, timescale)
    } else {
        let creation = u64::from(cursor.u32().map_err(&error)?);
        cursor.skip(4).map_err(&error)?;
        let timescale = cursor.u32().map_err(&error)?;
        cursor.skip(4).map_err(&error)?;
        (creation, timescale)
    };
    // Rate, volume, reserved, then the matrix.
    cursor.skip(4 + 2 + 10).map_err(&error)?;
    let mut matrix = [0; 9];
    for value in &mut matrix {
        *value = cursor.i32().map_err(&error)?;
    }
    Ok(MovieHeader {
        timescale,
        creation_time: (creation != 0).then_some(creation),
        matrix,
    })
}

/// `major_brand`, `minor_version`, `compatible_brands` (concatenated).
fn brand_tags(ftyp: &[u8], tags: &mut BTreeMap<String, String>) {
    let mut cursor = ByteCursor::new(ftyp);
    let (Ok(major), Ok(minor)) = (cursor.take(4), cursor.u32()) else {
        return;
    };
    tags.insert(
        "major_brand".to_owned(),
        String::from_utf8_lossy(major).into_owned(),
    );
    tags.insert("minor_version".to_owned(), minor.to_string());
    let compatible = cursor.rest();
    let whole = compatible.len() - compatible.len() % 4;
    tags.insert(
        "compatible_brands".to_owned(),
        String::from_utf8_lossy(&compatible[..whole]).into_owned(),
    );
}

/// The format: start and duration from the streams (ffmpeg ignores the
/// `mvhd` duration), bit rate from the file size.
fn format_info(
    streams: &mut [StreamInfo],
    file_size: u64,
    tags: BTreeMap<String, String>,
) -> FormatInfo {
    let mut timings: Vec<StreamTiming> = streams
        .iter()
        .map(|stream| StreamTiming {
            time_base: Rational {
                num: 1,
                den: stream_timescale(stream).unwrap_or(0),
            },
            start: stream.start_pts,
            duration: stream.duration_ts,
            is_text: matches!(stream.codec_type.as_deref(), Some("subtitle" | "data")),
            bit_rate: None,
        })
        .collect();
    let timing = FormatTiming::estimate(&mut timings, None, file_size, 0);
    // Streams without packets (cover pictures) take the format's timing.
    for (stream, timing) in streams.iter_mut().zip(&timings) {
        if stream.start_pts.is_none() {
            probe_result::set_timing(stream, timing);
        }
    }
    FormatInfo {
        nb_streams: streams.len(),
        nb_programs: 0,
        nb_stream_groups: 0,
        format_name: Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned()),
        format_long_name: Some("QuickTime / MOV".to_owned()),
        start_time: timing
            .start
            .map(|start| probe_result::seconds_text(start, 1, MICROS)),
        duration: timing
            .duration
            .map(|duration| probe_result::seconds_text(duration, 1, MICROS)),
        size: Some(file_size.to_string()),
        bit_rate: timing.bit_rate.map(|rate| rate.to_string()),
        tags,
    }
}

/// A `covr` picture's stream (`ff_add_attached_pic`), sized by decoding.
/// Appends a stream per cover; their pictures.
fn add_covers(streams: &mut Vec<StreamInfo>, covers: Vec<metadata::Cover>) -> Vec<EmbeddedPicture> {
    let mut pictures = Vec::with_capacity(covers.len());
    for cover in covers {
        let stream_index = streams.len();
        streams.push(cover_stream(stream_index, &cover));
        pictures.push(EmbeddedPicture {
            stream_index,
            data: cover.data,
        });
    }
    pictures
}

fn cover_stream(index: usize, cover: &metadata::Cover) -> StreamInfo {
    let size = picture_size::picture_size(cover.codec, &cover.data).unwrap_or((0, 0));
    StreamInfo {
        id: Some("0x0".to_owned()),
        ..attached_picture::attached_picture_stream(index, Some(cover.codec), size, BTreeMap::new())
    }
}

fn stream_timescale(stream: &StreamInfo) -> Option<i64> {
    stream
        .time_base
        .as_deref()?
        .strip_prefix("1/")?
        .parse()
        .ok()
}

/// QuickTime chapters: each sample of the chapter track is a title
/// (16-bit length, then UTF-8, or UTF-16 after a BOM), from its time to the
/// next one's (the last to the track's end).
fn track_chapters<R: Read + Seek>(
    reader: &mut R,
    track: &Track,
    movie_timescale: u32,
) -> Result<Vec<ChapterInfo>, ProbeError> {
    let Some(locations) = &track.locations else {
        return Ok(Vec::new());
    };
    let timing = timing::timing(track, movie_timescale);
    let shift = track
        .edits
        .as_ref()
        .and_then(|edits| edits.iter().find(|edit| edit.media_time >= 0))
        .map_or(0, |edit| edit.media_time);
    // One more start than chapters: the last chapter ends at the next.
    let mut starts = Vec::new();
    let mut decode = 0_i64;
    'runs: for run in &track.deltas {
        for _ in 0..run.count {
            if starts.len() > CHAPTER_LIMIT {
                break 'runs;
            }
            starts.push(
                decode
                    .saturating_sub(shift)
                    .saturating_add(timing.start_pts),
            );
            decode = decode.saturating_add(i64::from(run.delta));
        }
    }
    let end_of_track = timing.start_pts.saturating_add(timing.duration_ts);
    let mut chapters = Vec::new();
    for (index, (offset, size)) in locations.samples(CHAPTER_LIMIT).into_iter().enumerate() {
        let Some(&start) = starts.get(index) else {
            break;
        };
        let end = starts.get(index + 1).copied().unwrap_or(end_of_track);
        let title = read_title(reader, offset, size)?;
        chapters.push(chapter(index, track.timescale, start, end, title));
    }
    Ok(chapters)
}

fn read_title<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    size: u32,
) -> Result<Option<String>, ProbeError> {
    let mut sample = vec![0_u8; usize::try_from(size.min(65_538)).unwrap_or(0)];
    reader.seek(SeekFrom::Start(offset))?;
    reader.read_exact(&mut sample)?;
    let mut cursor = ByteCursor::new(&sample);
    let Ok(length) = cursor.u16() else {
        return Ok(None);
    };
    let Ok(text) = cursor.take(usize::from(length)) else {
        return Ok(None);
    };
    if let Some(utf16) = text.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = utf16
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        return Ok(Some(String::from_utf16_lossy(&units)));
    }
    Ok(Some(String::from_utf8_lossy(text).into_owned()))
}

/// Nero chapters (`chpl`, 100 ns units), each to the next start or the
/// end of the file.
fn nero_chapters(nero: &[metadata::NeroChapter], format: &FormatInfo) -> Vec<ChapterInfo> {
    let end_of_file = format
        .duration
        .as_deref()
        .and_then(|duration| duration.parse::<f64>().ok())
        .map_or(0, |seconds| {
            #[expect(clippy::cast_possible_truncation, reason = "chapter times fit")]
            let ticks = (seconds * 10_000_000.0).round() as i64;
            ticks
        });
    nero.iter()
        .enumerate()
        .map(|(index, found)| {
            let end = nero.get(index + 1).map_or(end_of_file, |next| next.start);
            chapter(
                index,
                10_000_000,
                found.start,
                end,
                Some(found.title.clone()),
            )
        })
        .collect()
}

fn chapter(
    index: usize,
    timescale: u32,
    start: i64,
    end: i64,
    title: Option<String>,
) -> ChapterInfo {
    let scale = i64::from(timescale);
    let mut tags = BTreeMap::new();
    if let Some(title) = title {
        tags.insert("title".to_owned(), title);
    }
    ChapterInfo {
        id: i64::try_from(index).unwrap_or(i64::MAX),
        time_base: format!("1/{timescale}"),
        start,
        start_time: probe_result::seconds_text(start, 1, scale),
        end,
        end_time: probe_result::seconds_text(end, 1, scale),
        tags,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use crate::ProbeError;

    #[test]
    fn a_fragmented_file_is_left_to_ffprobe() {
        // ftyp, then moov { mvex { trex(4 bytes) } }
        let data = [
            0, 0, 0, 16, b'f', b't', b'y', b'p', b'i', b's', b'o', b'5', 0, 0, 0, 0, //
            0, 0, 0, 28, b'm', b'o', b'o', b'v', //
            0, 0, 0, 20, b'm', b'v', b'e', b'x', //
            0, 0, 0, 12, b't', b'r', b'e', b'x', 0, 0, 0, 0,
        ];
        let size = u64::try_from(data.len()).expect("small");
        let probed = super::probe(&mut Cursor::new(data), size);
        assert!(
            matches!(probed, Err(ProbeError::Unsupported(_))),
            "{probed:?}"
        );
    }
}
