//! `probe`: a WAV (RIFF, RF64, BW64) file as ffprobe reports it with
//! ffmpeg's `wav` demuxer (`wav_read_header`). Formats other than PCM,
//! A-law and µ-law, and files with an ID3 chunk or compressed audio
//! hidden in PCM (S/PDIF, DTS), are left to ffprobe.

use std::io::Read;
use std::io::Seek;

use crate::CodecName;
use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::audio::AudioParams;
use crate::audio::ChannelLayout;
use crate::byte_cursor;
use crate::chapter_list::ChapterList;
use crate::codec_names;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::metadata::Metadata;
use crate::probe_result;
use crate::rational::Rational;
use crate::raw_tags::RawTags;
use crate::wave_format;
use crate::wave_format::WaveFormat;

const WAV: &str = "WAV";
/// The largest chunk read for tags or chapters.
const CHUNK_LIMIT: u64 = 16 * 1024 * 1024;
/// Data inspected for compressed audio carried as PCM.
const SNIFF_LIMIT: u64 = 64 * 1024;

/// `wav_metadata_conv` then `ff_riff_info_conv`.
const BEXT_CONVERSIONS: [(&str, &str); 4] = [
    ("description", "comment"),
    ("originator", "encoded_by"),
    ("origination_date", "date"),
    ("origination_time", "creation_time"),
];
const INFO_CONVERSIONS: [(&str, &str); 13] = [
    ("IART", "artist"),
    ("ICMT", "comment"),
    ("ICOP", "copyright"),
    ("ICRD", "date"),
    ("IGNR", "genre"),
    ("ILNG", "language"),
    ("INAM", "title"),
    ("IPRD", "album"),
    ("IPRT", "track"),
    ("ITRK", "track"),
    ("ISFT", "encoder"),
    ("ISMP", "timecode"),
    ("ITCH", "encoded_by"),
];

/// What the chunks before the audio say.
#[derive(Debug, Default)]
struct WavHeader {
    format: Option<WaveFormat>,
    data_offset: Option<u64>,
    data_size: u64,
    data_end: u64,
    sample_count: u64,
    tags: Metadata,
    chapters: ChapterList,
}

/// Probes a WAV file of `file_size` bytes.
///
/// # Errors
/// Reading fails, the file is invalid, or it is left to ffprobe
/// ([`ProbeError::Unsupported`]).
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let mut header = read_chunks(reader, file_size)?;
    let format = header
        .format
        .ok_or_else(|| ProbeError::invalid(WAV, "no fmt chunk"))?;
    let data_offset = header
        .data_offset
        .ok_or_else(|| ProbeError::invalid(WAV, "no data chunk"))?;
    let codec = format.codec.ok_or(ProbeError::Unsupported("WAV codec"))?;
    let bits = wave_format::bits_per_sample(codec).ok_or(ProbeError::Unsupported("WAV codec"))?;
    if format.tag.0 == 1 && carries_compressed_audio(reader, data_offset, file_size)? {
        return Err(ProbeError::Unsupported("compressed audio in WAV PCM"));
    }
    let samples = sample_count(&header, &format, bits, file_size);
    let codec = repacked_float(codec, &format);
    header.tags.convert(&BEXT_CONVERSIONS);
    header.tags.convert(&INFO_CONVERSIONS);
    let time_base = Rational::exact(1, i64::from(format.sample_rate));
    let bit_rate = i64::try_from(format.bit_rate).ok().filter(|rate| *rate > 0);
    let mut stream = audio_stream(codec, &format, time_base, bit_rate);
    // PCM packets carry no timestamps, so the stream has no start.
    let mut timings = [StreamTiming {
        time_base,
        start: None,
        duration: (samples > 0).then(|| i64::try_from(samples).unwrap_or(i64::MAX)),
        is_text: false,
        bit_rate,
    }];
    let timing = FormatTiming::estimate(&mut timings, None, file_size, data_offset);
    probe_result::set_timing(&mut stream, &timings[0]);
    let format_info = FormatInfo {
        nb_streams: 1,
        format_name: Some("wav".to_owned()),
        format_long_name: Some("WAV / WAVE (Waveform Audio)".to_owned()),
        start_time: timing
            .start
            .map(|start| probe_result::seconds_text(start, 1, MICROS)),
        duration: timing
            .duration
            .map(|duration| probe_result::seconds_text(duration, 1, MICROS)),
        size: Some(file_size.to_string()),
        bit_rate: timing.bit_rate.map(|rate| rate.to_string()),
        tags: header.tags.into_map(),
        ..FormatInfo::default()
    };
    Ok(ProbeResult {
        raw_tags: RawTags::default(),
        pictures: Vec::new(),
        streams: vec![stream],
        chapters: header.chapters.finish(&timing),
        format: format_info,
        peak_bitrate: None,
        keyframes: None,
    })
}

/// The audio stream before timing.
fn audio_stream(
    codec: CodecName,
    format: &WaveFormat,
    time_base: Rational,
    bit_rate: Option<i64>,
) -> StreamInfo {
    let mut stream = StreamInfo {
        index: 0,
        codec_name: Some(codec.name.to_owned()),
        codec_long_name: Some(codec.long_name.to_owned()),
        codec_type: Some("audio".to_owned()),
        codec_tag_string: Some(format.tag.text()),
        codec_tag: Some(format.tag.hex()),
        sample_rate: Some(format.sample_rate.to_string()),
        channels: Some(u32::from(format.channels)),
        r_frame_rate: Some(Rational::UNKNOWN.to_string()),
        avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
        time_base: Some(time_base.to_string()),
        bit_rate: bit_rate.map(|rate| rate.to_string()),
        ..StreamInfo::default()
    };
    // An extensible header's mask, when it matches the channel count.
    let mut layout = ChannelLayout::from_mask(u64::from(format.channel_mask));
    if layout.channels() != Some(u32::from(format.channels)) {
        layout = ChannelLayout::Unspecified;
    }
    AudioParams::pcm(codec.name, layout).apply(&mut stream);
    stream
}

/// The RIFF chunks up to the data (and after it, when its size is known).
fn read_chunks<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<WavHeader, ProbeError> {
    let head = byte_cursor::read_at(reader, 0, 12)?;
    let wide = match head.get(..4) {
        Some(b"RIFF") => false,
        Some(b"RF64" | b"BW64") => true,
        Some(b"RIFX") => return Err(ProbeError::Unsupported("big-endian WAV")),
        _ => return Err(ProbeError::invalid(WAV, "no RIFF header")),
    };
    if head.get(8..12) != Some(b"WAVE".as_slice()) {
        return Err(ProbeError::invalid(WAV, "not WAVE"));
    }
    let mut header = WavHeader::default();
    let mut position = 12_u64;
    let mut ds64_data_size = 0;
    if wide {
        let ds64 = byte_cursor::read_at(reader, 12, 36)?;
        if ds64.get(..4) != Some(b"ds64".as_slice()) || le32(&ds64, 4) < 24 {
            return Err(ProbeError::invalid(WAV, "bad ds64 chunk"));
        }
        ds64_data_size = le64(&ds64, 16);
        header.sample_count = le64(&ds64, 24);
        position = 20 + u64::from(le32(&ds64, 4));
    }
    while position + 8 <= file_size {
        let chunk = byte_cursor::read_at(reader, position, 8)?;
        let (tag, size) = (&chunk[..4], u64::from(le32(&chunk, 4)));
        let start = position + 8;
        let Some(next) = header.chunk(reader, tag, start, size, wide.then_some(ds64_data_size))?
        else {
            break;
        };
        // Chunks are word-aligned. A size reaching past the end (an RF64
        // size near 2^64 included) ends the walk, as does one going back.
        let next = next.saturating_add(next & 1);
        if next >= file_size || next <= position {
            break;
        }
        position = next;
    }
    Ok(header)
}

impl WavHeader {
    /// One chunk; returns where the next one starts, or `None` to stop
    /// (data of unknown length runs to the end).
    fn chunk<R: Read + Seek>(
        &mut self,
        reader: &mut R,
        tag: &[u8],
        start: u64,
        size: u64,
        wide: Option<u64>,
    ) -> Result<Option<u64>, ProbeError> {
        let mut next = start + size;
        match tag {
            b"fmt " => {
                if self.format.is_none() {
                    let data = byte_cursor::read_at(reader, start, size.min(CHUNK_LIMIT))?;
                    self.format = Some(
                        WaveFormat::parse(&data)
                            .ok_or(ProbeError::Unsupported("WAV format chunk"))?,
                    );
                }
            }
            b"XMA2" | b"SMV0" => return Err(ProbeError::Unsupported("XMA or SMV WAV")),
            b"ID3 " | b"id3 " => return Err(ProbeError::Unsupported("ID3 in WAV")),
            b"data" => {
                self.data_offset = Some(start);
                if let Some(ds64_data_size) = wide {
                    self.data_size = ds64_data_size;
                    next = start.saturating_add(ds64_data_size);
                    self.data_end = next;
                } else if size != 0xFFFF_FFFF && size != 0 {
                    self.data_size = size;
                    self.data_end = next;
                } else {
                    // Unknown length: the data runs to the end; stop here.
                    self.data_size = 0;
                    self.data_end = u64::MAX;
                    return Ok(None);
                }
            }
            b"fact" => {
                if self.sample_count == 0 {
                    self.sample_count =
                        u64::from(le32(&byte_cursor::read_at(reader, start, 4)?, 0));
                }
            }
            b"bext" => bext(
                &byte_cursor::read_at(reader, start, size.min(CHUNK_LIMIT))?,
                &mut self.tags,
            ),
            b"LIST" | b"list" => {
                let data = byte_cursor::read_at(reader, start, size.min(CHUNK_LIMIT))?;
                list_chunk(&data, self);
            }
            b"cue " => cue_points(
                &byte_cursor::read_at(reader, start, size.min(CHUNK_LIMIT))?,
                self,
            ),
            _ => {}
        }
        Ok(Some(next))
    }
}

/// `bext`: Broadcast WAV description fields.
fn bext(data: &[u8], tags: &mut Metadata) {
    let mut at = 0;
    for (key, length) in [
        ("description", 256),
        ("originator", 32),
        ("originator_reference", 32),
        ("origination_date", 10),
        ("origination_time", 8),
    ] {
        let Some(field) = data.get(at..at + length) else {
            return;
        };
        let text = c_string(field);
        if !text.is_empty() {
            tags.set(key, Some(&text));
        }
        at += length;
    }
    let Some(reference) = data.get(at..at + 8) else {
        return;
    };
    let reference = u64::from_le_bytes(reference.try_into().unwrap_or_default());
    tags.set("time_reference", Some(&reference.to_string()));
    at += 8;
    let version = data
        .get(at..at + 2)
        .map_or(0, |bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
    at += 2;
    if version >= 1
        && let Some(umid) = data.get(at..at + 64)
    {
        umid_tag(umid, tags);
    }
    if data.len() > 602 {
        tags.set("coding_history", Some(&c_string(&data[602..])));
    }
}

/// The SMPTE UMID as ffmpeg prints it (basic or extended), if non-zero.
fn umid_tag(umid: &[u8], tags: &mut Metadata) {
    let parts: Vec<u64> = umid
        .as_chunks::<8>()
        .0
        .iter()
        .map(|part| u64::from_be_bytes(*part))
        .collect();
    if parts.iter().all(|part| *part == 0) {
        return;
    }
    let shown = if parts[4..].iter().all(|part| *part == 0) {
        &parts[..4]
    } else {
        &parts[..]
    };
    let text: String = shown.iter().map(|part| format!("{part:016X}")).collect();
    tags.set("umid", Some(&format!("0x{text}")));
}

/// `LIST` chunks: `INFO` tags, or `adtl` labels naming cue chapters.
fn list_chunk(data: &[u8], header: &mut WavHeader) {
    let Some(kind) = data.get(..4) else { return };
    let mut at = 4;
    while at + 8 <= data.len() {
        let (code, size) = (
            &data[at..at + 4],
            usize::try_from(le32(data, at + 4)).unwrap_or(usize::MAX),
        );
        let body = data
            .get(at + 8..(at + 8).saturating_add(size).min(data.len()))
            .unwrap_or_default();
        match kind {
            b"INFO" => {
                if code != [0, 0, 0, 0] {
                    let key = String::from_utf8_lossy(code).into_owned();
                    header.tags.set(&key, Some(&c_string(body)));
                }
                at += 8 + size + (size & 1);
            }
            b"adtl" => {
                if header.chapters.chapters.is_empty() || code != b"labl" || size < 5 {
                    return;
                }
                let id = i64::from(le32(body, 0));
                let label = c_string(body.get(4..).unwrap_or_default());
                if let Some(index) = header.chapters.find(id) {
                    header.chapters.chapters[index]
                        .tags
                        .set("title", Some(&label));
                }
                at += 8 + size;
                at += at & 1;
            }
            _ => return,
        }
    }
}

/// `cue `: each point starts a chapter at its sample offset.
fn cue_points(data: &[u8], header: &mut WavHeader) {
    let Some(format) = header.format else { return };
    if data.len() < 4 {
        return;
    }
    let count = usize::try_from(le32(data, 0)).unwrap_or(usize::MAX);
    if data.len() < count.saturating_mul(24).saturating_add(4) {
        return;
    }
    let time_base = Rational::exact(1, i64::from(format.sample_rate));
    for point in data[4..4 + count * 24].as_chunks::<24>().0 {
        let id = i64::from(le32(point, 0));
        let offset = i64::from(le32(point, 20));
        header.chapters.add(id, time_base, offset, None, None);
    }
}

/// The number of samples: `fact` when plausible, else from the data size
/// (always for exact PCM).
fn sample_count(header: &WavHeader, format: &WaveFormat, bits: u64, file_size: u64) -> u64 {
    let channels = u64::from(format.channels);
    let data_size = if header.data_size > u64::MAX >> 3 {
        0
    } else {
        header.data_size
    };
    let mut samples = header.sample_count;
    if format.bit_rate > 0
        && data_size > 0
        && samples > 0
        && channels > 1
        && samples.is_multiple_of(channels)
    {
        #[expect(clippy::cast_precision_loss, reason = "ffmpeg compares in doubles")]
        let ratio = 8.0 * data_size as f64 * channels as f64 * f64::from(format.sample_rate)
            / samples as f64
            / format.bit_rate as f64;
        if (ratio - 1.0).abs() < 0.3 {
            samples /= channels;
        }
    }
    if data_size > 0
        && samples > 0
        && channels > 0
        && (data_size << 3) / samples / channels > u64::from(format.bits_per_sample) + 1
    {
        samples = 0;
    }
    // Every codec handled here has an exact sample size.
    if channels > 0 && data_size > 0 && header.data_end <= file_size {
        samples = (data_size << 3) / (channels * bits);
    }
    samples
}

/// ffmpeg's float reinterpretations of some integer PCM layouts.
fn repacked_float(codec: CodecName, format: &WaveFormat) -> CodecName {
    let four_bytes = format.block_align == format.channels.saturating_mul(4);
    if codec == codec_names::PCM_S32LE
        && four_bytes
        && format.bits_per_sample == 32
        && format.extra_size == 2
        && format.extra_word == Some(1)
    {
        codec_names::PCM_F16LE
    } else if codec == codec_names::PCM_S24LE && four_bytes && format.bits_per_sample == 24 {
        codec_names::PCM_F24LE
    } else {
        codec
    }
}

/// S/PDIF bursts or DTS frames at the start of PCM data, which ffmpeg
/// detects by probing.
fn carries_compressed_audio<R: Read + Seek>(
    reader: &mut R,
    data_offset: u64,
    file_size: u64,
) -> Result<bool, ProbeError> {
    let head = byte_cursor::read_at(
        reader,
        data_offset,
        SNIFF_LIMIT.min(file_size.saturating_sub(data_offset)),
    )?;
    let syncs: [&[u8]; 5] = [
        &[0x72, 0xF8, 0x1F, 0x4E],
        &[0x7F, 0xFE, 0x80, 0x01],
        &[0xFE, 0x7F, 0x01, 0x80],
        &[0x1F, 0xFF, 0xE8, 0x00],
        &[0xFF, 0x1F, 0x00, 0xE8],
    ];
    Ok(head.windows(4).any(|window| syncs.contains(&window)))
}

fn le32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |bytes| {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    })
}

fn le64(data: &[u8], at: usize) -> u64 {
    data.get(at..at + 8).map_or(0, |bytes| {
        u64::from_le_bytes(bytes.try_into().unwrap_or_default())
    })
}

/// Text up to the first NUL.
fn c_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    /// An RF64 file whose `ds64` data size reaches to 2^64: the chunk
    /// walk ends instead of wrapping round to the start.
    #[test]
    fn a_data_size_near_two_to_the_64_ends_the_walk() {
        let mut file = Vec::new();
        file.extend_from_slice(b"RF64\xFF\xFF\xFF\xFFWAVE");
        file.extend_from_slice(b"ds64");
        file.extend_from_slice(&28_u32.to_le_bytes());
        file.extend_from_slice(&0_u64.to_le_bytes());
        file.extend_from_slice(&u64::MAX.to_le_bytes());
        file.extend_from_slice(&0_u64.to_le_bytes());
        file.extend_from_slice(&0_u32.to_le_bytes());
        file.extend_from_slice(b"fmt ");
        file.extend_from_slice(&16_u32.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&2_u16.to_le_bytes());
        file.extend_from_slice(&48_000_u32.to_le_bytes());
        file.extend_from_slice(&192_000_u32.to_le_bytes());
        file.extend_from_slice(&4_u16.to_le_bytes());
        file.extend_from_slice(&16_u16.to_le_bytes());
        file.extend_from_slice(b"data\xFF\xFF\xFF\xFF");
        file.extend_from_slice(&[0; 64]);
        let size = u64::try_from(file.len()).expect("small");
        let header = super::read_chunks(&mut Cursor::new(file), size).expect("reads");
        assert!(header.format.is_some());
        assert_eq!(header.data_end, u64::MAX);
    }
}
