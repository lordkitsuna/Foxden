//! Native media probing, replaces ffprobe (L1).
//!
//! [`probe_file`] reads a media file's container and returns a
//! [`ProbeResult`] in ffprobe's shape. A container it cannot read yet is
//! [`ProbeError::Unsupported`]: the caller falls back to ffprobe, whose JSON
//! deserializes into the same type.

mod ape_tag;
mod attached_picture;
mod audio;
mod av1;
mod bit_reader;
mod bitrate_buckets;
mod byte_cursor;
mod chapter_list;
mod codec_names;
mod codec_tag;
mod common_vui;
mod container;
mod flac_probe;
mod format_timing;
mod h264;
mod hevc;
mod id3v1;
mod id3v1_genres;
mod id3v2;
mod matroska;
mod metadata;
mod mp3_probe;
mod mp4;
mod mpeg_audio_header;
mod mpeg_video;
mod nal_units;
mod normalizer;
mod ogg_probe;
mod packet;
mod picture_size;
mod probe_error;
mod probe_result;
mod rational;
mod raw_tags;
mod sidecar_probe;
mod video_params;
mod vorbis_comment;
mod vorbis_parser;
mod vp9;
mod wav_probe;
mod wave_format;

use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

pub use byte_cursor::ByteCursor;
pub use byte_cursor::Truncated;
pub use codec_names::CodecName;
pub use container::Container;
pub use container::SNIFF_LENGTH;
pub use container::sniff;
pub use matroska::Attachment as MatroskaAttachment;
pub use matroska::MatroskaDemuxer;
pub use matroska::attachments as matroska_attachments;
pub use mp4::Mp4Demuxer;
pub use normalizer::ProbedFile;
pub use normalizer::ProbedItem;
pub use normalizer::media_info;
pub use normalizer::media_stream;
pub use packet::DemuxStream;
pub use packet::Packet;
pub use probe_error::ProbeError;
pub use probe_result::ChapterInfo;
pub use probe_result::CpbProperties;
pub use probe_result::Disposition;
pub use probe_result::DoviRecord;
pub use probe_result::EmbeddedPicture;
pub use probe_result::FormatInfo;
pub use probe_result::ProbeResult;
pub use probe_result::SideData;
pub use probe_result::StreamInfo;
pub use probe_result::seconds_text;
pub use rational::Rational;
pub use raw_tags::ApeItem;
pub use raw_tags::Id3v2Frame;
pub use raw_tags::MatroskaSimpleTag;
pub use raw_tags::Mp4Data;
pub use raw_tags::Mp4Item;
pub use raw_tags::RawTags;
pub use raw_tags::VorbisField;
pub use sidecar_probe::probe_sidecar;

/// Probes the media file at `path`.
///
/// # Errors
/// Reading fails, the container is not supported natively, or the file is
/// invalid.
pub fn probe_file(path: &Path) -> Result<ProbeResult, ProbeError> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    probe_reader(&mut BufReader::new(file), size)
}

/// Probes media from a reader of `size` bytes.
///
/// # Errors
/// As [`probe_file`].
pub fn probe_reader<R: Read + Seek>(reader: &mut R, size: u64) -> Result<ProbeResult, ProbeError> {
    let mut head = vec![0_u8; usize::try_from(size.min(SNIFF_LENGTH as u64)).unwrap_or(0)];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut head)?;
    match sniff(&head) {
        Container::Mp4 => mp4::probe(reader, size),
        Container::Matroska => matroska::probe(reader, size),
        Container::MpegTs | Container::M2Ts => Err(ProbeError::Unsupported("MPEG-TS")),
        Container::Avi => Err(ProbeError::Unsupported("AVI")),
        Container::Wav => wav_probe::probe(reader, size),
        Container::Flac => flac_probe::probe(reader, size),
        Container::Ogg => ogg_probe::probe(reader, size),
        Container::Asf => Err(ProbeError::Unsupported("ASF")),
        Container::Mp3 => {
            if after_id3_tags(reader, size)? == *b"fLaC" {
                flac_probe::probe(reader, size)
            } else {
                mp3_probe::probe(reader, size)
            }
        }
        Container::Unknown => Err(ProbeError::Unsupported("unknown")),
    }
}

/// The four bytes after any ID3v2 tags at the start of the file.
fn after_id3_tags<R: Read + Seek>(reader: &mut R, size: u64) -> Result<[u8; 4], ProbeError> {
    let mut position = 0;
    loop {
        let head = byte_cursor::read_at(reader, position, 10)?;
        match id3v2::tag_length(&head) {
            Some(length) if position + length < size => position += length,
            _ => break,
        }
    }
    let bytes = byte_cursor::read_at(reader, position, 4)?;
    Ok(<[u8; 4]>::try_from(bytes.as_slice()).unwrap_or_default())
}
