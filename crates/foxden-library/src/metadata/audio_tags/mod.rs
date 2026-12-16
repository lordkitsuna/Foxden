//! Embedded audio tags read the way ATL 7.9 reads them (ADR 0013), for
//! Jellyfin's `AudioFileProber`.

mod atl_field;
mod atl_genres;
mod atl_track;
mod audio_tag_reader;
mod embedded_lyrics;
mod id3v2_frames;
mod other_tags;
mod tag_data;

pub use atl_track::AtlTrack;
pub use atl_track::atl_track;
pub use audio_tag_reader::AudioTagOptions;
pub use audio_tag_reader::AudioTags;
pub use audio_tag_reader::CustomDelimiters;
pub use audio_tag_reader::read_audio_tags;
pub use embedded_lyrics::embedded_lyrics;
pub use tag_data::AdditionalField;
pub use tag_data::LyricsSource;
pub use tag_data::SEPARATOR;
pub use tag_data::SyncedLine;
