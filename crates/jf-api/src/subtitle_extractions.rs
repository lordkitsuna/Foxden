//! `SubtitleExtractions`: the subtitle cache with one extraction per media
//! source at a time (Jellyfin locks each output path), shared by the
//! scan's probe hook and subtitle requests, so a request that finds the
//! cache missing or stale waits for an extraction already running
//! instead of starting its own (ADR 0021).

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use jf_media::subtitles::SubtitleCache;
use jf_media::subtitles::subtitle_cache::SubtitleCacheError;
use jf_probe::ProbeResult;
use uuid::Uuid;

use crate::ApiError;

/// A source's turn to extract.
type Gate = Arc<tokio::sync::Mutex<()>>;

/// The subtitle cache below Jellyfin's `DataPath`.
#[derive(Debug)]
pub struct SubtitleExtractions {
    data_path: PathBuf,
    gates: Mutex<HashMap<Uuid, Gate>>,
}

impl SubtitleExtractions {
    /// The cache below `data_path` (`ServerPaths::internal_data_dir`).
    #[must_use]
    pub fn new(data_path: PathBuf) -> Self {
        Self {
            data_path,
            gates: Mutex::new(HashMap::new()),
        }
    }

    /// The cache folder of `media_source_id`.
    #[must_use]
    pub fn cache(&self, media_source_id: Uuid) -> SubtitleCache {
        SubtitleCache::new(&self.data_path, media_source_id)
    }

    /// The cache of `media_source_id` once it holds the tracks of the file
    /// at `source` as the file is now, extracting them when not.
    ///
    /// # Errors
    /// The extraction fails (500).
    pub async fn current_cache(
        &self,
        media_source_id: Uuid,
        source: &Path,
    ) -> Result<SubtitleCache, ApiError> {
        let gate = self.gate(media_source_id);
        let turn = gate.lock().await;
        let cache = self.cache(media_source_id);
        let path = source.to_path_buf();
        let checked = tokio::task::spawn_blocking(move || {
            let result = cache.ensure_current(&path);
            (cache, result)
        })
        .await;
        drop(turn);
        self.release(media_source_id, gate);
        let (cache, result) = checked.map_err(|error| ApiError::Internal(error.to_string()))?;
        result.map_err(|error| ApiError::Internal(error.to_string()))?;
        Ok(cache)
    }

    /// The scan's extraction of a newly probed file (on its blocking
    /// probing thread).
    ///
    /// # Errors
    /// The extraction fails.
    pub fn store_probed(
        &self,
        media_source_id: Uuid,
        source: &Path,
        probe: &ProbeResult,
    ) -> Result<usize, SubtitleCacheError> {
        let gate = self.gate(media_source_id);
        let turn = gate.blocking_lock();
        let stored = self.cache(media_source_id).store_extracted(source, probe);
        drop(turn);
        self.release(media_source_id, gate);
        stored
    }

    fn gates(&self) -> MutexGuard<'_, HashMap<Uuid, Gate>> {
        self.gates
            .lock()
            .expect("no code panics while holding the gate map")
    }

    fn gate(&self, media_source_id: Uuid) -> Gate {
        Arc::clone(self.gates().entry(media_source_id).or_default())
    }

    /// Forgets the gate once nobody else holds or waits for it.
    fn release(&self, media_source_id: Uuid, gate: Gate) {
        let mut gates = self.gates();
        // The map's copy and `gate` are the only ones left.
        if Arc::strong_count(&gate) == 2 {
            gates.remove(&media_source_id);
        }
    }
}
