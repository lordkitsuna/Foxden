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

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::MediaSource;
use foxden_media::subtitles::SubtitleCache;
use foxden_media::subtitles::subtitle_cache::SubtitleCacheError;
use foxden_media::subtitles::subtitle_extraction;
use foxden_probe::ProbeResult;
use uuid::Uuid;

use crate::ApiError;

/// A source's turn to extract.
type Gate = Arc<tokio::sync::Mutex<()>>;

/// Where a subtitle stream's cached track comes from: the file extracted
/// and its cache folder's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheTarget {
    pub id: Uuid,
    pub file: PathBuf,
}

impl CacheTarget {
    /// The cache of `stream` of `source`: the source's own for its
    /// embedded tracks, one per `.mks` sidecar (their tracks' positions
    /// would clash with the video's); `None` for other sidecars (read as
    /// they are) and sources without a local path.
    #[must_use]
    pub fn of(source: &MediaSource, stream: &MediaStream) -> Option<Self> {
        let source_id = Uuid::parse_str(&source.id).ok()?;
        match stream.path.as_deref().filter(|_| stream.is_external) {
            Some(path) if is_mks(path) => Some(Self {
                id: foxden_core::md5_guid(&format!("{source_id}{path}")),
                file: PathBuf::from(path),
            }),
            Some(_) => None,
            None => Some(Self {
                id: source_id,
                file: PathBuf::from(source.path.as_deref().filter(|path| !path.is_empty())?),
            }),
        }
    }
}

/// Whether `path` is a Matroska subtitle file (`.mks`, any case).
fn is_mks(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mks"))
}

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
    /// at `source` as the file is now (its image tracks too when
    /// `images`), extracting them when not.
    ///
    /// # Errors
    /// The extraction fails (500).
    pub async fn current_cache(
        &self,
        media_source_id: Uuid,
        source: &Path,
        images: bool,
    ) -> Result<SubtitleCache, ApiError> {
        let gate = self.gate(media_source_id);
        let turn = gate.lock().await;
        let cache = self.cache(media_source_id);
        let path = source.to_path_buf();
        let checked = tokio::task::spawn_blocking(move || {
            let result = cache.ensure_current(&path, images);
            (cache, result)
        })
        .await;
        drop(turn);
        self.release(media_source_id, gate);
        let (cache, result) = checked.map_err(|error| ApiError::Internal(error.to_string()))?;
        result.map_err(|error| ApiError::Internal(error.to_string()))?;
        Ok(cache)
    }

    /// ADR 0021: when `PlaybackInfo` answers, extracts in the background
    /// every cache of `sources` that is missing or stale (with the image
    /// tracks of those that have any), so the client's subtitle requests
    /// find it ready or wait for this extraction.
    pub fn prepare(self: &Arc<Self>, sources: &[MediaSource]) {
        let mut targets: Vec<(CacheTarget, bool)> = Vec::new();
        for source in sources {
            for stream in &source.streams {
                let codec = stream.codec.as_deref().unwrap_or_default();
                let is_image = subtitle_extraction::supports_image(codec);
                if stream.kind != MediaStreamType::Subtitle
                    || !is_image && !subtitle_extraction::supports(codec)
                {
                    continue;
                }
                let Some(target) = CacheTarget::of(source, stream) else {
                    continue;
                };
                match targets.iter_mut().find(|(known, _)| *known == target) {
                    Some((_, images)) => *images |= is_image,
                    None => targets.push((target, is_image)),
                }
            }
        }
        for (target, images) in targets {
            let extractions = Arc::clone(self);
            tokio::spawn(async move {
                let prepared = extractions
                    .current_cache(target.id, &target.file, images)
                    .await;
                if let Err(error) = prepared {
                    tracing::warn!(file = %target.file.display(), ?error, "cannot extract subtitles");
                }
            });
        }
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
        let stored = self
            .cache(media_source_id)
            .store_extracted(source, probe, false);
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
