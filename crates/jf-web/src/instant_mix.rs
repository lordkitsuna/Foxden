//! Endless play (P15.10d, ADR 0035): when the queue is about to run out
//! and repeat is off, the music player appends an Instant Mix of the
//! last track (`GET /Items/{id}/InstantMix`, jellyfin-web's "Instant
//! mix"), leaving out what the queue already holds.

use crate::music_player::MusicTarget;
use crate::music_queue::QueueEntry;
use crate::track_item::TrackItems;

/// How many tracks a mix adds.
const MIX_LENGTH: u32 = 50;

/// A mix of track `id`, without the tracks in `exclude`.
pub async fn entries(target: &MusicTarget, id: &str, exclude: &[String]) -> Vec<QueueEntry> {
    let path = format!(
        "Items/{id}/InstantMix?UserId={}&Limit={MIX_LENGTH}",
        target.user_id
    );
    let Ok(answer) = target.api.get_json::<TrackItems>(&path).await else {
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
