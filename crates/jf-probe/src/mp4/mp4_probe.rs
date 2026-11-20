//! `probe`: an ISO base media file (MP4, MOV, M4A) to a `ProbeResult` as
//! ffprobe reports it with ffmpeg's `mov` demuxer.

use std::collections::BTreeMap;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use crate::ByteCursor;
use crate::ChapterInfo;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::mp4::boxes;
use crate::mp4::boxes::MP4;
use crate::mp4::metadata;
use crate::mp4::metadata::MovieMetadata;
use crate::mp4::mp4_stream;
use crate::mp4::timing;
use crate::mp4::track;
use crate::mp4::track::Track;
use crate::probe_result;

/// The largest `moov` read into memory.
const MOOV_LIMIT: u64 = 256 * 1024 * 1024;
/// Chapter titles read per track.
const CHAPTER_LIMIT: usize = 4096;

/// `mvhd`: timescale, duration and creation time.
#[derive(Debug, Clone, Copy, Default)]
struct MovieHeader {
    timescale: u32,
    duration: u64,
    creation_time: Option<u64>,
}

/// Probes an MP4/MOV file of `file_size` bytes.
///
/// # Errors
/// Reading fails, there is no `moov`, or a box is invalid.
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let top = boxes::file_boxes(reader, file_size)?;
    let moov_box = top
        .iter()
        .find(|found| &found.kind == b"moov")
        .ok_or_else(|| ProbeError::invalid(MP4, "no moov box"))?;
    let moov = boxes::read_payload(reader, moov_box, MOOV_LIMIT)?;
    let mut format_tags = BTreeMap::new();
    if let Some(ftyp) = top.iter().find(|found| &found.kind == b"ftyp") {
        brand_tags(&boxes::read_payload(reader, ftyp, 4096)?, &mut format_tags);
    }
    let header = boxes::child(&moov, b"mvhd")?
        .map(read_mvhd)
        .transpose()?
        .unwrap_or_default();
    let mut tracks = Vec::new();
    for found in boxes::children(&moov)? {
        if &found.kind == b"trak" {
            tracks.push(track::parse(found.payload)?);
        }
    }
    let MovieMetadata {
        tags,
        chapters: nero,
    } = metadata::read(&moov)?;
    if let Some(created) = header.creation_time.and_then(metadata::creation_time) {
        format_tags.insert("creation_time".to_owned(), created);
    }
    format_tags.extend(tags);
    let chapter_ids: Vec<u32> = tracks
        .iter()
        .flat_map(|track| track.chapter_tracks.clone())
        .collect();
    let streams: Vec<StreamInfo> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            mp4_stream::stream_info(
                index,
                track,
                header.timescale,
                chapter_ids.contains(&track.track_id),
            )
        })
        .collect();
    let format = format_info(&streams, header, file_size, format_tags);
    let chapter_track = tracks
        .iter()
        .find(|track| chapter_ids.contains(&track.track_id) && track.locations.is_some());
    let chapters = match chapter_track {
        Some(track) => track_chapters(reader, track, header.timescale)?,
        None => nero_chapters(&nero, &format),
    };
    Ok(ProbeResult {
        streams,
        chapters,
        format,
    })
}

fn read_mvhd(mvhd: &[u8]) -> Result<MovieHeader, ProbeError> {
    let error = boxes::truncated("mvhd");
    let mut cursor = ByteCursor::new(mvhd);
    let version = cursor.u8().map_err(&error)?;
    cursor.skip(3).map_err(&error)?;
    let (creation, timescale, duration) = if version == 1 {
        let creation = cursor.u64().map_err(&error)?;
        cursor.skip(8).map_err(&error)?;
        (
            creation,
            cursor.u32().map_err(&error)?,
            cursor.u64().map_err(&error)?,
        )
    } else {
        let creation = u64::from(cursor.u32().map_err(&error)?);
        cursor.skip(4).map_err(&error)?;
        (
            creation,
            cursor.u32().map_err(&error)?,
            u64::from(cursor.u32().map_err(&error)?),
        )
    };
    Ok(MovieHeader {
        timescale,
        duration,
        creation_time: (creation != 0).then_some(creation),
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

/// Microseconds of `ticks` in `1/timescale` units (`AV_TIME_BASE`).
fn micros(ticks: i64, timescale: i64) -> i64 {
    timing::rescale(ticks, 1_000_000, timescale)
}

/// The format: start and duration over all streams (at least `mvhd`'s
/// duration), bit rate from the file size.
fn format_info(
    streams: &[StreamInfo],
    header: MovieHeader,
    file_size: u64,
    tags: BTreeMap<String, String>,
) -> FormatInfo {
    let mut start = i64::MAX;
    let mut end = i64::MIN;
    for stream in streams {
        let (Some(start_pts), Some(duration), Some(timescale)) = (
            stream.start_pts,
            stream.duration_ts,
            stream_timescale(stream),
        ) else {
            continue;
        };
        start = start.min(micros(start_pts, timescale));
        end = end.max(micros(start_pts + duration, timescale));
    }
    let movie = micros(
        i64::try_from(header.duration).unwrap_or(0),
        i64::from(header.timescale.max(1)),
    );
    let (start, duration) = if start == i64::MAX {
        (0, movie)
    } else {
        (start, (end - start).max(movie))
    };
    let size = i64::try_from(file_size).unwrap_or(i64::MAX);
    FormatInfo {
        nb_streams: streams.len(),
        nb_programs: 0,
        format_name: Some("mov,mp4,m4a,3gp,3g2,mj2".to_owned()),
        format_long_name: Some("QuickTime / MOV".to_owned()),
        start_time: Some(probe_result::seconds_text(start, 1, 1_000_000)),
        duration: (duration > 0).then(|| probe_result::seconds_text(duration, 1, 1_000_000)),
        size: Some(file_size.to_string()),
        bit_rate: (duration > 0)
            .then(|| timing::rescale(size.saturating_mul(8), 1_000_000, duration).to_string()),
        tags,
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
    let mut starts = Vec::new();
    let mut decode = 0_i64;
    for run in &track.deltas {
        for _ in 0..run.count {
            starts.push(decode - shift + timing.start_pts);
            decode += i64::from(run.delta);
        }
    }
    let end_of_track = timing.start_pts + timing.duration_ts;
    let mut chapters = Vec::new();
    for (index, (offset, size)) in locations
        .samples()
        .into_iter()
        .take(CHAPTER_LIMIT)
        .enumerate()
    {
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
