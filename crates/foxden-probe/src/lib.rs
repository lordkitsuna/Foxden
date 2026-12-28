//! Native media probing, replaces ffprobe (L1).
//!
//! [`probe_file`] reads a media file's container and returns a
//! [`ProbeResult`] in ffprobe's shape. A file it cannot read yet is
//! [`ProbeError::Unsupported`]: the caller may run ffprobe on it
//! (foxden-media's `FfprobeRunner`; a library scan does, ADR 0009) and
//! read the answer with [`ProbeResult::from_ffprobe_json`] into the same
//! type.

mod ape_tag;
mod attached_picture;
mod audio;
pub mod av1;
mod bit_reader;
mod bitrate_buckets;
mod byte_cursor;
mod chapter_list;
mod codec_names;
mod codec_tag;
mod common_vui;
mod container;
mod ffprobe_json;
mod file_probe;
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

pub use byte_cursor::ByteCursor;
pub use byte_cursor::Truncated;
pub use codec_names::CodecName;
pub use container::Container;
pub use container::SNIFF_LENGTH;
pub use container::sniff;
pub use file_probe::ProbeScope;
pub use file_probe::probe_file;
pub use file_probe::probe_file_streams;
pub use file_probe::probe_reader;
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
pub use rational::rescale;
pub use raw_tags::ApeItem;
pub use raw_tags::Id3v2Frame;
pub use raw_tags::MatroskaSimpleTag;
pub use raw_tags::Mp4Data;
pub use raw_tags::Mp4Item;
pub use raw_tags::RawTags;
pub use raw_tags::VorbisField;
pub use sidecar_probe::probe_sidecar;
