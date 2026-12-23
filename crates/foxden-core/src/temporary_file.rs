//! Names for the temporary files a write goes through before it is
//! renamed over the real one.

use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

/// A name beside `path` that no other write uses, in this process or
/// another: `<path>.<process id>-<count>.tmp`. Two writes of one file at
/// once (two requests for the same picture, a scan and a refresh) would
/// otherwise share a temporary file, and one rename would fail.
#[must_use]
pub fn beside(path: &Path) -> PathBuf {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}-{write}.tmp", std::process::id()));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn each_write_has_a_name_of_its_own() {
        let path = Path::new("/cache/a.jpg");
        let first = super::beside(path);
        let second = super::beside(path);
        assert_ne!(first, second);
        assert_eq!(first.parent(), path.parent());
        assert!(first.to_string_lossy().starts_with("/cache/a.jpg."));
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("tmp"));
    }
}
