//! `MediaInfo`: what probing a media file gives: its streams, chapters and
//! container facts, and the metadata embedded in its tags (Jellyfin
//! `MediaInfo`).

use std::collections::BTreeMap;

use chrono::DateTime;
use chrono::Utc;

use crate::media_stream::MediaStream;
use crate::metadata_provider::MetadataProvider;
use crate::person::Person;
use crate::transport_stream_timestamp::TransportStreamTimestamp;
use crate::video_3d_format::Video3DFormat;

/// A probed media file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaInfo {
    /// Jellyfin's container name ("mkv", "mov,mp4,m4a,3gp,3g2,mj2", "ts").
    pub container: Option<String>,
    pub size: Option<i64>,
    /// Total bit rate in bit/s.
    pub bitrate: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub streams: Vec<MediaStream>,
    pub attachments: Vec<MediaAttachment>,
    pub chapters: Vec<Chapter>,
    pub timestamp: Option<TransportStreamTimestamp>,
    pub video_3d_format: Option<Video3DFormat>,
    pub metadata: EmbeddedMetadata,
}

/// An attachment stream (fonts, cover files) or an attached picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaAttachment {
    pub index: i32,
    pub codec: Option<String>,
    pub codec_tag: Option<String>,
    pub comment: Option<String>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
}

/// A chapter marker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chapter {
    /// Start in 100 ns ticks, rounded to whole milliseconds.
    pub start_position_ticks: i64,
    pub name: Option<String>,
    /// The picture extracted for it, if any.
    pub image: Option<ChapterImage>,
}

/// A chapter's extracted picture (`ChapterInfo.ImagePath`,
/// `ImageDateModified`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterImage {
    pub path: String,
    /// The file's write time.
    pub date_modified: DateTime<Utc>,
}

/// Item metadata read from the file's tags.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmbeddedMetadata {
    pub name: Option<String>,
    pub forced_sort_name: Option<String>,
    pub overview: Option<String>,
    pub show_name: Option<String>,
    pub album: Option<String>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub production_year: Option<i32>,
    pub premiere_date: Option<DateTime<Utc>>,
    pub official_rating: Option<String>,
    pub official_rating_description: Option<String>,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub studios: Vec<String>,
    pub people: Vec<Person>,
    pub provider_ids: BTreeMap<MetadataProvider, String>,
}
