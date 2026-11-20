//! Native media probing, replaces ffprobe (L1).
//!
//! [`probe_file`] reads a media file's container and returns a
//! [`ProbeResult`] in ffprobe's shape. A container it cannot read yet is
//! [`ProbeError::Unsupported`]: the caller falls back to ffprobe, whose JSON
//! deserializes into the same type.

mod attached_picture;
mod byte_cursor;
mod chapter_list;
mod codec_names;
mod codec_tag;
mod container;
mod flac_probe;
mod format_timing;
mod matroska;
mod metadata;
mod mp4;
mod probe_error;
mod probe_result;
mod rational;
mod vorbis_comment;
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
pub use probe_error::ProbeError;
pub use probe_result::ChapterInfo;
pub use probe_result::Disposition;
pub use probe_result::FormatInfo;
pub use probe_result::ProbeResult;
pub use probe_result::StreamInfo;
pub use probe_result::seconds_text;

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
        Container::Ogg => Err(ProbeError::Unsupported("Ogg")),
        Container::Asf => Err(ProbeError::Unsupported("ASF")),
        Container::Mp3 => Err(ProbeError::Unsupported("MP3")),
        Container::Unknown => Err(ProbeError::Unsupported("unknown")),
    }
}
