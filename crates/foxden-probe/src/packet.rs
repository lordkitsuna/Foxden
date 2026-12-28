//! `Packet` and `DemuxStream`: what the demuxers read, in each stream's
//! time base (ffmpeg's `AVPacket` and the stream fields a muxer needs).

use crate::rational::Rational;

/// One frame of one stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The ffprobe stream index.
    pub stream_index: usize,
    /// Presentation time; `None` when the file leaves it unknown (a
    /// Matroska block before 0; laced frames without a duration that
    /// neither a next block, the codec's frame length nor an earlier
    /// block times).
    pub pts: Option<i64>,
    /// Decode time, when the container stores one (MP4; Matroska stores
    /// presentation times only).
    pub dts: Option<i64>,
    pub duration: Option<i64>,
    /// The container marks it as a random access point.
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// A stream the demuxer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemuxStream {
    /// The ffprobe stream index.
    pub index: usize,
    pub time_base: Rational,
    /// The codec's setup data as the container stores it (Matroska
    /// `CodecPrivate`, the MP4 sample entry's configuration box).
    pub codec_private: Vec<u8>,
}
