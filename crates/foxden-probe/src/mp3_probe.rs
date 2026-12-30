//! `probe`: an MPEG audio file (MP3, MP2) as ffprobe reports it with
//! ffmpeg's `mp3` demuxer: ID3 tags, the Xing/Info/VBRI header for
//! duration, the LAME header for the encoder delay.

use std::io::Read;
use std::io::Seek;

use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::ape_tag;
use crate::audio::AudioParams;
use crate::byte_cursor;
use crate::chapter_list::ChapterList;
use crate::codec_tag::CodecTag;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::id3v1;
use crate::id3v2::Id3v2;
use crate::metadata::Metadata;
use crate::mpeg_audio_header::MpegAudioHeader;
use crate::mpeg_audio_header::SAME_HEADER_MASK;
use crate::probe_result;
use crate::rational;
use crate::rational::Rational;
use crate::raw_tags::RawTags;

/// The least common multiple of all MPEG audio sample rates.
const TIME_BASE: Rational = Rational {
    num: 1,
    den: 14_112_000,
};
/// Bytes searched for the first two consecutive frames.
const JUNK_LIMIT: u64 = 64 * 1024;
/// Frames whose bit rates must agree when the stream bit rate comes from
/// averaging frame headers.
const CONSTANT_FRAMES: usize = 64;

/// What the first frame's Xing/Info/VBRI and LAME headers say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct VbrInfo {
    frames: u32,
    bytes: u32,
    is_cbr: bool,
    /// Encoder delay plus the decoder's 529 samples, when a LAME header
    /// names the encoder.
    skip_samples: Option<u32>,
    /// The LAME encoder string, when the header's CRC matches.
    encoder: Option<String>,
}

/// The tags as stored: ID3v2 frames, an APEv2 tag and an ID3v1 tag.
fn raw_tags<R: Read + Seek>(
    reader: &mut R,
    id3: &Id3v2,
    tail: &[u8],
    file_size: u64,
) -> Result<RawTags, ProbeError> {
    Ok(RawTags {
        id3v2: id3.frames.clone(),
        id3v1: id3v1::is_tag(tail).then(|| tail.to_vec()),
        ape: ape_tag::read_tail(reader, file_size)?,
        ..RawTags::default()
    })
}

/// Probes an MPEG audio file of `file_size` bytes.
///
/// # Errors
/// Reading fails, or the file is left to ffprobe
/// ([`ProbeError::Unsupported`]: no MPEG audio frames found, compressed
/// ID3 frames, a variable bit rate without a VBR header).
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let id3 = Id3v2::read(reader, file_size)?;
    let mut tags = id3.metadata.clone();
    let tail = id3v1_tail(reader, file_size)?;
    if tags.is_empty() {
        id3v1::read(&tail, &mut tags);
    }
    let raw_tags = raw_tags(reader, &id3, &tail, file_size)?;
    let mut offset = id3.end;
    let first = header_at(reader, offset)?;
    let mut vbr = VbrInfo::default();
    let mut vbr_frame = None;
    if let Some(first) = first.filter(|header| header.layer == 3) {
        vbr = vbr_info(reader, offset, &first, file_size)?;
        if vbr.frames != 0 || vbr.bytes != 0 {
            vbr_frame = Some(first);
            offset += u64::from(first.frame_size.unwrap_or(0));
        }
    }
    let data_offset = find_frames(reader, offset, file_size)?;
    // The sniff saw only ID3 tags or an 11-bit sync: what follows may be
    // another format ffprobe reads (an ID3-tagged AC-3 or DTS file).
    let header = header_at(reader, data_offset)?.ok_or(ProbeError::Unsupported(
        "no MPEG audio frames after the ID3 tags",
    ))?;
    let samples_per_frame = vbr_frame.unwrap_or(header).samples_per_frame();
    let sample_rate = i64::from(vbr_frame.unwrap_or(header).sample_rate);
    let bit_rate = if vbr.bytes != 0 && vbr.frames != 0 && !vbr.is_cbr {
        rational::rescale(
            i64::from(vbr.bytes),
            8 * sample_rate,
            i64::from(vbr.frames) * i64::from(samples_per_frame),
        )
    } else {
        constant_bit_rate(reader, data_offset, file_size)?
    };
    let to_ticks = |samples: i64| rational::rescale(samples, TIME_BASE.den, sample_rate);
    let stream = audio_stream(&header, bit_rate, vbr.encoder.as_deref());
    let mut streams = vec![stream];
    let mut pictures = Vec::new();
    for picture in &id3.pictures {
        pictures.extend(picture.embedded(streams.len()));
        streams.push(picture.stream_info(streams.len()));
    }
    let start = vbr.skip_samples.map_or(0, |skip| to_ticks(i64::from(skip)));
    let duration =
        (vbr.frames != 0).then(|| to_ticks(i64::from(vbr.frames) * i64::from(samples_per_frame)));
    let mut timings = stream_timings(&streams, start, duration, bit_rate);
    let timing = FormatTiming::estimate(&mut timings, None, file_size, data_offset);
    for (stream, timing) in streams.iter_mut().zip(&timings) {
        probe_result::set_timing(stream, timing);
    }
    id3.private_tags(&mut tags);
    Ok(ProbeResult {
        raw_tags,
        pictures,
        format: format_info(&streams, &timing, file_size, tags),
        chapters: chapters(&id3).finish(&timing),
        streams,
        peak_bitrate: None,
        keyframes: None,
    })
}

/// The last 128 bytes, where an ID3v1 tag sits (empty in a shorter file).
fn id3v1_tail<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<Vec<u8>, ProbeError> {
    if file_size <= 128 {
        return Ok(Vec::new());
    }
    byte_cursor::read_at(reader, file_size - 128, 128)
}

/// The audio stream before timing.
fn audio_stream(header: &MpegAudioHeader, bit_rate: i64, encoder: Option<&str>) -> StreamInfo {
    let mut stream = StreamInfo {
        index: 0,
        codec_name: Some(header.codec().name.to_owned()),
        codec_long_name: Some(header.codec().long_name.to_owned()),
        codec_type: Some("audio".to_owned()),
        codec_tag_string: Some(CodecTag::default().text()),
        codec_tag: Some(CodecTag::default().hex()),
        sample_rate: Some(header.sample_rate.to_string()),
        channels: Some(header.channels),
        r_frame_rate: Some(Rational::UNKNOWN.to_string()),
        avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
        time_base: Some(TIME_BASE.to_string()),
        bit_rate: (bit_rate > 0).then(|| bit_rate.to_string()),
        ..StreamInfo::default()
    };
    // The stream's own bit rate (above) already is the first frame's or the
    // VBR header's, as ffmpeg's mp3 demuxer sets it.
    AudioParams::mpeg_audio(header.channels, &[]).apply(&mut stream);
    if let Some(encoder) = encoder {
        stream.tags.insert("encoder".to_owned(), encoder.to_owned());
    }
    stream
}

/// The audio stream starts at 0 (or after the encoder delay); pictures
/// get the file's timing later.
fn stream_timings(
    streams: &[StreamInfo],
    start: i64,
    duration: Option<i64>,
    bit_rate: i64,
) -> Vec<StreamTiming> {
    streams
        .iter()
        .map(|stream| {
            let is_audio = stream.index == 0;
            StreamTiming {
                time_base: if is_audio {
                    TIME_BASE
                } else {
                    Rational {
                        num: 1,
                        den: 90_000,
                    }
                },
                start: is_audio.then_some(start),
                duration: if is_audio { duration } else { None },
                is_text: false,
                bit_rate: (is_audio && bit_rate > 0).then_some(bit_rate),
            }
        })
        .collect()
}

fn format_info(
    streams: &[StreamInfo],
    timing: &FormatTiming,
    file_size: u64,
    tags: Metadata,
) -> FormatInfo {
    FormatInfo {
        nb_streams: streams.len(),
        format_name: Some("mp3".to_owned()),
        format_long_name: Some("MP2/3 (MPEG audio layer 2/3)".to_owned()),
        start_time: timing
            .start
            .map(|start| probe_result::seconds_text(start, 1, MICROS)),
        duration: timing
            .duration
            .map(|duration| probe_result::seconds_text(duration, 1, MICROS)),
        size: Some(file_size.to_string()),
        bit_rate: timing.bit_rate.map(|rate| rate.to_string()),
        tags: tags.into_map(),
        ..FormatInfo::default()
    }
}

/// `ff_id3v2_parse_chapters`: numbered in order, in milliseconds.
fn chapters(id3: &Id3v2) -> ChapterList {
    let mut list = ChapterList::default();
    for (number, chapter) in id3.chapters.iter().enumerate() {
        let id = i64::try_from(number).unwrap_or(i64::MAX);
        let base = Rational { num: 1, den: 1000 };
        if let Some(index) = list.add(
            id,
            base,
            i64::from(chapter.start),
            Some(i64::from(chapter.end)),
            Some(&chapter.element_id),
        ) {
            for (key, value) in chapter.tags.clone().into_map() {
                list.chapters[index].tags.set(&key, Some(&value));
            }
        }
    }
    list
}

fn header_at<R: Read + Seek>(
    reader: &mut R,
    position: u64,
) -> Result<Option<MpegAudioHeader>, ProbeError> {
    let bytes = byte_cursor::read_at(reader, position, 4)?;
    let Ok(bytes) = <[u8; 4]>::try_from(bytes.as_slice()) else {
        return Ok(None);
    };
    Ok(MpegAudioHeader::decode(u32::from_be_bytes(bytes)))
}

/// `mp3_parse_info_tag` + `mp3_parse_vbri_tag` on the frame at `base`.
fn vbr_info<R: Read + Seek>(
    reader: &mut R,
    base: u64,
    header: &MpegAudioHeader,
    file_size: u64,
) -> Result<VbrInfo, ProbeError> {
    let frame = byte_cursor::read_at(reader, base, 256)?;
    let mut info = VbrInfo::default();
    let mono = header.channels == 1;
    let offset = 4 + match (header.lsf, mono) {
        (false, false) => 32,
        (false, true) | (true, false) => 17,
        (true, true) => 9,
    };
    let long = |at: usize| {
        frame.get(at..at + 4).map_or(0, |bytes| {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    };
    let magic = frame.get(offset..offset + 4).unwrap_or_default();
    info.is_cbr = magic == b"Info";
    if magic == b"Xing" || info.is_cbr {
        let flags = long(offset + 4);
        let mut at = offset + 8;
        if flags & 1 != 0 {
            info.frames = long(at);
            at += 4;
        }
        if flags & 2 != 0 {
            info.bytes = long(at);
            at += 4;
        }
        let remaining = file_size.saturating_sub(base + 4);
        if remaining > 0 && info.bytes != 0 {
            let (low, high) = (
                remaining.min(u64::from(info.bytes)),
                remaining.max(u64::from(info.bytes)),
            );
            if remaining > u64::from(info.bytes) && high - low > low >> 4 {
                // A concatenated file: the duration comes from the bit rate.
                info.frames = 0;
            }
        }
        if flags & 4 != 0 {
            at += 100;
        }
        if flags & 8 != 0 {
            at += 4;
        }
        lame_header(&frame, at, &mut info);
    }
    if frame.get(36..40) == Some(b"VBRI".as_slice()) && frame.get(40..42) == Some([0, 1].as_slice())
    {
        info.bytes = long(46);
        info.frames = long(50);
    }
    Ok(info)
}

/// The LAME extension after the Xing fields: encoder version, delays, and
/// the CRC that decides whether the version is trusted.
fn lame_header(frame: &[u8], at: usize, info: &mut VbrInfo) {
    let Some(version) = frame.get(at..at + 9) else {
        return;
    };
    let delays_at = at + 9 + 1 + 1 + 4 + 2 + 2 + 1 + 1;
    let Some(delays) = frame.get(delays_at..delays_at + 3) else {
        return;
    };
    let delays = u32::from_be_bytes([0, delays[0], delays[1], delays[2]]);
    if [b"LAME", b"Lavf", b"Lavc"]
        .iter()
        .any(|name| version.starts_with(*name))
    {
        info.skip_samples = Some((delays >> 12) + 528 + 1);
    }
    let crc_at = delays_at + 3 + 1 + 1 + 2 + 4 + 2;
    let Some(stored) = frame.get(crc_at..crc_at + 2) else {
        return;
    };
    if crc16_a001(&frame[..crc_at]) == u16::from_be_bytes([stored[0], stored[1]]) {
        let end = version
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(version.len());
        info.encoder = Some(String::from_utf8_lossy(&version[..end]).into_owned());
    }
}

/// CRC-16 with the reflected polynomial 0xA001, starting at 0
/// (`ff_crcA001_update`).
fn crc16_a001(data: &[u8]) -> u16 {
    let mut crc = 0_u16;
    for byte in data {
        crc ^= u16::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// The first of two consecutive matching frames within 64 KiB of `offset`
/// (else `offset` itself).
fn find_frames<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    file_size: u64,
) -> Result<u64, ProbeError> {
    let window = byte_cursor::read_at(reader, offset, JUNK_LIMIT + 4 + 1441 * 2)?;
    for skip in 0..JUNK_LIMIT {
        let at = usize::try_from(skip).unwrap_or(usize::MAX);
        if offset + skip + 4 > file_size {
            return Err(ProbeError::Unsupported(
                "no two consecutive MPEG audio frames",
            ));
        }
        let Some(first) = word(&window, at).and_then(MpegAudioHeader::decode) else {
            continue;
        };
        let Some(size) = first.frame_size else {
            continue;
        };
        let next_at = at + usize::try_from(size).unwrap_or(usize::MAX);
        let next = match word(&window, next_at) {
            Some(next) => Some(next),
            None => header_word(reader, offset + skip + u64::from(size))?,
        };
        if next.is_some_and(|next| {
            MpegAudioHeader::decode(next).is_some()
                && next & SAME_HEADER_MASK == first.raw & SAME_HEADER_MASK
        }) {
            return Ok(offset + skip);
        }
    }
    Ok(offset)
}

fn word(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn header_word<R: Read + Seek>(reader: &mut R, position: u64) -> Result<Option<u32>, ProbeError> {
    Ok(word(&byte_cursor::read_at(reader, position, 4)?, 0))
}

/// The stream bit rate when no VBR header gives one: ffmpeg averages the
/// frame headers it parses, which is only predictable when they agree.
fn constant_bit_rate<R: Read + Seek>(
    reader: &mut R,
    data_offset: u64,
    file_size: u64,
) -> Result<i64, ProbeError> {
    let mut position = data_offset;
    let mut rate = None;
    for _ in 0..CONSTANT_FRAMES {
        let Some(header) = header_at(reader, position)? else {
            break;
        };
        let Some(size) = header.frame_size else { break };
        match rate {
            None => rate = Some(header.bit_rate),
            Some(rate) if rate != header.bit_rate => {
                return Err(ProbeError::Unsupported(
                    "variable bit rate MP3 without a VBR header",
                ));
            }
            Some(_) => {}
        }
        position += u64::from(size);
        if position >= file_size {
            break;
        }
    }
    Ok(rate.map_or(0, i64::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_lame() {
        // CRC-16/ARC of "123456789".
        assert_eq!(crc16_a001(b"123456789"), 0xBB3D);
    }
}
