//! `WasmPackage`: the web client's WASM package (`cargo xtask web-build`),
//! served below `web/pkg/<version>/`, the version a hash of its files:
//! a browser keeps each file for good (`immutable`, and cache first in
//! the service worker), and a new build has new addresses. The loader,
//! the module and the lazy islands' chunks name each other relatively
//! (`./chunk_8.wasm` from `import.meta.url`), so the folder is the only
//! part that carries the version. The files go out precompressed (the
//! `.br` and `.gz` copies web-build writes beside them) instead of being
//! compressed again on every request.

use std::fs;
use std::path::Path;

use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;

use crate::asset;

/// The package's folder below the site folder, and its address below
/// `web/` before the version.
pub const PACKAGE_DIR: &str = "pkg";
/// The copies web-build writes beside each file, not hashed.
const COMPRESSED_SUFFIXES: [&str; 2] = [".br", ".gz"];

/// The package's version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmPackage {
    version: String,
}

impl WasmPackage {
    /// The package in `dir` (the site folder's `pkg`): its files' names
    /// and contents hashed, once at start. A folder that is missing or
    /// empty has a version too (pages then load nothing that works, as
    /// before a first web-build).
    pub fn read(dir: &Path) -> Self {
        let mut files: Vec<String> = Vec::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = entry.path();
                if !path.is_file()
                    || COMPRESSED_SUFFIXES
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
                {
                    continue;
                }
                match fs::read(&path) {
                    Ok(bytes) => files.push(format!("{name}:{:016x}", asset::fnv1a(&bytes))),
                    Err(error) => {
                        let file = path.display();
                        tracing::warn!(%error, %file, "a package file is unreadable");
                    }
                }
            }
        }
        files.sort();
        Self {
            version: format!("{:016x}", asset::fnv1a(files.join("\n").as_bytes())),
        }
    }

    /// The version: a hash of the files.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Where the files are served below `web/` (`pkg/<version>`), as
    /// Leptos's `site_pkg_dir`.
    pub fn served_dir(&self) -> String {
        format!("{PACKAGE_DIR}/{}", self.version)
    }
}

/// A package file found is kept for good: its address changes with it.
pub async fn immutable<B>(mut response: Response<B>) -> Response<B> {
    if response.status() == StatusCode::OK {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_follows_the_files() {
        let dir = std::env::temp_dir().join(format!("foxden-package-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder");
        fs::write(dir.join("foxden_web.js"), "export default 1;").expect("the loader");
        let first = WasmPackage::read(&dir);
        assert_eq!(first.version().len(), 16, "{first:?}");
        assert_eq!(first.served_dir(), format!("pkg/{}", first.version()));
        fs::write(dir.join("foxden_web.js.br"), "compressed").expect("a copy");
        assert_eq!(WasmPackage::read(&dir), first, "copies change nothing");
        fs::write(dir.join("foxden_web.js"), "export default 2;").expect("a new build");
        assert_ne!(WasmPackage::read(&dir), first, "a new build, a new version");
        fs::remove_dir_all(&dir).expect("cleaned up");
        assert_ne!(WasmPackage::read(&dir), first, "none at all");
    }
}
