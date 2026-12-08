//! Endless play (P15.10d, ADR 0035): when the queue is about to run out
//! and repeat is off, the music player appends an Instant Mix of the
//! last track (`GET /Items/{id}/InstantMix`, jellyfin-web's "Instant
//! mix"), leaving out what the queue already holds.

use serde::Deserialize;

use crate::music_player::MusicTarget;
use crate::music_queue::QueueEntry;

/// How many tracks a mix adds.
const MIX_LENGTH: u32 = 50;

const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// The answer's fields the queue needs.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MixAnswer {
    #[serde(default)]
    items: Vec<MixItem>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MixItem {
    id: String,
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
}

impl MixItem {
    /// The queue entry, its cover addressed as the pages address it.
    fn into_entry(self) -> QueueEntry {
        let artists = match self.artists {
            Some(artists) if !artists.is_empty() => artists.join(", "),
            _ => self.album_artist.unwrap_or_default(),
        };
        let image = self
            .album_id
            .zip(self.album_primary_image_tag)
            .map(|(album, tag)| {
                format!("Items/{album}/Images/Primary?quality=90&tag={tag}&fillWidth=300")
            });
        #[expect(
            clippy::cast_precision_loss,
            reason = "run times are far below 2^52 ticks"
        )]
        let seconds = self.run_time_ticks.unwrap_or(0) as f64 / TICKS_PER_SECOND;
        QueueEntry {
            id: self.id,
            name: self.name.unwrap_or_default(),
            artists,
            album: self.album.unwrap_or_default(),
            image,
            seconds,
        }
    }
}

/// A mix of track `id`, without the tracks in `exclude`.
pub async fn entries(target: &MusicTarget, id: &str, exclude: &[String]) -> Vec<QueueEntry> {
    let path = format!(
        "Items/{id}/InstantMix?UserId={}&Limit={MIX_LENGTH}",
        target.user_id
    );
    let Ok(answer) = target.api.get_json::<MixAnswer>(&path).await else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in answer.items {
        if !exclude.contains(&item.id) {
            entries.push(item.into_entry());
        }
    }
    entries
}
