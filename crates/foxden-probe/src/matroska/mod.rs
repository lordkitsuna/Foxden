//! Matroska and WebM files, as ffmpeg's `matroska,webm` demuxer reports
//! them.

mod attachment;
mod block_header;
mod block_keyframes;
mod cluster_sizes;
mod content_encoding;
mod cue_points;
mod ebml_reader;
mod element;
mod first_blocks;
mod ids;
mod lacing;
mod matroska_audio;
mod matroska_chapter;
mod matroska_codec;
mod matroska_demuxer;
mod matroska_probe;
mod matroska_stream;
mod matroska_tag;
mod matroska_track;
mod matroska_video;
mod packet_queue;
mod segment_layout;

pub use attachment::Attachment;
pub use matroska_demuxer::MatroskaDemuxer;
pub use matroska_probe::attachments;
pub use matroska_probe::probe;
