//! `ConvertedSubtitles`: the last subtitle answers made from local track
//! files (the subtitle cache's, or sidecars), so a player asking for the
//! same track again (a reload, a seek back, a second client) is answered
//! without parsing and converting it again. An answer is found by its
//! file, the file's stamp (a track extracted again is another) and the
//! conversion asked for.

use std::fs::Metadata;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::time::SystemTime;

use foxden_media::subtitles::SubtitleConversion;

/// Answers kept at most; the least recently used goes first.
const MAX_ENTRIES: usize = 16;
/// Bytes kept at most over all answers.
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// An answer larger than this is not kept.
const MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// What tells that a track file changed without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub modified: SystemTime,
    pub length: u64,
}

impl FileStamp {
    /// The stamp of `metadata`; `None` where the file system keeps no
    /// modification time.
    #[must_use]
    pub fn from_metadata(metadata: &Metadata) -> Option<Self> {
        Some(Self {
            modified: metadata.modified().ok()?,
            length: metadata.len(),
        })
    }
}

/// Which answer: the track file, its stamp, the conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedKey {
    pub file: PathBuf,
    pub stamp: FileStamp,
    pub conversion: SubtitleConversion,
}

#[derive(Debug)]
struct Entry {
    key: ConvertedKey,
    bytes: Arc<Vec<u8>>,
}

/// The kept answers, most recently used last.
#[derive(Debug, Default)]
pub struct ConvertedSubtitles {
    entries: Mutex<Vec<Entry>>,
}

impl ConvertedSubtitles {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries
            .lock()
            .expect("no code panics while holding the converted subtitles")
    }

    /// The answer kept for `key`, now the most recently used.
    #[must_use]
    pub fn get(&self, key: &ConvertedKey) -> Option<Arc<Vec<u8>>> {
        let mut entries = self.lock();
        let position = entries.iter().position(|entry| entry.key == *key)?;
        let entry = entries.remove(position);
        let bytes = Arc::clone(&entry.bytes);
        entries.push(entry);
        Some(bytes)
    }

    /// Keeps `bytes` as the answer for `key` (not when too large); older
    /// answers of the same file and conversion go, then the least
    /// recently used past the limits.
    pub fn put(&self, key: ConvertedKey, bytes: Arc<Vec<u8>>) {
        if bytes.len() > MAX_ENTRY_BYTES {
            return;
        }
        let mut entries = self.lock();
        entries.retain(|entry| !same_answer(&entry.key, &key));
        entries.push(Entry { key, bytes });
        let mut total: usize = entries.iter().map(|entry| entry.bytes.len()).sum();
        while entries.len() > MAX_ENTRIES || total > MAX_BYTES {
            let oldest = entries.remove(0);
            total -= oldest.bytes.len();
        }
    }

    /// How many answers are kept.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The same file and conversion, whatever the stamp: a newer stamp's
/// answer replaces an older one.
fn same_answer(left: &ConvertedKey, right: &ConvertedKey) -> bool {
    left.file == right.file && left.conversion == right.conversion
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;
    use std::time::SystemTime;

    use foxden_media::subtitles::SubtitleConversion;

    use super::ConvertedKey;
    use super::ConvertedSubtitles;
    use super::FileStamp;
    use super::MAX_ENTRIES;

    fn key(file: &str, format: &str, modified: SystemTime) -> ConvertedKey {
        ConvertedKey {
            file: PathBuf::from(file),
            stamp: FileStamp {
                modified,
                length: 10,
            },
            conversion: SubtitleConversion {
                format: format.to_owned(),
                start_ticks: 0,
                end_ticks: 0,
                preserve_timestamps: false,
                add_vtt_time_map: false,
            },
        }
    }

    #[test]
    fn answers_are_found_by_file_stamp_and_conversion() {
        let cache = ConvertedSubtitles::new();
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        cache.put(key("/c/a.ass", "vtt", then), Arc::new(b"one".to_vec()));
        assert_eq!(
            cache.get(&key("/c/a.ass", "vtt", then)).as_deref(),
            Some(&b"one".to_vec()),
            "kept"
        );
        assert!(
            cache.get(&key("/c/a.ass", "srt", then)).is_none(),
            "another format"
        );
        let later = then + Duration::from_secs(1);
        assert!(
            cache.get(&key("/c/a.ass", "vtt", later)).is_none(),
            "the file changed"
        );
        cache.put(key("/c/a.ass", "vtt", later), Arc::new(b"two".to_vec()));
        assert_eq!(cache.len(), 1, "the newer answer replaced the older");
    }

    #[test]
    fn the_least_recently_used_goes_first() {
        let cache = ConvertedSubtitles::new();
        let then = SystemTime::UNIX_EPOCH;
        for index in 0..MAX_ENTRIES {
            let file = format!("/c/{index}.ass");
            cache.put(key(&file, "vtt", then), Arc::new(vec![0; 4]));
        }
        assert!(
            cache.get(&key("/c/0.ass", "vtt", then)).is_some(),
            "used again"
        );
        cache.put(key("/c/new.ass", "vtt", then), Arc::new(vec![0; 4]));
        assert_eq!(cache.len(), MAX_ENTRIES, "at most {MAX_ENTRIES}");
        assert!(cache.get(&key("/c/0.ass", "vtt", then)).is_some(), "kept");
        assert!(
            cache.get(&key("/c/1.ass", "vtt", then)).is_none(),
            "the least recently used went"
        );
    }
}
