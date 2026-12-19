//! `SubtitleExtractions`: the subtitle cache with one extraction per media
//! source at a time (Jellyfin locks each output path), shared by the
//! scan's queue and subtitle requests, so a request that finds the cache
//! missing or stale waits for an extraction already running instead of
//! starting its own (ADR 0021).
//!
//! Scans only queue the files they probed (`queue_probed`): extracting
//! means reading a Matroska file nearly in full, so one worker
//! (`run_queue`, at background priority) does it after them, a file at a
//! time, and a scan never waits for it.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::MediaSource;
use foxden_media::subtitles::SubtitleCache;
use foxden_media::subtitles::subtitle_extraction;
use foxden_probe::ProbeResult;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::ApiError;
use crate::state::key_gates::KeyGates;

/// Where a subtitle stream's cached track comes from: the file extracted
/// and its cache folder's id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    gates: KeyGates<Uuid>,
    /// Files queued and not yet started (one is not queued twice).
    pending: Mutex<HashSet<CacheTarget>>,
    sender: mpsc::UnboundedSender<CacheTarget>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<CacheTarget>>>,
}

impl SubtitleExtractions {
    /// The cache below `data_path` (`ServerPaths::internal_data_dir`).
    #[must_use]
    pub fn new(data_path: PathBuf) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            data_path,
            gates: KeyGates::default(),
            pending: Mutex::new(HashSet::new()),
            sender,
            receiver: Mutex::new(Some(receiver)),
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
        let turn = self.gates.turn(media_source_id).await;
        let cache = self.cache(media_source_id);
        let path = source.to_path_buf();
        let checked = tokio::task::spawn_blocking(move || {
            let result = cache.ensure_current(&path, images);
            (cache, result)
        })
        .await;
        drop(turn);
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

    /// Queues a file a scan probed when it has tracks to extract (its
    /// text tracks; image tracks wait for playback).
    pub fn queue_probed(&self, media_source_id: Uuid, source: &Path, probe: &ProbeResult) {
        if subtitle_extraction::requests(probe, false).is_empty() {
            return;
        }
        let target = CacheTarget {
            id: media_source_id,
            file: source.to_path_buf(),
        };
        let added = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(target.clone());
        if added {
            // Without a worker (tests, shutdown) the file waits for playback.
            let _ = self.sender.send(target);
        }
    }

    /// Works through the queue until the server stops (once: a second
    /// call returns at once). Run it on the background runtime: each file
    /// is read nearly in full. A file already current (a playback got to
    /// it first) is only checked.
    pub async fn run_queue(&self) {
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut receiver) = receiver else {
            return;
        };
        while let Some(target) = receiver.recv().await {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&target);
            if let Err(error) = self.current_cache(target.id, &target.file, false).await {
                tracing::warn!(file = %target.file.display(), ?error, "cannot extract subtitles");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn media(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/media")
            .join(name)
    }

    #[tokio::test]
    async fn the_queue_extracts_after_the_scan() {
        let data = tempfile::tempdir().expect("temp dir");
        let extractions = Arc::new(SubtitleExtractions::new(data.path().to_path_buf()));
        let with_text = media("ass_vtt_subs.mkv");
        let without = media("ac3_51.mkv");
        let (text_id, plain_id) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, path) in [(text_id, &with_text), (plain_id, &without)] {
            let probe = foxden_probe::probe_file(path).expect("probe");
            extractions.queue_probed(id, path, &probe);
            extractions.queue_probed(id, path, &probe);
        }
        assert_eq!(
            extractions.pending.lock().expect("pending").len(),
            1,
            "only the file with text tracks, once"
        );
        assert!(!extractions.cache(text_id).is_current(&with_text, false));
        let worker = {
            let extractions = Arc::clone(&extractions);
            tokio::spawn(async move { extractions.run_queue().await })
        };
        for _ in 0..200 {
            if extractions.cache(text_id).is_current(&with_text, false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(extractions.cache(text_id).is_current(&with_text, false));
        assert!(extractions.pending.lock().expect("pending").is_empty());
        extractions.run_queue().await;
        worker.abort();
    }
}
