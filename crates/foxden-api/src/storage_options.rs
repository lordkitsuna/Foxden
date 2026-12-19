//! `StorageOptions`: where the server keeps what it makes, beyond
//! Jellyfin's paths (ADR 0071), kept in `storage.toml`; Jellyfin has no
//! counterpart. Read when the server starts: the process lock (ADR 0070)
//! makes a folder writable only from then on.

use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// The storage settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct StorageOptions {
    /// The folder trickplay sets are kept in: an absolute path, or empty
    /// for `trickplay` in the internal data folder (Jellyfin's place).
    pub trickplay_path: String,
}

impl StorageOptions {
    /// The trickplay folder these settings name, `None` for the default
    /// (also for a path that is not absolute, which a hand-edited file
    /// may hold).
    #[must_use]
    pub fn trickplay_dir(&self) -> Option<PathBuf> {
        let path = Path::new(self.trickplay_path.trim());
        path.is_absolute().then(|| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_absolute_paths_name_a_folder() {
        let mut options = StorageOptions::default();
        assert_eq!(options.trickplay_dir(), None, "empty: the default");
        options.trickplay_path = "trickplay".to_owned();
        assert_eq!(options.trickplay_dir(), None, "relative: the default");
        options.trickplay_path = " /srv/trickplay ".to_owned();
        assert_eq!(
            options.trickplay_dir(),
            Some(PathBuf::from("/srv/trickplay")),
            "trimmed"
        );
    }
}
