//! `WebFolders`: where the web clients' files are: static files served
//! under `/web/` (jellyfin-web, for instance) and our client's site
//! folder with its WASM package (ADR 0032).

use std::path::Path;
use std::path::PathBuf;

/// The web clients' folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebFolders {
    /// Served as is under `/web/`.
    pub static_files: PathBuf,
    /// `jf-web`'s site folder (`pkg/` below it, from `cargo xtask
    /// web-build`).
    pub site: PathBuf,
}

impl WebFolders {
    /// Both below `dir`: `dir` itself for the static files, `dir/site` for
    /// the site.
    #[must_use]
    pub fn below(dir: &Path) -> Self {
        Self {
            static_files: dir.to_path_buf(),
            site: dir.join("site"),
        }
    }
}
