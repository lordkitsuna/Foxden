//! `probe`: a native FLAC file (`fLaC` and metadata blocks) as ffprobe
//! reports it with ffmpeg's `flac` demuxer.

use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use crate::FormatInfo;
use crate::ProbeError;
use crate::ProbeResult;
use crate::StreamInfo;
use crate::attached_picture::AttachedPicture;
use crate::audio::AudioParams;
use crate::audio::ChannelLayout;
use crate::chapter_list::ChapterList;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::format_timing::FormatTiming;
use crate::format_timing::MICROS;
use crate::format_timing::StreamTiming;
use crate::id3v2::Id3v2;
use crate::metadata::Metadata;
use crate::probe_result;
use crate::rational::Rational;
use crate::raw_tags::RawTags;
use crate::vorbis_comment::VorbisComment;

const FLAC: &str = "FLAC";
/// The largest metadata block read (pictures included).
const BLOCK_LIMIT: u32 = 32 * 1024 * 1024;

const STREAMINFO: u8 = 0;
const SEEKTABLE: u8 = 3;
const VORBIS_COMMENT: u8 = 4;
const CUESHEET: u8 = 5;
const PICTURE: u8 = 6;

/// What the metadata blocks hold.
#[derive(Debug, Default)]
struct FlacHeader {
    sample_rate: u32,
    channels: u32,
    bits_per_sample: u32,
    /// A valid `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` comment's layout.
    channel_mask: u64,
    samples: u64,
    found_streaminfo: bool,
    tags: Metadata,
    chapters: ChapterList,
    pictures: Vec<AttachedPicture>,
    raw_tags: RawTags,
    /// Where the audio frames begin.
    data_offset: u64,
}

/// Probes a FLAC file of `file_size` bytes.
///
/// # Errors
/// Reading fails or the metadata is invalid.
pub fn probe<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<ProbeResult, ProbeError> {
    let header = read_header(reader, file_size)?;
    let time_base = if header.sample_rate > 0 {
        Rational::exact(1, i64::from(header.sample_rate))
    } else {
        Rational {
            num: 1,
            den: 90_000,
        }
    };
    let audio = audio_stream(&header, time_base);
    let mut streams = vec![audio];
    let mut pictures = Vec::new();
    for picture in &header.pictures {
        pictures.extend(picture.embedded(streams.len()));
        streams.push(picture.stream_info(streams.len()));
    }
    let mut timings = stream_timings(&streams, time_base);
    // The first frame's time is 0; there is a frame when data follows.
    if header.data_offset < file_size {
        timings[0].start = Some(0);
    }
    timings[0].duration =
        (header.samples > 0).then(|| i64::try_from(header.samples).unwrap_or(i64::MAX));
    let timing = FormatTiming::estimate(&mut timings, None, file_size, header.data_offset);
    for (stream, timing) in streams.iter_mut().zip(&timings) {
        probe_result::set_timing(stream, timing);
    }
    let format = FormatInfo {
        nb_streams: streams.len(),
        format_name: Some("flac".to_owned()),
        format_long_name: Some("raw FLAC".to_owned()),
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
        raw_tags: header.raw_tags,
        pictures,
        streams,
        chapters: header.chapters.finish(&timing),
        format,
        peak_bitrate: None,
        keyframes: None,
    })
}

/// Untimed entries: the audio in `time_base`, pictures in 1/90000.
fn stream_timings(streams: &[StreamInfo], time_base: Rational) -> Vec<StreamTiming> {
    let mut timings = Vec::new();
    for stream in streams {
        timings.push(StreamTiming {
            time_base: if stream.index == 0 {
                time_base
            } else {
                Rational {
                    num: 1,
                    den: 90_000,
                }
            },
            start: None,
            duration: None,
            is_text: false,
            bit_rate: None,
        });
    }
    timings
}

/// The FLAC stream before timing.
fn audio_stream(header: &FlacHeader, time_base: Rational) -> StreamInfo {
    let mut stream = StreamInfo {
        index: 0,
        codec_name: Some(codec_names::FLAC.name.to_owned()),
        codec_long_name: Some(codec_names::FLAC.long_name.to_owned()),
        codec_type: Some("audio".to_owned()),
        codec_tag_string: Some(CodecTag::default().text()),
        codec_tag: Some(CodecTag::default().hex()),
        sample_rate: Some(header.sample_rate.to_string()),
        channels: Some(header.channels),
        r_frame_rate: Some(Rational::UNKNOWN.to_string()),
        avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
        time_base: Some(time_base.to_string()),
        ..StreamInfo::default()
    };
    let container_layout = ChannelLayout::from_mask(header.channel_mask);
    AudioParams::flac(header.channels, header.bits_per_sample, container_layout).apply(&mut stream);
    stream
}

/// The metadata blocks, as `flac_read_header` reads them.
fn read_header<R: Read + Seek>(reader: &mut R, file_size: u64) -> Result<FlacHeader, ProbeError> {
    // ID3v2 tags in front are skipped; their tags are used only when the
    // FLAC metadata has none (`avformat_open_input`).
    let id3 = Id3v2::read(reader, file_size)?;
    let mut marker = [0_u8; 4];
    reader.seek(SeekFrom::Start(id3.end))?;
    reader.read_exact(&mut marker)?;
    if &marker != b"fLaC" {
        // Raw frames without a header: rare, left to ffprobe.
        return Err(ProbeError::Unsupported("FLAC without metadata"));
    }
    let mut header = FlacHeader::default();
    let mut position = id3.end + 4;
    loop {
        let mut block_header = [0_u8; 4];
        if position + 4 > file_size {
            return Err(ProbeError::invalid(FLAC, "metadata ends early"));
        }
        reader.read_exact(&mut block_header)?;
        position += 4;
        let last = block_header[0] & 0x80 != 0;
        let kind = block_header[0] & 0x7F;
        let size = u32::from_be_bytes([0, block_header[1], block_header[2], block_header[3]]);
        if matches!(
            kind,
            STREAMINFO | SEEKTABLE | VORBIS_COMMENT | CUESHEET | PICTURE
        ) {
            if size > BLOCK_LIMIT {
                return Err(ProbeError::Unsupported("FLAC metadata block too large"));
            }
            let mut block = vec![0_u8; usize::try_from(size).unwrap_or(0)];
            reader.read_exact(&mut block)?;
            position += u64::from(size);
            let overflow = header.block(kind, &block)?;
            if overflow > 0 {
                position += u64::from(overflow);
                reader.seek(SeekFrom::Start(position))?;
            }
        } else {
            if !header.found_streaminfo {
                return Err(ProbeError::invalid(FLAC, "STREAMINFO is not first"));
            }
            position += u64::from(size);
            reader.seek(SeekFrom::Start(position))?;
        }
        if last {
            break;
        }
    }
    header.data_offset = position;
    header.raw_tags.id3v2.clone_from(&id3.frames);
    if header.tags.is_empty() {
        header.tags = id3.metadata;
    }
    Ok(header)
}

impl FlacHeader {
    /// One supported block; returns picture bytes past its end.
    fn block(&mut self, kind: u8, block: &[u8]) -> Result<u32, ProbeError> {
        match kind {
            STREAMINFO => {
                if self.found_streaminfo || block.len() != 34 {
                    return Err(ProbeError::invalid(FLAC, "bad STREAMINFO"));
                }
                self.found_streaminfo = true;
                self.sample_rate = u32::from_be_bytes([0, block[10], block[11], block[12]]) >> 4;
                self.channels = u32::from((block[12] >> 1) & 0x07) + 1;
                self.bits_per_sample =
                    ((u32::from(block[12] & 1) << 4) | u32::from(block[13] >> 4)) + 1;
                let packed = u64::from_be_bytes([
                    block[13], block[14], block[15], block[16], block[17], block[18], block[19],
                    block[20],
                ]);
                self.samples = (packed >> 24) & ((1 << 36) - 1);
            }
            CUESHEET => self.cue_sheet(block)?,
            PICTURE => {
                if let Some(picture) = AttachedPicture::parse(block, true) {
                    let overflow = picture.overflow;
                    self.pictures.push(picture);
                    return Ok(overflow);
                }
            }
            SEEKTABLE => {}
            _ => {
                if !self.found_streaminfo {
                    return Err(ProbeError::invalid(FLAC, "STREAMINFO is not first"));
                }
                if let Some(comments) =
                    VorbisComment::read(block, &mut self.tags, &mut self.chapters)
                {
                    self.pictures.extend(comments.pictures);
                    self.raw_tags.vorbis.extend(comments.fields);
                }
                self.channel_mask_tag();
            }
        }
        Ok(0)
    }

    /// Tracks become chapters (the lead-out is not one), titled with
    /// their ISRC.
    fn cue_sheet(&mut self, block: &[u8]) -> Result<(), ProbeError> {
        let invalid = || ProbeError::invalid(FLAC, "bad CUESHEET");
        if block.len() < 431 {
            return Err(invalid());
        }
        let tracks = i32::from(block[395]) - 1;
        if tracks <= 0 {
            return Err(invalid());
        }
        let time_base = if self.sample_rate > 0 {
            Rational::exact(1, i64::from(self.sample_rate))
        } else {
            Rational {
                num: 1,
                den: 90_000,
            }
        };
        let mut at = 396;
        for _ in 0..tracks {
            if at + 36 > block.len() {
                return Err(invalid());
            }
            let start = u64::from_be_bytes(block[at..at + 8].try_into().map_err(|_| invalid())?);
            let number = block[at + 8];
            let isrc = &block[at + 9..at + 21];
            let isrc_end = isrc
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(isrc.len());
            let isrc = String::from_utf8_lossy(&isrc[..isrc_end]).into_owned();
            let indices = usize::from(block[at + 35]);
            if indices == 0 {
                return Err(invalid());
            }
            at += 36 + indices * 12;
            #[expect(clippy::cast_possible_wrap, reason = "ffmpeg reads an int64")]
            let start = start as i64;
            self.chapters
                .add(i64::from(number), time_base, start, None, Some(&isrc));
        }
        Ok(())
    }

    /// A valid `WAVEFORMATEXTENSIBLE_CHANNEL_MASK` becomes the channel
    /// layout and leaves the tags.
    fn channel_mask_tag(&mut self) {
        let key = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";
        let Some(value) = self.tags.get(key) else {
            return;
        };
        let mask = parse_c_long(value);
        if mask != 0 && mask & !0x3_FFFF == 0 {
            self.tags.set(key, None);
            self.channel_mask = u64::try_from(mask).unwrap_or(0);
        }
    }
}

/// `strtol(value, NULL, 0)`: decimal, `0x` hex or `0` octal prefix.
fn parse_c_long(value: &str) -> i64 {
    let text = value.trim_start();
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (radix, digits) =
        if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
            (16, hex)
        } else if text.len() > 1 && text.starts_with('0') {
            (8, &text[1..])
        } else {
            (10, text)
        };
    let end = digits
        .find(|character: char| !character.is_digit(radix))
        .unwrap_or(digits.len());
    let value = i64::from_str_radix(&digits[..end], radix).unwrap_or(0);
    if negative { -value } else { value }
}
