//! Matroska and WebM files, as ffmpeg's `matroska,webm` demuxer reports
//! them.

mod attachment;
mod cluster_sizes;
mod ebml_reader;
mod element;
mod first_blocks;
mod ids;
mod matroska_audio;
mod matroska_chapter;
mod matroska_codec;
mod matroska_probe;
mod matroska_stream;
mod matroska_tag;
mod matroska_track;
mod matroska_video;
mod segment_layout;

pub use matroska_probe::probe;
