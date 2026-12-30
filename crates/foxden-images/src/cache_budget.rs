//! `CacheBudget`: the most disk the processed-image cache may take. Its
//! file names come from the requests (sizes, quality, blur, formats), and
//! anyone may ask for pictures, so the number of files has no natural
//! bound. Past the budget the least recently used files are deleted down
//! to three quarters of it; a file read again is marked used (at most
//! daily), and one deleted is simply made again when asked for.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::SystemTime;

/// How stale a file's time may get before a read marks it used.
const TOUCH_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The cache folder's size limit and what it holds.
#[derive(Debug)]
pub struct CacheBudget {
    folder: PathBuf,
    max_bytes: u64,
    /// Bytes in the folder; `None` until first measured.
    used: Mutex<Option<u64>>,
}

/// One cached file, for trimming.
struct CachedFile {
    path: PathBuf,
    bytes: u64,
    used: SystemTime,
}

impl CacheBudget {
    #[must_use]
    pub fn new(folder: &Path, max_bytes: u64) -> Self {
        Self {
            folder: folder.to_path_buf(),
            max_bytes,
            used: Mutex::new(None),
        }
    }

    /// Only counters are changed while the lock is held, so a poisoned
    /// one is still right enough to go on with.
    fn lock(&self) -> MutexGuard<'_, Option<u64>> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file `written`, of `bytes`, was added: trims the folder when
    /// it is now past the budget (never that file).
    pub fn added(&self, written: &Path, bytes: u64) {
        let mut used = self.lock();
        // The first measurement finds the file already written.
        let total = match *used {
            Some(used) => used + bytes,
            None => folder_bytes(&self.folder),
        };
        *used = Some(if total > self.max_bytes {
            self.trim(written)
        } else {
            total
        });
    }

    /// A cached file was read: marks it used when its time is stale.
    pub fn read(path: &Path) {
        let stale = fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > TOUCH_AFTER);
        if stale && let Ok(file) = fs::File::options().write(true).open(path) {
            let _ = file.set_modified(SystemTime::now());
        }
    }

    /// Deletes the least recently used files, but `kept`, down to three
    /// quarters of the budget; the bytes left.
    fn trim(&self, kept: &Path) -> u64 {
        let mut files = cached_files(&self.folder);
        files.sort_by_key(|file| file.used);
        let mut total: u64 = files.iter().map(|file| file.bytes).sum();
        let goal = self.max_bytes / 4 * 3;
        let mut removed = 0_usize;
        for file in files {
            if total <= goal {
                break;
            }
            if file.path != kept && fs::remove_file(&file.path).is_ok() {
                total -= file.bytes;
                removed += 1;
            }
        }
        tracing::info!(removed, bytes = total, "trimmed the image cache");
        total
    }
}

/// The bytes of the cached files below `folder`.
fn folder_bytes(folder: &Path) -> u64 {
    cached_files(folder).iter().map(|file| file.bytes).sum()
}

/// The files of the cache: one level of folders below `folder`.
fn cached_files(folder: &Path) -> Vec<CachedFile> {
    let mut files = Vec::new();
    let Ok(folders) = fs::read_dir(folder) else {
        return files;
    };
    for entry in folders.flatten() {
        let Ok(inner) = fs::read_dir(entry.path()) else {
            continue;
        };
        for file in inner.flatten() {
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            if metadata.is_file() {
                files.push(CachedFile {
                    path: file.path(),
                    bytes: metadata.len(),
                    used: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                });
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_file_is_counted_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("resized-images");
        fs::create_dir_all(folder.join("a")).expect("folders");
        let first = folder.join("a").join("first.jpg");
        fs::write(&first, [0; 10]).expect("written");
        let budget = CacheBudget::new(&folder, 1000);
        budget.added(&first, 10);
        assert_eq!(*budget.lock(), Some(10), "measured with the file in it");
        let second = folder.join("a").join("second.jpg");
        fs::write(&second, [0; 20]).expect("written");
        budget.added(&second, 20);
        assert_eq!(*budget.lock(), Some(30));
    }
}
