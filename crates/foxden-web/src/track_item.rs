//! `TrackItem`: the fields of an item the music player's queue needs
//! (an Instant Mix's tracks, a SyncPlay group's), and its queue entry.

use serde::Deserialize;

use crate::music_queue::QueueEntry;
use crate::ticks;

/// A list of items (`Items`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct TrackItems {
    #[serde(default)]
    pub items: Vec<TrackItem>,
}

/// An item, as the music player reads it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct TrackItem {
    pub id: String,
    /// `Audio` for a track.
    #[serde(default, rename = "Type")]
    kind: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    artists: Option<Vec<String>>,
    #[serde(default)]
    album_artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    album_primary_image_tag: Option<String>,
    #[serde(default)]
    run_time_ticks: Option<i64>,
    #[serde(default)]
    has_lyrics: Option<bool>,
    #[serde(default)]
    normalization_gain: Option<f32>,
}

impl TrackItem {
    /// A track (not a video or a folder).
    pub fn is_track(&self) -> bool {
        self.kind.as_deref() == Some("Audio")
    }

    /// The queue entry, its cover addressed as the pages address it.
    pub fn into_entry(self) -> QueueEntry {
        let artists = match self.artists {
            Some(artists) if !artists.is_empty() => artists.join(", "),
            _ => self.album_artist.unwrap_or_default(),
        };
        let image = self
            .album_id
            .clone()
            .zip(self.album_primary_image_tag)
            .map(|(album, tag)| {
                format!("Items/{album}/Images/Primary?quality=90&tag={tag}&fillWidth=300")
            });
        let seconds = ticks::to_seconds(self.run_time_ticks.unwrap_or(0));
        QueueEntry {
            id: self.id,
            name: self.name.unwrap_or_default(),
            artists,
            album: self.album.unwrap_or_default(),
            image,
            seconds,
            has_lyrics: self.has_lyrics,
            gain: self.normalization_gain,
            album_id: self.album_id,
        }
    }
}
