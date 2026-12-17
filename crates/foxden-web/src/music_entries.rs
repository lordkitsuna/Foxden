//! The music player's entries for items a page has (ADR 0035): what its
//! "Play" buttons carry, as JSON in `data-music-play` and
//! `data-music-queue`.

use foxden_model::generated::objects::BaseItemDto;
use leptos::serde_json;

use crate::item_image;
use crate::music_queue::QueueEntry;

const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// The entry for track `item`.
pub fn entry(item: &BaseItemDto) -> QueueEntry {
    let artists = match item.artists.as_deref() {
        Some(artists) if !artists.is_empty() => artists.join(", "),
        _ => item.album_artist.clone().unwrap_or_default(),
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "run times are far below 2^52 ticks"
    )]
    let seconds = item.run_time_ticks.unwrap_or(0) as f64 / TICKS_PER_SECOND;
    QueueEntry {
        id: item.id.to_string(),
        name: item.name.clone().unwrap_or_default(),
        artists,
        album: item.album.clone().unwrap_or_default(),
        image: item_image::portrait(item).map(|image| image.src(300)),
        seconds,
        has_lyrics: item.has_lyrics,
        gain: item.normalization_gain,
        album_id: item.album_id.map(|album| album.to_string()),
    }
}

/// The entries for `tracks`, as the JSON a button carries; `None` when
/// there are none.
pub fn json(tracks: &[BaseItemDto]) -> Option<String> {
    if tracks.is_empty() {
        return None;
    }
    let entries: Vec<QueueEntry> = tracks.iter().map(entry).collect();
    serde_json::to_string(&entries).ok()
}
