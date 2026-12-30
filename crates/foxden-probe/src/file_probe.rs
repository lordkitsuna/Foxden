//! `probe_file` and `probe_reader`: sniff the container and hand the file
//! to its native prober. `probe_file_streams` leaves out what only a scan
//! keeps (a Matroska file's peak bitrate and keyframes, which may walk
//! every cluster).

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
/// streams and format. The peak bitrate and keyframes are left out
/// (`None`) where they cost more than the header: a Matroska file without
/// usable Cues has every cluster read for them (2026-12-25 audit, P3#2).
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
    /// The streams and format, not the peak bitrate (nor, for Matroska,
    /// the keyframes).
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
            let after_tags = after_id3_tags(reader, size)?;
            if after_tags == *b"fLaC" {
                flac_probe::probe(reader, size)
            } else if is_adts(after_tags) {
                // Raw AAC (`.aac`) shares MPEG audio's 12-bit sync; its
                // layer bits are 0, which no MPEG audio frame has.
                Err(ProbeError::Unsupported("ADTS AAC"))
            } else {
                mp3_probe::probe(reader, size)
            }
        }
        Container::Unknown => Err(ProbeError::Unsupported("unknown")),
    }
}

/// Whether `head` starts an ADTS frame header: the 12-bit sync and layer 0.
fn is_adts(head: [u8; 4]) -> bool {
    head[0] == 0xFF && head[1] & 0xF6 == 0xF0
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn adts_is_left_to_ffprobe() {
        // An ADTS header (MPEG-4 AAC LC, 44.1 kHz, stereo), then zeros: the
        // sync matches MPEG audio's, so the sniff says MP3.
        let mut bytes = vec![0xFF, 0xF1, 0x50, 0x80, 0x02, 0x1F, 0xFC];
        bytes.resize(4096, 0);
        let size = bytes.len() as u64;
        assert!(matches!(
            probe_reader(&mut Cursor::new(bytes.clone()), size),
            Err(ProbeError::Unsupported("ADTS AAC"))
        ));
        // The same after an empty ID3v2.4 tag.
        let mut tagged = b"ID3\x04\0\0\0\0\0\0".to_vec();
        tagged.extend_from_slice(&bytes);
        let size = tagged.len() as u64;
        assert!(matches!(
            probe_reader(&mut Cursor::new(tagged), size),
            Err(ProbeError::Unsupported("ADTS AAC"))
        ));
        // MPEG-1 layer 3 is not ADTS.
        assert!(!is_adts([0xFF, 0xFB, 0x90, 0x64]));
    }

    #[test]
    fn id3_tags_before_another_format_are_left_to_ffprobe() {
        // An empty ID3v2.4 tag, then an AC-3 sync frame start and zeros,
        // short and long (past the 64 KiB frame search).
        for length in [4096, 200_000] {
            let mut bytes = b"ID3\x04\0\0\0\0\0\0".to_vec();
            bytes.extend_from_slice(&[0x0B, 0x77, 0x00, 0x00]);
            bytes.resize(length, 0);
            let size = bytes.len() as u64;
            assert!(
                matches!(
                    probe_reader(&mut Cursor::new(bytes), size),
                    Err(ProbeError::Unsupported(_))
                ),
                "{length} bytes"
            );
        }
    }
}
