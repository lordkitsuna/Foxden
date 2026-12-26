//! `HlsSources`: the item and media source an HLS request plays, kept
//! for a few seconds per user, item and source. A playback asks for its
//! playlists and then a segment every few seconds, and each request
//! built its job from the item, its media rows and its versions loaded
//! again (2026-12-25 audit, P3#9). A request within `LIFETIME` of the
//! last one for the same user, item and source reuses what that one
//! loaded. Every change that could take access away or change a source
//! empties it at once (`clear`): an item added, changed or removed (all
//! go through `LibraryChangeNotifier::record`), a user's policy changed
//! or the user deleted, a library's folders or options changed. A load
//! that was under way during a `clear` is not kept (`generation`), so
//! nothing loaded before a change outlives it. The token, the user's
//! state and permissions are checked on every request regardless.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::Duration;
use std::time::Instant;

use foxden_core::Item;
use foxden_media::media_source::MediaSource;
use uuid::Uuid;

/// How long a loaded source serves the requests after it.
const LIFETIME: Duration = Duration::from_secs(10);
/// Sources kept at most; the oldest goes first.
const MAX_ENTRIES: usize = 64;

/// Whose request for which source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSourceKey {
    /// The caller's user; `None` for an API key.
    pub user_id: Option<Uuid>,
    pub item_id: Uuid,
    /// `mediaSourceId` as asked (`None`: the first source).
    pub media_source_id: Option<String>,
}

/// An item and the source of it a request chose.
#[derive(Debug, Clone)]
pub struct HlsSource {
    pub item: Item,
    pub source: MediaSource,
}

#[derive(Debug)]
struct Entry {
    key: HlsSourceKey,
    loaded: Instant,
    found: HlsSource,
}

/// Which `clear` a load started after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generation(u64);

#[derive(Debug, Default)]
struct Kept {
    /// Oldest first.
    entries: Vec<Entry>,
    /// Counts the `clear`s.
    generation: u64,
}

/// The sources loaded in the last `LIFETIME`.
#[derive(Debug, Default)]
pub struct HlsSources {
    kept: Mutex<Kept>,
}

impl HlsSources {
    /// The source `key` names, loaded less than `LIFETIME` before `now`.
    #[must_use]
    pub fn get(&self, key: &HlsSourceKey, now: Instant) -> Option<HlsSource> {
        let mut kept = self.lock();
        kept.entries
            .retain(|entry| now.saturating_duration_since(entry.loaded) < LIFETIME);
        kept.entries
            .iter()
            .find(|entry| entry.key == *key)
            .map(|entry| entry.found.clone())
    }

    /// The generation a load starting now belongs to: read it before
    /// loading, give it to `insert` after.
    #[must_use]
    pub fn generation(&self) -> Generation {
        Generation(self.lock().generation)
    }

    /// Keeps `found` for `key`, loaded at `now`, unless a `clear` came
    /// since `started` (what was loaded may predate the change).
    pub fn insert(&self, key: HlsSourceKey, found: HlsSource, now: Instant, started: Generation) {
        let mut kept = self.lock();
        if Generation(kept.generation) != started {
            return;
        }
        kept.entries.retain(|entry| entry.key != key);
        if kept.entries.len() >= MAX_ENTRIES {
            kept.entries.remove(0);
        }
        kept.entries.push(Entry {
            key,
            loaded: now,
            found,
        });
    }

    /// Forgets every source: access or an item may have changed.
    pub fn clear(&self) {
        let mut kept = self.lock();
        kept.entries.clear();
        kept.generation = kept.generation.wrapping_add(1);
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept
            .lock()
            .expect("no code panics while holding the HLS sources")
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::ItemKind;

    use super::*;

    fn key(user: u128, source: Option<&str>) -> HlsSourceKey {
        HlsSourceKey {
            user_id: Some(Uuid::from_u128(user)),
            item_id: Uuid::from_u128(7),
            media_source_id: source.map(str::to_owned),
        }
    }

    fn found(name: &str) -> HlsSource {
        let item = Item::new(ItemId::from_uuid(Uuid::from_u128(7)), ItemKind::Movie, name);
        HlsSource {
            item,
            source: MediaSource::new("source".to_owned()),
        }
    }

    #[test]
    fn a_source_serves_its_own_key_for_its_lifetime() {
        let sources = HlsSources::default();
        let start = Instant::now();
        sources.insert(key(1, None), found("Heat"), start, sources.generation());
        let hit = sources.get(&key(1, None), start + Duration::from_secs(9));
        assert_eq!(
            hit.map(|found| found.item.names.name),
            Some("Heat".to_owned())
        );
        assert!(sources.get(&key(2, None), start).is_none(), "another user");
        assert!(
            sources.get(&key(1, Some("other")), start).is_none(),
            "another source"
        );
        assert!(
            sources.get(&key(1, None), start + LIFETIME).is_none(),
            "expired"
        );
    }

    #[test]
    fn the_oldest_goes_when_full() {
        let sources = HlsSources::default();
        let now = Instant::now();
        for user in 0..=u128::try_from(MAX_ENTRIES).expect("small") {
            sources.insert(key(user, None), found("Heat"), now, sources.generation());
        }
        assert!(sources.get(&key(0, None), now).is_none(), "dropped");
        assert!(sources.get(&key(1, None), now).is_some(), "kept");
    }

    #[test]
    fn a_clear_forgets_and_refuses_loads_from_before_it() {
        let sources = HlsSources::default();
        let now = Instant::now();
        sources.insert(key(1, None), found("Heat"), now, sources.generation());
        let started = sources.generation();
        sources.clear();
        assert!(sources.get(&key(1, None), now).is_none(), "forgotten");
        sources.insert(key(2, None), found("Heat"), now, started);
        assert!(
            sources.get(&key(2, None), now).is_none(),
            "a load under way during the clear is not kept"
        );
        sources.insert(key(2, None), found("Heat"), now, sources.generation());
        assert!(sources.get(&key(2, None), now).is_some(), "later loads are");
    }
}
