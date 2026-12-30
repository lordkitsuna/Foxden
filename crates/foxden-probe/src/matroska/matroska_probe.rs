//! `probe`: a Matroska or WebM file to a `ProbeResult` as ffprobe reports
//! it with ffmpeg's `matroska,webm` demuxer.

use std::collections::BTreeMap;
use std::io::Read;
use std::io::Seek;

use foxden_core::KeyframeData;

use crate::ChapterInfo;
use crate::EmbeddedPicture;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::ProbeScope;
use crate::chapter_list::ChapterList;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::matroska::attachment::Attachment;
use crate::matroska::attachment::AttachmentReading;
use crate::matroska::block_keyframes;
use crate::matroska::cluster_sizes;
use crate::matroska::content_encoding;
use crate::matroska::content_encoding::ContentEncoding;
use crate::matroska::cue_points::CuePoints;
use crate::matroska::ebml_reader::EbmlReader;
use crate::matroska::element;
use crate::matroska::first_blocks::BlockTime;
use crate::matroska::first_blocks::FirstBlocks;
use crate::matroska::ids;
use crate::matroska::lacing::Laces;
use crate::matroska::matroska_audio;
use crate::matroska::matroska_chapter::MatroskaChapter;
use crate::matroska::matroska_stream::MatroskaStream;
use crate::matroska::matroska_stream::StreamSource;
use crate::matroska::matroska_tag;
use crate::matroska::matroska_tag::MatroskaTag;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::matroska_track::TYPE_VIDEO;
use crate::matroska::matroska_video;
use crate::matroska::segment_layout::SegmentLayout;
use crate::probe_result;
use crate::probe_result::StreamInfo;
use crate::rational::Rational;
use crate::raw_tags::MatroskaSimpleTag;
use crate::raw_tags::RawTags;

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

/// Probes a Matroska/WebM file of `file_size` bytes; the peak bitrate
/// and keyframes only for `ProbeScope::Full`.
///
/// # Errors
/// Reading fails or the header elements are invalid.
pub fn probe<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
    scope: ProbeScope,
) -> Result<ProbeResult, ProbeError> {
    let mut reader = EbmlReader::new(reader, file_size);
    let layout = SegmentLayout::read(&mut reader)?;
    let Header {
        info,
        mut streams,
        pictures,
        chapters,
        tags,
        tracks,
    } = read_header(&mut reader, &layout)?;
    let blocks = first_blocks(&mut reader, &layout, &streams, info.time_scale)?;
    let starts = first_starts(&blocks, &streams);
    for stream in &mut streams {
        apply_codec(
            &mut reader,
            stream,
            &tracks,
            &blocks,
            info.muxing_app.as_deref(),
        )?;
    }
    let timing = stream_timing(&mut streams, &starts, info.duration, file_size);
    let mut chapter_infos = chapter_infos(&chapters, &timing);
    let mut format_tags = format_tags(&info);
    apply_tags(
        &tags,
        &mut streams,
        &chapters,
        &mut chapter_infos,
        &mut format_tags,
    );
    let format = format_info(streams.len(), &timing, file_size, format_tags);
    // Unreadable Cues count as none: keyframes and peak from the clusters.
    let cues = CuePoints::read(&mut reader, &layout).unwrap_or_default();
    Ok(ProbeResult {
        raw_tags: raw_tags(&tags),
        pictures,
        streams: streams.into_iter().map(|stream| stream.info).collect(),
        chapters: chapter_infos,
        format,
        peak_bitrate: match scope {
            ProbeScope::Full => peak_bitrate(&mut reader, &layout, &cues, &info)?,
            ProbeScope::Streams => None,
        },
        // Without usable Cues the keyframes walk every cluster too.
        keyframes: match scope {
            ProbeScope::Full => keyframes(
                &mut reader,
                &layout,
                &cues,
                &tracks,
                info.time_scale,
                timing.duration,
            ),
            ProbeScope::Streams => None,
        },
    })
}

/// The `format` section ffprobe prints.
fn format_info(
    stream_count: usize,
    timing: &FormatTiming,
    file_size: u64,
    tags: BTreeMap<String, String>,
) -> FormatInfo {
    FormatInfo {
        nb_streams: stream_count,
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
        tags,
    }
}

/// The first video track's keyframes (ADR 0019): the times the `Cues`
/// index for it, else its keyframe blocks. Unreadable data gives none
/// rather than failing the probe.
fn keyframes<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    cues: &CuePoints,
    tracks: &[MatroskaTrack],
    time_scale: u64,
    duration_micros: Option<i64>,
) -> Option<KeyframeData> {
    let track = tracks.iter().find(|track| track.kind == TYPE_VIDEO)?;
    let mut times: Vec<i64> = Vec::new();
    for cue in cues.of_track(track.number) {
        times.push(i64::try_from(cue.time).ok()?);
    }
    if times.is_empty() {
        let first = layout.first_cluster?;
        let end = layout.segment_end;
        times = block_keyframes::keyframe_times(reader, first, end, track.number).ok()?;
    }
    let mut ticks = Vec::with_capacity(times.len());
    for time in times {
        // Jellyfin's ScaleToTicks: TimestampScale is in nanoseconds.
        let scaled = i128::from(time) * i128::from(time_scale) / 100;
        ticks.push(i64::try_from(scaled).ok()?);
    }
    KeyframeData::new(duration_micros?.checked_mul(10)?, ticks)
}

/// The peak bitrate from the cluster sizes, through the Cues where they
/// index the clusters (ADR 0019).
fn peak_bitrate<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    cues: &CuePoints,
    info: &SegmentInfo,
) -> Result<Option<i64>, ProbeError> {
    #[expect(clippy::cast_precision_loss, reason = "a whole second is enough")]
    let duration = info.duration.map(|micros| micros as f64 / 1e6);
    let buckets = cluster_sizes::buckets(reader, layout, cues, info.time_scale, duration)?;
    Ok(buckets.and_then(|buckets| buckets.peak()))
}

/// Every tag's top-level `SimpleTag`s with the tag's target type, as ATL
/// reads them.
fn raw_tags(tags: &[MatroskaTag]) -> RawTags {
    let mut raw = RawTags::default();
    for tag in tags {
        for simple in &tag.simple {
            raw.matroska.push(MatroskaSimpleTag {
                target_type: tag.target.type_value.unwrap_or(30),
                name: simple.name.clone().unwrap_or_default(),
                value: simple.string.clone().unwrap_or_default(),
            });
        }
    }
    raw
}

/// Each stream's start and duration, and the format's timing.
fn stream_timing(
    streams: &mut [MatroskaStream],
    starts: &[Option<i64>],
    container_duration: Option<i64>,
    file_size: u64,
) -> FormatTiming {
    let mut timings: Vec<StreamTiming> = streams
        .iter()
        .zip(starts)
        .map(|(stream, start)| StreamTiming {
            time_base: stream.time_base,
            start: *start,
            duration: None,
            is_text: matches!(stream.info.codec_type.as_deref(), Some("subtitle" | "data")),
            bit_rate: None,
        })
        .collect();
    let timing = FormatTiming::estimate(&mut timings, container_duration, file_size, 0);
    for (stream, timing) in streams.iter_mut().zip(&timings) {
        probe_result::set_timing(&mut stream.info, timing);
    }
    timing
}

/// The attached files of a Matroska file of `file_size` bytes, with where
/// their data lies (images' data read as `probe` reads it): those of the
/// first `Attachments` element, as `probe`'s.
///
/// # Errors
/// Reading fails or the elements are invalid.
pub fn attachments<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
) -> Result<Vec<Attachment>, ProbeError> {
    let mut reader = EbmlReader::new(reader, file_size);
    let layout = SegmentLayout::read(&mut reader)?;
    let Some(header) = layout.first(ids::ATTACHMENTS).copied() else {
        return Ok(Vec::new());
    };
    Attachment::read_all(&mut reader, &header, &mut AttachmentReading::default())
}

/// The header elements, and the streams made from tracks and attachments.
struct Header {
    info: SegmentInfo,
    streams: Vec<MatroskaStream>,
    /// The bytes of image attachments.
    pictures: Vec<EmbeddedPicture>,
    chapters: Vec<MatroskaChapter>,
    tags: Vec<MatroskaTag>,
    tracks: Vec<MatroskaTrack>,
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
    // ffmpeg reads only the first `Attachments` and `Chapters` element
    // (`matroska_find_level1_elem`: only seek heads and tags repeat).
    let mut pictures = Vec::new();
    let attachments = match layout.first(ids::ATTACHMENTS).copied() {
        Some(header) => Attachment::read_all(reader, &header, &mut AttachmentReading::default())?,
        None => Vec::new(),
    };
    for attachment in attachments {
        if let Some(stream) = MatroskaStream::of_attachment(streams.len(), &attachment) {
            let is_picture = stream.info.disposition.attached_pic == 1;
            // Moved, not copied: the bytes are read once.
            if is_picture && let Some(data) = attachment.into_complete_image() {
                pictures.push(EmbeddedPicture {
                    stream_index: streams.len(),
                    data,
                });
            }
            streams.push(stream);
        }
    }
    let chapters = match layout.first(ids::CHAPTERS).copied() {
        Some(header) => MatroskaChapter::parse_all(&reader.data(&header, ELEMENT_LIMIT)?)?,
        None => Vec::new(),
    };
    let mut tags = Vec::new();
    for header in layout.all(ids::TAGS).copied().collect::<Vec<_>>() {
        tags.extend(MatroskaTag::parse_all(
            &reader.data(&header, ELEMENT_LIMIT)?,
        )?);
    }
    Ok(Header {
        info,
        streams,
        pictures,
        chapters,
        tags,
        tracks,
    })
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

/// The most of a first frame read for its headers.
const FIRST_FRAME_LIMIT: u64 = 4 * 1024 * 1024;

/// The first block of each audio and video track. ffmpeg reads packets
/// only to analyse audio and video; with neither (subtitles alone) no
/// packet is read.
fn first_blocks<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    layout: &SegmentLayout,
    streams: &[MatroskaStream],
    time_scale: u64,
) -> Result<FirstBlocks, ProbeError> {
    let numbers: Vec<u64> = streams
        .iter()
        .filter_map(|stream| match stream.source {
            StreamSource::Track { number, .. } => Some(number),
            StreamSource::Attachment { .. } => None,
        })
        .collect();
    let has_media = streams.iter().any(|stream| {
        matches!(stream.source, StreamSource::Track { .. })
            && matches!(stream.info.codec_type.as_deref(), Some("audio" | "video"))
    });
    match layout.first_cluster.filter(|_| has_media) {
        Some(first) => FirstBlocks::scan(reader, first, layout.segment_end, time_scale, &numbers),
        None => Ok(FirstBlocks::default()),
    }
}

/// An audio or video track's codec-level fields, from its header and
/// first frame.
fn apply_codec<R: Read + Seek>(
    reader: &mut EbmlReader<'_, R>,
    stream: &mut MatroskaStream,
    tracks: &[MatroskaTrack],
    blocks: &FirstBlocks,
    muxing_app: Option<&str>,
) -> Result<(), ProbeError> {
    let StreamSource::Track { number, .. } = stream.source else {
        return Ok(());
    };
    let Some(track) = tracks.iter().find(|track| track.number == number) else {
        return Ok(());
    };
    let frame = match blocks.by_track.get(&number) {
        Some(BlockTime {
            frame: Some((position, size)),
            flags,
            ..
        }) => {
            let data = reader.read_at(*position, (*size).min(FIRST_FRAME_LIMIT))?;
            first_frame(data, *flags, &track.content_encoding)
        }
        _ => None,
    };
    let is_video = match stream.info.codec_type.as_deref() {
        Some("video") => true,
        Some("audio") => false,
        Some("subtitle") => {
            pgs_size(&mut stream.info, frame.as_deref());
            return Ok(());
        }
        _ => return Ok(()),
    };
    if is_video {
        matroska_video::apply(&mut stream.info, track, frame.as_deref(), muxing_app);
    } else {
        matroska_audio::apply(&mut stream.info, track, frame.as_deref())?;
    }
    Ok(())
}

/// The first frame of a block whose data after the header is `data`
/// (`flags` its flags byte), as the codec sees it, the way ffmpeg's
/// stream analysis gets it (`matroska_parse_block`): the first of laced
/// frames, with the track's header stripping or zlib compression undone.
/// `None` when the lacing does not fit (a block cut at
/// [`FIRST_FRAME_LIMIT`]) or the encoding cannot be undone (encryption).
fn first_frame(mut data: Vec<u8>, flags: u8, encoding: &ContentEncoding) -> Option<Vec<u8>> {
    let laces = Laces::parse(flags, &data)?;
    let end = laces.header_length.checked_add(*laces.sizes.first()?)?;
    if end > data.len() {
        return None;
    }
    data.truncate(end);
    data.drain(..laces.header_length);
    let mut budget = content_encoding::INFLATED_LIMIT;
    encoding.decode(data, &mut budget).ok()
}

/// A PGS track's picture size, which ffprobe takes from the first
/// presentation composition segment it decodes (a PGS stream without a
/// width counts as not analysed yet): from the track's first block when
/// the scan reached it.
fn pgs_size(info: &mut StreamInfo, frame: Option<&[u8]>) {
    if info.codec_name.as_deref() != Some("hdmv_pgs_subtitle") {
        return;
    }
    // A segment: type, 16-bit length, then a composition's width and
    // height first.
    if let Some(
        [
            0x16,
            _,
            _,
            width_high,
            width_low,
            height_high,
            height_low,
            ..,
        ],
    ) = frame
    {
        info.width = Some(u32::from(u16::from_be_bytes([*width_high, *width_low])));
        info.height = Some(u32::from(u16::from_be_bytes([*height_high, *height_low])));
    }
}

/// Each stream's first packet time in its time base: the first block,
/// less the codec delay (`matroska_parse_block`). Attachments, tracks
/// not reached and files without audio or video have none.
fn first_starts(blocks: &FirstBlocks, streams: &[MatroskaStream]) -> Vec<Option<i64>> {
    streams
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
        .collect()
}

/// Chapters with a start and a UID, each starting after the previous
/// one kept; open ends filled as ffmpeg does.
fn chapter_infos(chapters: &[MatroskaChapter], timing: &FormatTiming) -> Vec<ChapterInfo> {
    let nanos = Rational {
        num: 1,
        den: 1_000_000_000,
    };
    let mut list = ChapterList::default();
    let mut max_start = 0;
    for chapter in chapters {
        let Some(start) = chapter.start else { continue };
        if chapter.uid == 0 || (max_start != 0 && start <= max_start) {
            continue;
        }
        max_start = start;
        #[expect(
            clippy::cast_possible_wrap,
            reason = "ffmpeg stores the UID in an int64"
        )]
        let id = chapter.uid as i64;
        let start = i64::try_from(start).unwrap_or(i64::MAX);
        let end = chapter.end.and_then(|end| i64::try_from(end).ok());
        list.add(id, nanos, start, end, chapter.title.as_deref());
    }
    list.finish(timing)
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// An element with an 8-byte size.
    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        let size = u64::try_from(payload.len()).expect("small") | (1 << 56);
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    /// A file with two `Chapters` elements (one chapter each, UIDs 1 and
    /// 2) and two `Attachments` elements (`a.ttf`, then `b.ttf`).
    fn twice_named() -> Vec<u8> {
        let ebml = element(
            &[0x1A, 0x45, 0xDF, 0xA3],
            &element(&[0x42, 0x82], b"matroska"),
        );
        let info = element(
            &[0x15, 0x49, 0xA9, 0x66],
            &element(&[0x2A, 0xD7, 0xB1], &1_000_000_u64.to_be_bytes()),
        );
        let chapters = |uid: u8| {
            let atom = [element(&[0x73, 0xC4], &[uid]), element(&[0x91], &[0])].concat();
            element(
                &[0x10, 0x43, 0xA7, 0x70],
                &element(&[0x45, 0xB9], &element(&[0xB6], &atom)),
            )
        };
        let attachments = |name: &[u8], data: &[u8]| {
            let file = [
                element(&[0x46, 0x6E], name),
                element(&[0x46, 0x60], b"font/ttf"),
                element(&[0x46, 0x5C], data),
            ]
            .concat();
            element(&[0x19, 0x41, 0xA4, 0x69], &element(&[0x61, 0xA7], &file))
        };
        let segment = [
            info,
            chapters(1),
            chapters(2),
            attachments(b"a.ttf", b"abcd"),
            attachments(b"b.ttf", b"efgh"),
        ]
        .concat();
        [ebml, element(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
    }

    #[test]
    fn only_the_first_chapters_and_attachments_count() {
        let bytes = twice_named();
        let size = u64::try_from(bytes.len()).expect("small");
        let mut cursor = Cursor::new(bytes);
        let mut reader = EbmlReader::new(&mut cursor, size);
        let layout = SegmentLayout::read(&mut reader).expect("a layout");
        let header = read_header(&mut reader, &layout).expect("a header");
        let uids: Vec<u64> = header.chapters.iter().map(|chapter| chapter.uid).collect();
        assert_eq!(uids, [1], "ffmpeg reads the first Chapters element");
        assert_eq!(header.streams.len(), 1, "one attachment stream");
        let found = attachments(&mut cursor, size).expect("attachments");
        let names: Vec<Option<&str>> = found
            .iter()
            .map(|attachment| attachment.file_name.as_deref())
            .collect();
        assert_eq!(names, [Some("a.ttf")], "the first Attachments element");
    }

    #[test]
    fn first_frames_are_unlaced_and_decoded() {
        // Xiph lacing (flags 0x82): two frames, the first of 3 bytes.
        let laced = vec![1, 3, 0x0B, 0x77, 0x01, 0xAA, 0xBB];
        assert_eq!(
            first_frame(laced, 0x82, &ContentEncoding::Plain),
            Some(vec![0x0B, 0x77, 0x01]),
            "the first laced frame"
        );
        let stripped = ContentEncoding::HeaderStripping {
            prefix: vec![0x0B, 0x77],
        };
        assert_eq!(
            first_frame(vec![0x01, 0x02], 0x80, &stripped),
            Some(vec![0x0B, 0x77, 0x01, 0x02]),
            "the stripped header put back"
        );
        assert_eq!(
            first_frame(vec![1], 0x80, &ContentEncoding::Unsupported),
            None,
            "encrypted frames are not parsed"
        );
        assert_eq!(
            first_frame(vec![1, 200, 0], 0x82, &ContentEncoding::Plain),
            None,
            "lacing past the data"
        );
    }
}
