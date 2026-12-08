//! `MusicQueue`: what the music player plays (ADR 0035), kept in the
//! browser's local storage per user so that it survives a reload; a
//! `jf-music` cookie tells the server to render the player on every page
//! while there is one. Pages hand the player `QueueEntry` lists in their
//! buttons' `data-music-play` / `data-music-queue` attributes.

use leptos::serde_json;
use serde::Deserialize;
use serde::Serialize;
use web_sys::HtmlDocument;
use web_sys::Storage;
use web_sys::wasm_bindgen::JsCast;

/// The cookie telling the server that this browser has a queue.
pub const MUSIC_COOKIE: &str = "jf-music";

/// One track, with what the bar shows of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: String,
    pub name: String,
    /// The artists, joined for display.
    pub artists: String,
    pub album: String,
    /// The cover's address, relative to `<base href>`.
    pub image: Option<String>,
    pub seconds: f64,
}

/// The queue, the track playing and where.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MusicQueue {
    pub entries: Vec<QueueEntry>,
    pub current: usize,
    /// Seconds into the current track.
    pub position: f64,
}

impl MusicQueue {
    /// `entries`, starting at `current` (clamped).
    pub fn new(entries: Vec<QueueEntry>, current: usize) -> Self {
        let current = current.min(entries.len().saturating_sub(1));
        Self {
            entries,
            current,
            position: 0.0,
        }
    }

    pub fn current_entry(&self) -> Option<&QueueEntry> {
        self.entries.get(self.current)
    }

    pub fn has_next(&self) -> bool {
        self.current + 1 < self.entries.len()
    }

    /// The queue kept for `user_id`, if any.
    pub fn load(user_id: &str) -> Option<Self> {
        let text = local_storage()?.get_item(&storage_key(user_id)).ok()??;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|queue| !queue.entries.is_empty())
    }

    /// Keeps the queue for `user_id` (or forgets it when empty), and sets
    /// or clears the cookie under `cookie_path`.
    pub fn save(&self, user_id: &str, cookie_path: &str) {
        let Some(storage) = local_storage() else {
            return;
        };
        let key = storage_key(user_id);
        if self.entries.is_empty() {
            drop(storage.remove_item(&key));
            set_cookie(&format!(
                "{MUSIC_COOKIE}=; Path={cookie_path}; Max-Age=0; SameSite=Lax"
            ));
        } else if let Ok(text) = serde_json::to_string(self) {
            drop(storage.set_item(&key, &text));
            set_cookie(&format!(
                "{MUSIC_COOKIE}=1; Path={cookie_path}; Max-Age=31536000; SameSite=Lax"
            ));
        }
    }
}

fn storage_key(user_id: &str) -> String {
    format!("jf-music-queue-{user_id}")
}

fn local_storage() -> Option<Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn set_cookie(cookie: &str) {
    let document = web_sys::window().and_then(|window| window.document());
    if let Some(document) = document.and_then(|document| document.dyn_into::<HtmlDocument>().ok()) {
        drop(document.set_cookie(cookie));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> QueueEntry {
        QueueEntry {
            id: id.to_owned(),
            name: String::new(),
            artists: String::new(),
            album: String::new(),
            image: None,
            seconds: 60.0,
        }
    }

    #[test]
    fn a_queue_starts_within_its_entries() {
        let queue = MusicQueue::new(vec![entry("a"), entry("b")], 5);
        assert_eq!(queue.current, 1, "clamped to the last");
        assert!(!queue.has_next(), "the last has none after it");
        let queue = MusicQueue::new(vec![entry("a"), entry("b")], 0);
        assert!(queue.has_next(), "b follows a");
        assert_eq!(MusicQueue::new(Vec::new(), 3).current, 0, "empty");
    }
}
