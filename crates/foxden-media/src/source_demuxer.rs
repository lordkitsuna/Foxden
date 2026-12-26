//! `SourceDemuxer`: the native demuxer for a source file (Matroska or MP4).

use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

use foxden_probe::Container;
use foxden_probe::DemuxStream;
use foxden_probe::MatroskaDemuxer;
use foxden_probe::Mp4Demuxer;
use foxden_probe::Packet;

use crate::remux_error::RemuxError;

/// `BufReader`'s own default, for reads that jump about.
const DEFAULT_BUFFER: usize = 8 * 1024;

/// A source file's demuxer.
#[derive(Debug)]
pub enum SourceDemuxer {
    /// Boxed: its cluster index makes it several times the MP4 one.
    Matroska(Box<MatroskaDemuxer<BufReader<File>>>),
    Mp4(Mp4Demuxer<BufReader<File>>),
}

impl SourceDemuxer {
    /// Opens `path` with the demuxer its content calls for.
    ///
    /// # Errors
    /// The file cannot be read, or its container is not demuxed natively.
    pub fn open(path: &Path) -> Result<Self, RemuxError> {
        Self::open_buffered(path, DEFAULT_BUFFER)
    }

    /// `open` reading through a buffer of `capacity` bytes: a pass over
    /// most of the file reads it in pieces that large, where the default
    /// suits reads that jump from place to place.
    ///
    /// # Errors
    /// The file cannot be read, or its container is not demuxed natively.
    pub fn open_buffered(path: &Path, capacity: usize) -> Result<Self, RemuxError> {
        let mut file = File::open(path).map_err(RemuxError::read)?;
        let size = file.metadata().map_err(RemuxError::read)?.len();
        let mut head =
            vec![0_u8; usize::try_from(size.min(foxden_probe::SNIFF_LENGTH as u64)).unwrap_or(0)];
        file.read_exact(&mut head).map_err(RemuxError::read)?;
        file.seek(SeekFrom::Start(0)).map_err(RemuxError::read)?;
        let reader = BufReader::with_capacity(capacity, file);
        match foxden_probe::sniff(&head) {
            Container::Matroska => Ok(Self::Matroska(Box::new(
                MatroskaDemuxer::open(reader, size).map_err(RemuxError::read)?,
            ))),
            Container::Mp4 => Ok(Self::Mp4(
                Mp4Demuxer::open(reader, size).map_err(RemuxError::read)?,
            )),
            other => Err(RemuxError::UnsupportedContainer(format!("{other:?}"))),
        }
    }

    /// Whether this is a Matroska file (presentation times only).
    #[must_use]
    pub fn is_matroska(&self) -> bool {
        matches!(self, Self::Matroska(_))
    }

    #[must_use]
    pub fn streams(&self) -> &[DemuxStream] {
        match self {
            Self::Matroska(demuxer) => demuxer.streams(),
            Self::Mp4(demuxer) => demuxer.streams(),
        }
    }

    /// Reads only the packets of `streams` (ffprobe indexes) from here on,
    /// skipping the others' data.
    pub fn select_streams(&mut self, streams: &[usize]) {
        match self {
            Self::Matroska(demuxer) => demuxer.select_streams(streams),
            Self::Mp4(demuxer) => demuxer.select_streams(streams),
        }
    }

    /// Reads the selected streams through the file's index when it lists
    /// every one of their packets (Matroska subtitles cued block by
    /// block, `MatroskaDemuxer::read_through_cues`); `next_packet` then
    /// gives those packets. `false` when it does not: `next_packet` reads
    /// on through the file. MP4 already reads selected samples through
    /// its sample table.
    ///
    /// # Errors
    /// Reading fails or the data is invalid.
    pub fn read_through_index(&mut self) -> Result<bool, RemuxError> {
        match self {
            Self::Matroska(demuxer) => demuxer.read_through_cues().map_err(RemuxError::read),
            Self::Mp4(_) => Ok(false),
        }
    }

    /// Moves before `time` (in `stream`'s time base): to the cluster or
    /// sync sample at or before it.
    ///
    /// # Errors
    /// Reading fails.
    pub fn seek(&mut self, stream: usize, time: i64) -> Result<(), RemuxError> {
        match self {
            Self::Matroska(demuxer) => demuxer
                .seek(stream, u64::try_from(time).unwrap_or(0))
                .map_err(RemuxError::read),
            Self::Mp4(demuxer) => {
                demuxer.seek(stream, time);
                Ok(())
            }
        }
    }

    /// The next packet in file order.
    ///
    /// # Errors
    /// Reading fails or the data is invalid.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, RemuxError> {
        match self {
            Self::Matroska(demuxer) => demuxer.next_packet(),
            Self::Mp4(demuxer) => demuxer.next_packet(),
        }
        .map_err(RemuxError::read)
    }
}
