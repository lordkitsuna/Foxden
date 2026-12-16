//! `RemoteImageFetcher`: the images NFOs name by URL, downloaded into
//! the cache on first request (Jellyfin's `ConvertImageToLocal`, which
//! saves them beside the item's metadata instead).
//!
//! The image path may hold several URLs separated by `|`; each is tried
//! in turn, moving on after 404 or 403. The file is
//! `<cache>/remote-images/<c>/<md5 of the path>.<ext>`, the extension
//! from the content (what is not an image is refused).

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use foxden_images::ImageFacts;
use reqwest::StatusCode;
use thiserror::Error;

use crate::BodyLimit;

/// Extensions a cached copy may have.
const EXTENSIONS: &[&str] = &["jpg", "png", "webp", "gif", "bmp", "tiff", "ico", "avif"];

/// How long one download may take.
const TIMEOUT: Duration = Duration::from_secs(60);
/// The largest image downloaded: far above any poster or fan art, far
/// below what would strain memory.
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// Why an image could not be fetched.
#[derive(Debug, Error)]
pub enum FetchError {
    /// Every URL answered 404 or 403: the image is gone (Jellyfin removes
    /// it from the item).
    #[error("the image is gone from every URL")]
    Gone,
    /// Anything else (network, other statuses, not an image, the cache).
    #[error("cannot fetch the image: {0}")]
    Failed(String),
}

/// A downloaded image.
#[derive(Debug, Clone)]
pub struct FetchedImage {
    pub path: PathBuf,
    /// Its size and blurhash, when it decodes.
    pub facts: Option<ImageFacts>,
}

/// Downloads remote item images into the cache.
#[derive(Debug, Clone)]
pub struct RemoteImageFetcher {
    client: reqwest::Client,
    folder: PathBuf,
}

impl RemoteImageFetcher {
    /// A fetcher caching under `<cache_dir>/remote-images`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(cache_dir: &Path, user_agent: &str) -> Result<Self, FetchError> {
        // reqwest's rustls needs a process-wide provider: ring, as sqlx
        // uses. Already installed is fine.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(TIMEOUT)
            .build()
            .map_err(|error| FetchError::Failed(error.to_string()))?;
        Ok(Self {
            client,
            folder: cache_dir.join("remote-images"),
        })
    }

    /// The copy fetched earlier for `urls`, if any.
    #[must_use]
    pub fn cached(&self, urls: &str) -> Option<PathBuf> {
        let stem = self.stem(urls);
        EXTENSIONS
            .iter()
            .map(|extension| stem.with_extension(extension))
            .find(|path| path.is_file())
    }

    /// Downloads `urls` (one or several, `|`-separated) into the cache.
    ///
    /// # Errors
    /// [`FetchError::Gone`] when every URL answers 404 or 403, else
    /// [`FetchError::Failed`].
    pub async fn fetch(&self, urls: &str) -> Result<FetchedImage, FetchError> {
        for url in urls.split('|').map(str::trim).filter(|url| !url.is_empty()) {
            let response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|error| FetchError::Failed(error.to_string()))?;
            let status = response.status();
            if status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN {
                tracing::debug!(%url, %status, "image not at this URL");
                continue;
            }
            if !status.is_success() {
                return Err(FetchError::Failed(format!("{url} answered {status}")));
            }
            let mut response = response;
            let bytes = BodyLimit::new(MAX_IMAGE_BYTES)
                .read(&mut response)
                .await
                .map_err(|error| FetchError::Failed(format!("{url}: {error}")))?;
            return self.store(urls, bytes).await;
        }
        Err(FetchError::Gone)
    }

    /// Writes the image and reads its facts, on a blocking thread.
    async fn store(&self, urls: &str, bytes: Vec<u8>) -> Result<FetchedImage, FetchError> {
        let format = image::guess_format(&bytes)
            .map_err(|_| FetchError::Failed("not an image".to_owned()))?;
        let extension = format.extensions_str().first().copied().unwrap_or("img");
        let path = self.stem(urls).with_extension(extension);
        let stored = tokio::task::spawn_blocking(move || {
            write(&path, &bytes)?;
            let facts = ImageFacts::read(&path).ok();
            Ok(FetchedImage { path, facts })
        })
        .await;
        stored.map_err(|error| FetchError::Failed(error.to_string()))?
    }

    fn stem(&self, urls: &str) -> PathBuf {
        stem_in(&self.folder, urls)
    }

    /// The copy of the picture at `urls` kept in `folder` (laid out as
    /// the cache is: `<folder>/<h>/<hash>.<ext>`), if there is one.
    #[must_use]
    pub fn kept_in(folder: &Path, urls: &str) -> Option<PathBuf> {
        let stem = stem_in(folder, urls);
        EXTENSIONS
            .iter()
            .map(|extension| stem.with_extension(extension))
            .find(|path| path.is_file())
    }
}

/// `<folder>/<h>/<hash>`: the file of `urls` without its extension.
fn stem_in(folder: &Path, urls: &str) -> PathBuf {
    let hash = foxden_core::md5_guid(urls).simple().to_string();
    folder.join(&hash[..1]).join(hash)
}

/// Writes through a temporary file, so readers never see half an image.
fn write(path: &Path, bytes: &[u8]) -> Result<(), FetchError> {
    let failed = |error: std::io::Error| FetchError::Failed(error.to_string());
    let folder = path.parent().expect("cache files are in a folder");
    std::fs::create_dir_all(folder).map_err(failed)?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, bytes).map_err(failed)?;
    std::fs::rename(&temporary, path).map_err(failed)
}
