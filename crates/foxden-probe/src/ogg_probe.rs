//! `probe`: an Ogg file with Vorbis, Opus or FLAC streams as ffprobe
//! reports it with ffmpeg's `ogg` demuxer. Other codecs (Theora, Speex,
//! skeleton, OGM), old FLAC mappings and chained files go to ffprobe.

use std::io::Read;
use std::io::Seek;

use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::attached_picture::AttachedPicture;
use crate::audio::AudioParams;
use crate::audio::ChannelLayout;
use crate::byte_cursor;
use crate::chapter_list::ChapterList;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::metadata::Metadata;
use crate::probe_result;
use crate::rational::Rational;
use crate::raw_tags::RawTags;
use crate::raw_tags::VorbisField;
use crate::vorbis_comment::VorbisComment;
use crate::vorbis_parser;
use crate::vorbis_parser::VorbisParser;

const OGG: &str = "Ogg";
/// The largest page (`MAX_PAGE_SIZE`): also how far from the end the
/// last granule is looked for.
const MAX_PAGE_SIZE: u64 = 65_307;
/// Header packets read at most, to bound files that never start their data.
const HEADER_PAGE_LIMIT: usize = 4096;
/// Bad pages (CRC or version) one search skips before giving up.
const MAX_BAD_PAGES: u32 = 16;

/// One page.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Page {
    position: u64,
    flags: u8,
    granule: u64,
    serial: u32,
    segments: Vec<u8>,
    body: Vec<u8>,
    next: u64,
}

const FLAG_CONTINUED: u8 = 1;
const FLAG_FIRST: u8 = 2;
const FLAG_LAST: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Codec {
    Vorbis,
    Opus,
    Flac,
}

/// One logical stream while its headers are read.
#[derive(Debug, Clone)]
struct OggStream {
    serial: u32,
    codec: Codec,
    headers_done: bool,
    /// Header packets seen (Vorbis: identification, comments, setup).
    packets: Vec<Vec<u8>>,
    channels: u32,
    sample_rate: u32,
    bit_rate: Option<i64>,
    pre_skip: u32,
    /// Codec-level fields from the identification header.
    params: AudioParams,
    tags: Metadata,
    /// The comment header's fields as stored.
    vorbis_fields: Vec<VorbisField>,
    /// First data page: its granule and the packets that end on it, from
    /// the first data packet on, and whether it is still being read.
    first_page: Option<(u64, Vec<Vec<u8>>, bool)>,
    /// The first data page is also the stream's last: ffmpeg then skips
    /// its first-page timing and the stream starts at 0.
    first_page_is_last: bool,
    last_granule: Option<u64>,
    /// A partial packet carried over from the previous page.
    partial: Vec<u8>,
}

/// Probes an Ogg file of `file_size` bytes.
///
/// # Errors
/// Reading fails, the file is invalid, or it is left to ffprobe.
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let mut chapters = ChapterList::default();
    let mut pictures = Vec::new();
    let (mut streams, data_offset) = read_headers(reader, file_size, &mut chapters, &mut pictures)?;
    read_last_granules(reader, file_size, &mut streams)?;
    let mut infos: Vec<StreamInfo> = streams
        .iter()
        .enumerate()
        .map(|(index, stream)| stream_info(index, stream))
        .collect();
    let mut timings: Vec<StreamTiming> = streams.iter().map(stream_timing).collect();
    let mut embedded = Vec::new();
    for picture in &pictures {
        embedded.extend(picture.embedded(infos.len()));
        infos.push(picture.stream_info(infos.len()));
        timings.push(StreamTiming {
            time_base: Rational {
                num: 1,
                den: 90_000,
            },
            start: None,
            duration: None,
            is_text: false,
            bit_rate: None,
        });
    }
    let timing = FormatTiming::estimate(&mut timings, None, file_size, data_offset);
    for (info, timing) in infos.iter_mut().zip(&timings) {
        probe_result::set_timing(info, timing);
    }
    let format = FormatInfo {
        nb_streams: infos.len(),
        format_name: Some("ogg".to_owned()),
        format_long_name: Some("Ogg".to_owned()),
        start_time: timing
            .start
            .map(|start| probe_result::seconds_text(start, 1, MICROS)),
        duration: timing
            .duration
            .map(|duration| probe_result::seconds_text(duration, 1, MICROS)),
        size: Some(file_size.to_string()),
        bit_rate: timing.bit_rate.map(|rate| rate.to_string()),
        ..FormatInfo::default()
    };
    // ATL reads the comment packets of every logical stream, in the
    // order the streams start, into one tag.
    let mut raw_tags = RawTags::default();
    for stream in &streams {
        raw_tags.vorbis.extend(stream.vorbis_fields.iter().cloned());
    }
    Ok(ProbeResult {
        raw_tags,
        pictures: embedded,
        streams: infos,
        chapters: chapters.finish(&timing),
        format,
        peak_bitrate: None,
        keyframes: None,
    })
}

/// Pages from the start until the first data packet of any stream
/// (`ogg_read_header`); then each stream's first data page. Returns the
/// streams and where the data starts.
fn read_headers<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
    chapters: &mut ChapterList,
    pictures: &mut Vec<AttachedPicture>,
) -> Result<(Vec<OggStream>, u64), ProbeError> {
    let mut streams: Vec<OggStream> = Vec::new();
    let mut position = 0;
    let mut data_offset = None;
    for _ in 0..HEADER_PAGE_LIMIT {
        let Some(page) = read_page(reader, position, file_size)? else {
            break;
        };
        position = page.next;
        let index = match streams
            .iter()
            .position(|stream| stream.serial == page.serial)
        {
            Some(index) => index,
            None => {
                if data_offset.is_some() || page.flags & FLAG_FIRST == 0 {
                    return Err(ProbeError::Unsupported("chained or unusual Ogg"));
                }
                streams.push(new_stream(&page)?);
                streams.len() - 1
            }
        };
        let stream = &mut streams[index];
        for (packet, complete) in packets(stream, &page) {
            if !complete {
                continue;
            }
            if stream.headers_done {
                if let Some((_, first, _)) = stream
                    .first_page
                    .as_mut()
                    .filter(|first| first.0 == page.granule && first.2)
                {
                    first.push(packet);
                }
                continue;
            }
            if is_header(stream, &packet) {
                header(stream, &packet, chapters, pictures)?;
            } else {
                stream.headers_done = true;
                data_offset.get_or_insert(page.position);
                stream.first_page_is_last = page.flags & FLAG_LAST != 0;
                stream.first_page = Some((page.granule, vec![packet], true));
            }
        }
        // Later packets on the first data page belong to it; after that page
        // the stream is complete.
        if let Some(first) = stream.first_page.as_mut() {
            first.2 = false;
        }
        if streams.iter().all(|stream| stream.first_page.is_some()) {
            break;
        }
    }
    if streams.is_empty() || streams.iter().any(|stream| !stream.headers_done) {
        return Err(ProbeError::Unsupported("Ogg headers incomplete"));
    }
    Ok((streams, data_offset.unwrap_or(position)))
}

/// A stream from its first (BOS) page's first packet.
fn new_stream(page: &Page) -> Result<OggStream, ProbeError> {
    let codec = if page.body.starts_with(b"\x01vorbis") {
        Codec::Vorbis
    } else if page.body.starts_with(b"OpusHead") {
        Codec::Opus
    } else if page.body.starts_with(b"\x7fFLAC") {
        Codec::Flac
    } else {
        return Err(ProbeError::Unsupported("Ogg codec"));
    };
    Ok(OggStream {
        serial: page.serial,
        codec,
        headers_done: false,
        packets: Vec::new(),
        channels: 0,
        sample_rate: 0,
        bit_rate: None,
        pre_skip: 0,
        params: AudioParams::default(),
        tags: Metadata::default(),
        vorbis_fields: Vec::new(),
        first_page: None,
        first_page_is_last: false,
        last_granule: None,
        partial: Vec::new(),
    })
}

/// The page's packets: complete ones, and a last incomplete one carried
/// to the next page.
fn packets(stream: &mut OggStream, page: &Page) -> Vec<(Vec<u8>, bool)> {
    let mut found = Vec::new();
    let continued = page.flags & FLAG_CONTINUED != 0;
    let mut current = if continued {
        std::mem::take(&mut stream.partial)
    } else {
        Vec::new()
    };
    stream.partial.clear();
    let mut at = 0;
    let mut segments = page.segments.as_slice();
    if continued && current.is_empty() {
        // The stream starts inside a packet: its tail is dropped.
        while let Some((&segment, rest)) = segments.split_first() {
            at += usize::from(segment);
            segments = rest;
            if segment < 255 {
                break;
            }
        }
    }
    for &segment in segments {
        let end = (at + usize::from(segment)).min(page.body.len());
        current.extend_from_slice(&page.body[at..end]);
        at = end;
        if segment < 255 {
            found.push((std::mem::take(&mut current), true));
        }
    }
    if !current.is_empty() {
        stream.partial = current;
    }
    found
}

/// Whether a packet is still a header for its codec.
fn is_header(stream: &OggStream, packet: &[u8]) -> bool {
    match stream.codec {
        Codec::Vorbis => {
            packet.first().is_some_and(|byte| byte & 1 == 1) && stream.packets.len() < 3
        }
        Codec::Opus => stream.packets.len() < 2,
        Codec::Flac => packet.first() != Some(&0xFF),
    }
}

/// One header packet (`vorbis_header`, `opus_header`, `flac_header`).
fn header(
    stream: &mut OggStream,
    packet: &[u8],
    chapters: &mut ChapterList,
    pictures: &mut Vec<AttachedPicture>,
) -> Result<(), ProbeError> {
    let invalid = || ProbeError::invalid(OGG, "bad codec header");
    let le32 = |at: usize| {
        packet
            .get(at..at + 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let comments = match (stream.codec, stream.packets.len()) {
        (Codec::Vorbis, 0) => {
            if packet.len() != 30 || le32(7) != Some(0) {
                return Err(invalid());
            }
            stream.channels = u32::from(packet[11]);
            stream.sample_rate = le32(12).ok_or_else(invalid)?;
            stream.bit_rate = le32(20).map(i64::from).filter(|rate| *rate > 0);
            stream.params = AudioParams::vorbis(stream.channels);
            None
        }
        (Codec::Vorbis, 1) => packet.get(7..),
        (Codec::Opus, 0) => {
            if packet.len() < 19 || packet[8] & 0xF0 != 0 {
                return Err(invalid());
            }
            stream.channels = u32::from(packet[9]);
            stream.pre_skip = u32::from(u16::from_le_bytes([packet[10], packet[11]]));
            stream.sample_rate = 48_000;
            stream.params = AudioParams::opus(packet).unwrap_or_default();
            None
        }
        (Codec::Opus, 1) => Some(packet.strip_prefix(b"OpusTags").ok_or_else(invalid)?),
        (Codec::Flac, 0) => {
            // "\x7fFLAC", major version 1, minor, header count, "fLaC",
            // then the STREAMINFO block.
            if packet.len() < 51
                || packet[5] != 1
                || u32::from_be_bytes([packet[13], packet[14], packet[15], packet[16]]) != 34
            {
                return Err(ProbeError::Unsupported("old FLAC in Ogg mapping"));
            }
            let info = &packet[17..51];
            stream.sample_rate = u32::from_be_bytes([0, info[10], info[11], info[12]]) >> 4;
            stream.channels = u32::from((info[12] >> 1) & 7) + 1;
            let bits = ((u32::from(info[12] & 1) << 4) | u32::from(info[13] >> 4)) + 1;
            stream.params = AudioParams::flac(stream.channels, bits, ChannelLayout::Unspecified);
            None
        }
        (Codec::Flac, _) => (packet.first().map(|byte| byte & 0x7F) == Some(4))
            .then(|| packet.get(4..))
            .flatten(),
        (Codec::Vorbis | Codec::Opus, _) => None,
    };
    if let Some(comments) = comments
        && let Some(found) = VorbisComment::read(comments, &mut stream.tags, chapters)
    {
        pictures.extend(found.pictures);
        stream.vorbis_fields.extend(found.fields);
    }
    stream.packets.push(packet.to_vec());
    Ok(())
}

/// The last granule of each stream, from the pages in the final
/// `MAX_PAGE_SIZE` bytes (`ogg_get_length`).
fn read_last_granules<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
    streams: &mut [OggStream],
) -> Result<(), ProbeError> {
    let mut position = file_size.saturating_sub(MAX_PAGE_SIZE);
    while let Some(page) = read_page(reader, position, file_size)? {
        position = page.next;
        let Some(stream) = streams
            .iter_mut()
            .find(|stream| stream.serial == page.serial)
        else {
            return Err(ProbeError::Unsupported("chained Ogg"));
        };
        if page.granule != u64::MAX && page.granule != 0 {
            stream.last_granule = Some(page.granule);
        }
    }
    Ok(())
}

/// The next valid page at or after `position` (resynchronising on "OggS"
/// and skipping pages with a bad CRC or version). The search gives up past
/// a page's length of bytes, as ffmpeg's does, and after
/// [`MAX_BAD_PAGES`] bad ones: each costs a page's read and CRC, and a
/// file of "OggS" at every byte would otherwise cost that per byte.
fn read_page<R: Read + Seek>(
    reader: &mut R,
    mut position: u64,
    file_size: u64,
) -> Result<Option<Page>, ProbeError> {
    let search_end = position.saturating_add(MAX_PAGE_SIZE);
    let mut bad_pages = 0;
    loop {
        let window = byte_cursor::read_at(reader, position, MAX_PAGE_SIZE + 4)?;
        let Some(sync) = window.windows(4).position(|bytes| bytes == b"OggS") else {
            return Ok(None);
        };
        let start = position + sync as u64;
        // The page from the window when it lies inside it (a page is at
        // most 65,307 bytes): reading it again cost a seek and three
        // reads per page.
        let in_window = &window[sync..];
        let read = |reader: &mut R, offset: usize, length: usize| -> Result<Vec<u8>, ProbeError> {
            match in_window.get(offset..offset + length) {
                Some(bytes) => Ok(bytes.to_vec()),
                None => byte_cursor::read_at(reader, start + offset as u64, length as u64),
            }
        };
        let head = read(reader, 0, 27)?;
        if head.len() < 27 {
            return Ok(None);
        }
        let count = usize::from(head[26]);
        let segments = read(reader, 27, count)?;
        if segments.len() < count {
            return Ok(None);
        }
        let size: usize = segments.iter().map(|segment| usize::from(*segment)).sum();
        let body = read(reader, 27 + count, size)?;
        if body.len() < size {
            return Ok(None);
        }
        let size = size as u64;
        let mut checked = head.clone();
        checked[22..26].fill(0);
        checked.extend_from_slice(&segments);
        checked.extend_from_slice(&body);
        let stored = u32::from_le_bytes([head[22], head[23], head[24], head[25]]);
        if crc32(&checked) != stored || head[4] != 0 {
            position = start + 1;
            bad_pages += 1;
            if position >= file_size || position > search_end || bad_pages >= MAX_BAD_PAGES {
                return Ok(None);
            }
            continue;
        }
        return Ok(Some(Page {
            position: start,
            flags: head[5],
            granule: u64::from_le_bytes(head[6..14].try_into().unwrap_or_default()),
            serial: u32::from_le_bytes([head[14], head[15], head[16], head[17]]),
            segments,
            body,
            next: start + 27 + count as u64 + size,
        }));
    }
}

/// Ogg's CRC-32: polynomial 0x04C11DB7, not reflected, starting at 0.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0_u32;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn stream_info(index: usize, stream: &OggStream) -> StreamInfo {
    let codec = match stream.codec {
        Codec::Vorbis => codec_names::VORBIS,
        Codec::Opus => codec_names::OPUS,
        Codec::Flac => codec_names::FLAC,
    };
    let tags = stream.tags.clone();
    let mut info = StreamInfo {
        index,
        codec_name: Some(codec.name.to_owned()),
        codec_long_name: Some(codec.long_name.to_owned()),
        codec_type: Some("audio".to_owned()),
        codec_tag_string: Some(CodecTag::default().text()),
        codec_tag: Some(CodecTag::default().hex()),
        sample_rate: Some(stream.sample_rate.to_string()),
        channels: Some(stream.channels),
        r_frame_rate: Some(Rational::UNKNOWN.to_string()),
        avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
        time_base: Some(time_base(stream).to_string()),
        bit_rate: stream.bit_rate.map(|rate| rate.to_string()),
        tags: tags.into_map(),
        ..StreamInfo::default()
    };
    stream.params.apply(&mut info);
    info
}

fn time_base(stream: &OggStream) -> Rational {
    if stream.sample_rate > 0 {
        Rational {
            num: 1,
            den: i64::from(stream.sample_rate),
        }
    } else {
        Rational {
            num: 1,
            den: 90_000,
        }
    }
}

/// Start and duration as `ogg_get_length` and the codecs' first-page
/// handling leave them.
fn stream_timing(stream: &OggStream) -> StreamTiming {
    let last = stream
        .last_granule
        .and_then(|granule| i64::try_from(granule).ok());
    let first_page = stream
        .first_page
        .as_ref()
        .map(|(granule, packets, _)| (*granule, packets.as_slice()));
    let (start, duration) = match stream.codec {
        Codec::Vorbis => {
            let start = first_page.map_or(0, |(granule, packets)| {
                vorbis_start(stream, granule, packets)
            });
            (Some(start), last.map(|last| last - start))
        }
        Codec::Opus => {
            let start =
                first_page.map_or(Some(0), |(granule, packets)| opus_start(granule, packets));
            (start, last)
        }
        Codec::Flac => (Some(0), last),
    };
    StreamTiming {
        time_base: time_base(stream),
        start,
        duration,
        is_text: false,
        bit_rate: stream.bit_rate,
    }
}

/// `vorbis_packet`'s first page: the page granule less the page's packet
/// durations, at least 0.
fn vorbis_start(stream: &OggStream, granule: u64, packets: &[Vec<u8>]) -> i64 {
    let (Some(identification), Some(setup)) = (stream.packets.first(), stream.packets.get(2))
    else {
        return 0;
    };
    let Some(mut parser) = VorbisParser::new(identification, setup) else {
        return 0;
    };
    let Ok(granule) = i64::try_from(granule) else {
        return 0;
    };
    parser.reset();
    let mut duration = 0_i64;
    for packet in packets {
        match parser.duration(packet) {
            Some(samples) => duration += i64::from(samples),
            None => {
                duration = granule;
                break;
            }
        }
    }
    if granule == 0 && duration != 0 {
        0
    } else {
        (granule - duration).max(0)
    }
}

/// `opus_packet`'s first page: the page granule less the page's packet
/// durations (not clamped).
fn opus_start(granule: u64, packets: &[Vec<u8>]) -> Option<i64> {
    let granule = i64::try_from(granule).ok()?;
    let duration: i64 = packets
        .iter()
        .filter_map(|packet| vorbis_parser::opus_duration(packet))
        .map(i64::from)
        .sum();
    Some(granule - duration)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(flags: u8, segments: &[u8]) -> Page {
        let size: usize = segments.iter().map(|segment| usize::from(*segment)).sum();
        Page {
            position: 0,
            flags,
            granule: 0,
            serial: 1,
            segments: segments.to_vec(),
            body: (0..size)
                .map(|byte| u8::try_from(byte % 251).unwrap_or(0))
                .collect(),
            next: 0,
        }
    }

    #[test]
    fn packets_span_pages_and_orphan_tails_are_dropped() {
        let mut stream = new_stream(&Page {
            body: b"OpusHead".to_vec(),
            ..page(FLAG_FIRST, &[8])
        })
        .expect("opus");
        // A packet of 255 + 10 bytes split across two pages, then one more.
        let first = packets(&mut stream, &page(0, &[5, 255]));
        assert_eq!(first.len(), 1);
        assert_eq!(stream.partial.len(), 255);
        let second = packets(&mut stream, &page(FLAG_CONTINUED, &[10, 7]));
        assert_eq!(
            second
                .iter()
                .map(|(packet, _)| packet.len())
                .collect::<Vec<_>>(),
            [265, 7]
        );
        // Starting inside a packet: its tail is not a packet.
        stream.partial.clear();
        let orphan = packets(&mut stream, &page(FLAG_CONTINUED, &[255, 3, 9]));
        assert_eq!(
            orphan
                .iter()
                .map(|(packet, _)| packet.len())
                .collect::<Vec<_>>(),
            [9]
        );
    }

    #[test]
    fn crc_of_an_empty_page_header() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"OggS"), 0x5FB0_A94F);
    }

    /// Counts the bytes read through it.
    struct Counting<R> {
        inner: R,
        read: u64,
    }

    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.inner.read(buffer)?;
            self.read += count as u64;
            Ok(count)
        }
    }

    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(position)
        }
    }

    #[test]
    fn a_search_through_bad_pages_gives_up() {
        // "OggS" every eight bytes, no page valid.
        let file: Vec<u8> = b"OggS\0\0\0\0".repeat(1 << 17);
        let size = file.len() as u64;
        let mut reader = Counting {
            inner: std::io::Cursor::new(file),
            read: 0,
        };
        assert!(read_page(&mut reader, 0, size).expect("reads").is_none());
        assert!(
            reader.read < 4 * 1024 * 1024,
            "{} bytes read for one search",
            reader.read
        );
    }
}
