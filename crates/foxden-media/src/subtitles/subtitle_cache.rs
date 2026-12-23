//! `SubtitleCache`: a media source's folder in Jellyfin's subtitle cache
//! (`PathManager.GetSubtitleFolderPath`: `<DataPath>/subtitles/<id[..2]>/<id>`,
//! the id hyphenated), where extracted tracks are kept as
//! `<stream index>.<extension>` (`GetSubtitlePath`).
//!
//! ADR 0021: the scan's probe fills it with the text tracks
//! (`store_extracted`), the first playback request with the image tracks
//! too, and a record of the source file's size and modification time (and
//! whether image tracks were included), written after the tracks, tells
//! whether they still belong to the file (`is_current`). Jellyfin
//! keeps no such record; a cache whose record is missing or differs is
//! stale and extracted again.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::UNIX_EPOCH;

use foxden_probe::ProbeResult;
use uuid::Uuid;

use crate::remux_error::RemuxError;
use crate::subtitles::extracted_format::ExtractedFormat;
use crate::subtitles::subtitle_extraction;
use crate::subtitles::subtitle_extraction::TrackContent;

/// The record's file name (not a track: tracks are named by stream index).
const RECORD_NAME: &str = "source.txt";
/// The record's last line when the image tracks were extracted too.
const IMAGES_LINE: &str = "images\n";

/// Why a cache could not be filled.
#[derive(Debug, thiserror::Error)]
pub enum SubtitleCacheError {
    #[error("extracting subtitles failed: {0}")]
    Extract(#[from] RemuxError),
    #[error("probing the source failed: {0}")]
    Probe(String),
    #[error("{action} {path} failed: {source}")]
    File {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl SubtitleCacheError {
    fn file(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::File {
            action,
            path,
            source,
        }
    }
}

/// A media source's subtitle cache folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCache {
    folder: PathBuf,
}

impl SubtitleCache {
    /// The folder of `media_source_id` below `data_path` (Jellyfin's
    /// `DataPath`, `ServerPaths::internal_data_dir`).
    #[must_use]
    pub fn new(data_path: &Path, media_source_id: Uuid) -> Self {
        let id = media_source_id.hyphenated().to_string();
        Self {
            folder: data_path.join("subtitles").join(&id[..2]).join(&id),
        }
    }

    /// The folder (`GetSubtitleFolderPath`).
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where stream `stream_index` is cached in `format`.
    #[must_use]
    pub fn track_path(&self, stream_index: usize, format: ExtractedFormat) -> PathBuf {
        self.folder
            .join(format!("{stream_index}.{}", format.extension()))
    }

    /// Whether the cached tracks were extracted from `source` as it is now
    /// (same size and modification time), with its image tracks too when
    /// `images`.
    #[must_use]
    pub fn is_current(&self, source: &Path, images: bool) -> bool {
        let Ok(stamp) = source_record(source) else {
            return false;
        };
        let Ok(record) = fs::read_to_string(self.folder.join(RECORD_NAME)) else {
            return false;
        };
        let with_images = format!("{stamp}{IMAGES_LINE}");
        record == with_images || !images && record == stamp
    }

    /// Extracts the tracks of `source` again (probing it first) unless the
    /// cache is current; `true` when it extracted.
    ///
    /// # Errors
    /// The file cannot be probed, read or demuxed, or the cache cannot be
    /// written.
    pub fn ensure_current(&self, source: &Path, images: bool) -> Result<bool, SubtitleCacheError> {
        if self.is_current(source, images) {
            return Ok(false);
        }
        let probe = foxden_probe::probe_file(source)
            .map_err(|error| SubtitleCacheError::Probe(error.to_string()))?;
        self.store_extracted(source, &probe, images)?;
        Ok(true)
    }

    /// Extracts the text tracks (and with `images` the image tracks) of
    /// the probed file at `source` this crate writes natively, replacing
    /// what the folder held for them, and then records the file; returns
    /// how many tracks were written (none for a file without such tracks,
    /// whose folder is left alone).
    ///
    /// # Errors
    /// The file cannot be read or demuxed, or the cache cannot be written.
    pub fn store_extracted(
        &self,
        source: &Path,
        probe: &ProbeResult,
        images: bool,
    ) -> Result<usize, SubtitleCacheError> {
        let requests = subtitle_extraction::requests(probe, images);
        if requests.is_empty() {
            return Ok(0);
        }
        let mut record =
            source_record(source).map_err(SubtitleCacheError::file("reading", source))?;
        if images {
            record.push_str(IMAGES_LINE);
        }
        let record_path = self.folder.join(RECORD_NAME);
        match fs::remove_file(&record_path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(SubtitleCacheError::file("removing", &record_path)(error));
            }
            _ => {}
        }
        let start = subtitle_extraction::probe_start_time(probe);
        fs::create_dir_all(&self.folder)
            .map_err(SubtitleCacheError::file("creating", &self.folder))?;
        // Picture tracks spill into the cache folder itself, so keeping
        // one is a rename.
        let tracks = subtitle_extraction::extract(source, start, &requests, Some(&self.folder))?;
        let count = tracks.len();
        for track in tracks {
            let path = self.track_path(track.stream_index, track.format);
            match track.content {
                TrackContent::Bytes(bytes) => write_replacing(&path, &bytes)?,
                TrackContent::File(file) => {
                    file.persist(&path).map_err(|error| {
                        SubtitleCacheError::file("renaming", &path)(error.error)
                    })?;
                }
            }
        }
        write_replacing(&record_path, record.as_bytes())?;
        Ok(count)
    }
}

/// The record of `source`: its size and modification time (nanoseconds
/// since the Unix epoch).
fn source_record(source: &Path) -> io::Result<String> {
    let metadata = fs::metadata(source)?;
    let modified = metadata.modified()?;
    let nanos = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    Ok(format!("size={}\nmodified={nanos}\n", metadata.len()))
}

/// Writes `bytes` to `path` through a temporary file renamed over it, so
/// readers see the old content or the new, never a part; each write has a
/// temporary file of its own, so two writers never mix.
fn write_replacing(path: &Path, bytes: &[u8]) -> Result<(), SubtitleCacheError> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}-{write}.partial", std::process::id()));
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, bytes).map_err(SubtitleCacheError::file("writing", &temporary))?;
    fs::rename(&temporary, path).map_err(SubtitleCacheError::file("renaming", &temporary))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use uuid::Uuid;

    use super::SubtitleCache;
    use crate::subtitles::extracted_format::ExtractedFormat;

    #[test]
    fn jellyfin_paths() {
        let id = Uuid::from_u128(0x27b4_761e_d47f_42c3_0be9_2677_56a9_d9c1);
        let cache = SubtitleCache::new(Path::new("/data"), id);
        assert_eq!(
            cache.track_path(3, ExtractedFormat::Srt),
            Path::new("/data/subtitles/27/27b4761e-d47f-42c3-0be9-267756a9d9c1/3.srt")
        );
        assert_eq!(
            cache.track_path(4, ExtractedFormat::PgsSub),
            Path::new("/data/subtitles/27/27b4761e-d47f-42c3-0be9-267756a9d9c1/4.sup")
        );
    }
}
