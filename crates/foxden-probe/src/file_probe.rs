//! `probe_file` and `probe_reader`: sniff the container and hand the file
//! to its native prober. `probe_file_streams` leaves out what only a scan
//! keeps (a Matroska file's peak bitrate, which may walk every cluster).

use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

use crate::Container;
use crate::ProbeError;
use crate::ProbeResult;
use crate::SNIFF_LENGTH;
use crate::byte_cursor;
use crate::container;
use crate::flac_probe;
use crate::id3v2;
use crate::matroska;
use crate::mp3_probe;
use crate::mp4;
use crate::ogg_probe;
use crate::wav_probe;

/// Probes the media file at `path`.
///
/// # Errors
/// Reading fails, the container is not supported natively, or the file is
/// invalid.
pub fn probe_file(path: &Path) -> Result<ProbeResult, ProbeError> {
    probe_path(path, ProbeScope::Full)
}

/// Probes the media file at `path` for what playing it needs: its
/// streams and format. The peak bitrate is left out (`None`) where it
/// costs more than the header: a Matroska file without usable Cues has
/// every cluster read for it (2026-12-25 audit, P3#2).
///
/// # Errors
/// As [`probe_file`].
pub fn probe_file_streams(path: &Path) -> Result<ProbeResult, ProbeError> {
    probe_path(path, ProbeScope::Streams)
}

/// How much of a file a probe reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeScope {
    /// Everything the scan keeps.
    Full,
    /// The streams and format, not the peak bitrate.
    Streams,
}

fn probe_path(path: &Path, scope: ProbeScope) -> Result<ProbeResult, ProbeError> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    probe_reader_scoped(&mut BufReader::new(file), size, scope)
}

/// Probes media from a reader of `size` bytes.
///
/// # Errors
/// As [`probe_file`].
pub fn probe_reader<R: Read + Seek>(reader: &mut R, size: u64) -> Result<ProbeResult, ProbeError> {
    probe_reader_scoped(reader, size, ProbeScope::Full)
}

fn probe_reader_scoped<R: Read + Seek>(
    reader: &mut R,
    size: u64,
    scope: ProbeScope,
) -> Result<ProbeResult, ProbeError> {
    let mut head = vec![0_u8; usize::try_from(size.min(SNIFF_LENGTH as u64)).unwrap_or(0)];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut head)?;
    match container::sniff(&head) {
        Container::Mp4 => mp4::probe(reader, size),
        Container::Matroska => matroska::probe(reader, size, scope),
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
