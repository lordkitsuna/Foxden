//! `probe`: a Matroska or WebM file to a `ProbeResult` as ffprobe reports
//! it with ffmpeg's `matroska,webm` demuxer.

use std::collections::BTreeMap;
use std::io::Read;
use std::io::Seek;

use crate::ChapterInfo;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::format_timing;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::matroska::attachment::Attachment;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::element;
use crate::matroska::first_blocks::FirstBlocks;
use crate::matroska::ids;
use crate::matroska::matroska_chapter::MatroskaChapter;
use crate::matroska::matroska_stream::MatroskaStream;
use crate::matroska::matroska_stream::StreamSource;
use crate::matroska::matroska_tag;
use crate::matroska::matroska_tag::MatroskaTag;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::segment_layout::SegmentLayout;
use crate::probe_result;

/// The largest top-level element (other than clusters and attachments)
/// read into memory.
const ELEMENT_LIMIT: u64 = 64 * 1024 * 1024;
/// Microseconds from 1970 to 2001, `DateUTC`'s epoch.
const UNIX_FROM_2001_MICROS: i64 = 978_307_200_000_000;

/// The segment `Info` fields the probe reports.
#[derive(Debug, Clone, Default)]
struct SegmentInfo {
    time_scale: u64,
    /// Microseconds, when the file says.
    duration: Option<i64>,
    title: Option<String>,
    muxing_app: Option<String>,
    date_utc: Option<i64>,
}

/// Probes a Matroska/WebM file of `file_size` bytes.
///
/// # Errors
/// Reading fails or the header elements are invalid.
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let mut reader = EbmlReader::new(reader, file_size);
    let layout = SegmentLayout::read(&mut reader)?;
    let Header {
        info,
        mut streams,
        chapters,
        tags,
    } = read_header(&mut reader, &layout)?;
    let starts = first_starts(&mut reader, &layout, &streams, info.time_scale)?;
    let mut timings: Vec<StreamTiming> = streams
        .iter()
        .zip(&starts)
        .map(|(stream, start)| StreamTiming {
            time_base: stream.time_base,
            start: *start,
            duration: None,
            is_text: matches!(stream.info.codec_type.as_deref(), Some("subtitle" | "data")),
        })
        .collect();
    let timing = FormatTiming::estimate(&mut timings, info.duration, file_size);
    for (stream, timing) in streams.iter_mut().zip(&timings) {
        set_timing(&mut stream.info, timing);
    }
    let mut chapter_infos = chapter_infos(&chapters, &timing);
    let mut format_tags = format_tags(&info);
    apply_tags(
        &tags,
        &mut streams,
        &chapters,
        &mut chapter_infos,
        &mut format_tags,
    );
    let format = FormatInfo {
        nb_streams: streams.len(),
        nb_programs: 0,
        nb_stream_groups: 0,
        format_name: Some("matroska,webm".to_owned()),
        format_long_name: Some("Matroska / WebM".to_owned()),
        start_time: timing
            .start
            .map(|start| probe_result::seconds_text(start, 1, MICROS)),
        duration: timing
            .duration
            .map(|duration| probe_result::seconds_text(duration, 1, MICROS)),
        size: Some(file_size.to_string()),
        bit_rate: timing.bit_rate.map(|rate| rate.to_string()),
        tags: format_tags,
    };
    Ok(ProbeResult {
        streams: streams.into_iter().map(|stream| stream.info).collect(),
        chapters: chapter_infos,
        format,
    })
}

/// The header elements, and the streams made from tracks and attachments.
struct Header {
    info: SegmentInfo,
    streams: Vec<MatroskaStream>,
    chapters: Vec<MatroskaChapter>,
    tags: Vec<MatroskaTag>,
}

fn read_header<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
) -> Result<Header, ProbeError> {
    let info = match layout.first(ids::INFO) {
        Some(header) => segment_info(&reader.data(header, ELEMENT_LIMIT)?)?,
        None => segment_info(&[])?,
    };
    let mut tracks = Vec::new();
    if let Some(header) = layout.first(ids::TRACKS) {
        let data = reader.data(header, ELEMENT_LIMIT)?;
        for entry in element::elements(&data)?
            .iter()
            .filter(|found| found.id == ids::TRACK_ENTRY)
        {
            tracks.push(MatroskaTrack::parse(entry.data)?);
        }
    }
    let mut streams: Vec<MatroskaStream> = Vec::new();
    for track in &tracks {
        if let Some(stream) = MatroskaStream::of_track(streams.len(), track, info.time_scale) {
            streams.push(stream);
        }
    }
    for header in layout.all(ids::ATTACHMENTS).copied().collect::<Vec<_>>() {
        for attachment in Attachment::read_all(reader, &header)? {
            if let Some(stream) = MatroskaStream::of_attachment(streams.len(), &attachment) {
                streams.push(stream);
            }
        }
    }
    let mut chapters = Vec::new();
    for header in layout.all(ids::CHAPTERS).copied().collect::<Vec<_>>() {
        chapters.extend(MatroskaChapter::parse_all(
            &reader.data(&header, ELEMENT_LIMIT)?,
        )?);
    }
    let mut tags = Vec::new();
    for header in layout.all(ids::TAGS).copied().collect::<Vec<_>>() {
        tags.extend(MatroskaTag::parse_all(
            &reader.data(&header, ELEMENT_LIMIT)?,
        )?);
    }
    Ok(Header {
        info,
        streams,
        chapters,
        tags,
    })
}

/// A stream's start and duration as ffprobe prints them.
fn set_timing(info: &mut StreamInfo, timing: &StreamTiming) {
    let (num, den) = (timing.time_base.num, timing.time_base.den);
    info.start_pts = timing.start;
    info.start_time = timing
        .start
        .map(|start| probe_result::seconds_text(start, num, den));
    info.duration_ts = timing.duration;
    info.duration = timing
        .duration
        .map(|duration| probe_result::seconds_text(duration, num, den));
}

fn segment_info(data: &[u8]) -> Result<SegmentInfo, ProbeError> {
    let children = element::elements(data)?;
    let time_scale =
        element::last(&children, ids::TIMESTAMP_SCALE).map_or(1_000_000, element::unsigned);
    let time_scale = if time_scale == 0 {
        1_000_000
    } else {
        time_scale
    };
    let duration = element::last(&children, ids::DURATION)
        .map(element::float)
        .filter(|duration| !duration.is_nan() && *duration != 0.0)
        .map(|duration| {
            #[expect(
                clippy::cast_precision_loss,
                reason = "ffmpeg computes this in doubles"
            )]
            let micros = duration * time_scale as f64 * 1000.0 / MICROS as f64;
            #[expect(clippy::cast_possible_truncation, reason = "ffmpeg truncates to int64")]
            let micros = micros as i64;
            micros
        });
    let date_utc = element::last(&children, ids::DATE_UTC)
        .and_then(|data| <[u8; 8]>::try_from(data).ok())
        .map(i64::from_be_bytes);
    Ok(SegmentInfo {
        time_scale,
        duration,
        title: element::last(&children, ids::TITLE).map(element::text),
        muxing_app: element::last(&children, ids::MUXING_APP).map(element::text),
        date_utc,
    })
}

/// Each stream's first packet time in its time base: the first block,
/// less the codec delay (`matroska_parse_block`). Attachments, tracks
/// not reached and files without audio or video have none.
fn first_starts<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    streams: &[MatroskaStream],
    time_scale: u64,
) -> Result<Vec<Option<i64>>, ProbeError> {
    let numbers: Vec<u64> = streams
        .iter()
        .filter_map(|stream| match stream.source {
            StreamSource::Track { number, .. } => Some(number),
            StreamSource::Attachment { .. } => None,
        })
        .collect();
    // ffmpeg reads packets only to analyse audio and video; with neither
    // (subtitles alone) no packet is read and no stream has a start.
    let has_media = streams.iter().any(|stream| {
        matches!(stream.source, StreamSource::Track { .. })
            && matches!(stream.info.codec_type.as_deref(), Some("audio" | "video"))
    });
    let blocks = match layout.first_cluster.filter(|_| has_media) {
        Some(first) => FirstBlocks::scan(reader, first, layout.segment_end, time_scale, &numbers)?,
        None => FirstBlocks::default(),
    };
    Ok(streams
        .iter()
        .map(|stream| {
            let StreamSource::Track {
                number,
                codec_delay,
                time_scale,
                ..
            } = stream.source
            else {
                return None;
            };
            let block = blocks.by_track.get(&number)?;
            let relative = i64::from(block.relative);
            if relative < 0 && block.cluster < relative.unsigned_abs() {
                return None;
            }
            #[expect(clippy::cast_precision_loss, reason = "ffmpeg divides in doubles")]
            let cluster = block.cluster as f64 / time_scale;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "ffmpeg's uint64 cast"
            )]
            let cluster = cluster as u64;
            Some(i64::try_from(cluster).unwrap_or(i64::MAX) + relative - codec_delay)
        })
        .collect())
}

/// Chapters with a start and a UID, each starting after the previous
/// one kept; open ends filled as ffmpeg does.
fn chapter_infos(chapters: &[MatroskaChapter], timing: &FormatTiming) -> Vec<ChapterInfo> {
    let mut kept = Vec::new();
    let mut max_start = 0;
    for chapter in chapters {
        let Some(start) = chapter.start else { continue };
        if chapter.uid == 0 || (max_start != 0 && start <= max_start) {
            continue;
        }
        kept.push(chapter);
        max_start = start;
    }
    let nanos = 1_000_000_000;
    let mut spans: Vec<(i64, Option<i64>)> = kept
        .iter()
        .map(|chapter| {
            let start = chapter
                .start
                .map_or(0, |start| i64::try_from(start).unwrap_or(i64::MAX));
            (start, chapter.end.and_then(|end| i64::try_from(end).ok()))
        })
        .collect();
    format_timing::chapter_ends(&mut spans, nanos, timing);
    kept.iter()
        .zip(spans)
        .map(|(chapter, (start, end))| {
            let end = end.unwrap_or(start);
            let mut tags = BTreeMap::new();
            if let Some(title) = &chapter.title {
                tags.insert("title".to_owned(), title.clone());
            }
            #[expect(
                clippy::cast_possible_wrap,
                reason = "ffmpeg stores the UID in an int64"
            )]
            let id = chapter.uid as i64;
            ChapterInfo {
                id,
                time_base: format!("1/{nanos}"),
                start,
                start_time: probe_result::seconds_text(start, 1, nanos),
                end,
                end_time: probe_result::seconds_text(end, 1, nanos),
                tags,
            }
        })
        .collect()
}

fn format_tags(info: &SegmentInfo) -> BTreeMap<String, String> {
    let mut tags = BTreeMap::new();
    matroska_tag::set(&mut tags, "title", info.title.as_deref());
    matroska_tag::set(&mut tags, "encoder", info.muxing_app.as_deref());
    if let Some(date) = info.date_utc {
        let created = probe_result::timestamp_text(date / 1000 + UNIX_FROM_2001_MICROS);
        matroska_tag::set(&mut tags, "creation_time", Some(&created));
    }
    tags
}

/// `matroska_convert_tags`: each tag goes to the attachment, chapter or
/// track it targets, else to the file (prefixed by its target type).
fn apply_tags(
    tags: &[MatroskaTag],
    streams: &mut [MatroskaStream],
    chapters: &[MatroskaChapter],
    chapter_infos: &mut [ChapterInfo],
    format_tags: &mut BTreeMap<String, String>,
) {
    for tag in tags {
        let target = &tag.target;
        if target.attachment_uid != 0 {
            for stream in streams.iter_mut() {
                if stream.source
                    == (StreamSource::Attachment {
                        uid: target.attachment_uid,
                    })
                {
                    matroska_tag::convert(&tag.simple, &mut stream.info.tags, None);
                }
            }
        } else if target.chapter_uid != 0 {
            #[expect(
                clippy::cast_possible_wrap,
                reason = "chapter ids are the UIDs as int64"
            )]
            let id = target.chapter_uid as i64;
            if chapters
                .iter()
                .any(|chapter| chapter.uid == target.chapter_uid)
            {
                for chapter in chapter_infos.iter_mut().filter(|chapter| chapter.id == id) {
                    matroska_tag::convert(&tag.simple, &mut chapter.tags, None);
                }
            }
        } else if target.track_uid != 0 {
            for stream in streams.iter_mut() {
                if matches!(stream.source, StreamSource::Track { uid, .. } if uid == target.track_uid)
                {
                    matroska_tag::convert(&tag.simple, &mut stream.info.tags, None);
                }
            }
        } else {
            matroska_tag::convert(&tag.simple, format_tags, target.kind.as_deref());
        }
    }
}
