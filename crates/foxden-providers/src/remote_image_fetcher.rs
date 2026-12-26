//! `RemoteImageFetcher`: the images NFOs name by URL, downloaded into
//! the cache on first request (Jellyfin's `ConvertImageToLocal`, which
//! saves them beside the item's metadata instead).
//!
//! Only public addresses are fetched ([`crate::public_addresses`]): the
//! URLs come from the media's files, whoever wrote them. rustpiped's
//! pictures come only from rustpiped's own address
//! ([`RustpipedOrigin`]).
//!
//! The image path may hold several URLs separated by `|`; the first
//! `MAX_URLS` are tried in turn, moving on after 404 or 403. The file
//! is `<cache>/remote-images/<c>/<md5 of the path>.<ext>`, the extension
//! from the content (what is not an image is refused).
//!
//! Pages ask for many images at once, and the URLs are anyone's: one
//! download per path runs at a time (others wait for it and take its
//! copy), at most `MAX_MEDIA_FETCHES` of the media's URLs download at
//! once, and each fetch ends within `DEADLINE`.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use foxden_images::ImageFacts;
use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use thiserror::Error;
use tokio::sync::Semaphore;

use crate::BodyLimit;
use crate::RustpipedOrigin;
use crate::flight_gates::FlightGates;
use crate::public_addresses;
use crate::public_addresses::PublicResolver;

/// Extensions a cached copy may have.
const EXTENSIONS: &[&str] = &["jpg", "png", "webp", "gif", "bmp", "tiff", "ico", "avif"];

/// How long one download may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long one fetch may take, all its URLs together.
const DEADLINE: Duration = Duration::from_secs(60);
/// The most URLs of one `|`-separated path tried.
const MAX_URLS: usize = 3;
/// The most downloads of the media's URLs at once, for all pages.
const MAX_MEDIA_FETCHES: usize = 6;
/// How long a fetch of the media's URLs waits for its turn; past it the
/// page goes without the image (not remembered as a failure).
const TURN_WAIT: Duration = Duration::from_secs(20);
/// How long a failed fetch is not tried again: a host that is down
/// would otherwise hold every page showing the image for the timeout.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// How many failures are remembered; past it the list starts over.
const MAX_FAILURES: usize = 4096;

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
    /// Its size and blurhash, when it decodes (`None` when another
    /// request fetched it meanwhile, which stored them).
    pub facts: Option<ImageFacts>,
}

/// Downloads remote item images into the cache.
#[derive(Debug, Clone)]
pub struct RemoteImageFetcher {
    /// For URLs from the media's files.
    client: Client,
    /// For URLs an administrator gives: any address, as in Jellyfin.
    any_address: Client,
    /// For rustpiped's URLs: any address, following no redirect that
    /// leaves the URL's origin.
    rustpiped: Client,
    folder: PathBuf,
    reach: Reach,
    /// When each recently failed set of URLs failed.
    failures: Arc<Mutex<HashMap<String, Instant>>>,
    /// Turns for the downloads of the media's URLs.
    media_turns: Arc<Semaphore>,
    /// One download per path at a time.
    gates: Arc<FlightGates>,
}

/// Which addresses a fetch may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Public,
    /// Administrators' and their services' URLs, and tests.
    Local,
}

/// Whose URLs a fetch reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    /// The media's: public addresses (unless the fetcher reaches local
    /// ones).
    Media,
    /// An administrator's: any address.
    AnyAddress,
    /// rustpiped's, checked to be on its origin.
    Rustpiped,
}

impl RemoteImageFetcher {
    /// A fetcher caching under `<cache_dir>/remote-images`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(cache_dir: &Path, user_agent: &str) -> Result<Self, FetchError> {
        Self::build(cache_dir, user_agent, Reach::Public)
    }

    /// A fetcher whose [`Self::fetch`] also reaches local addresses: for
    /// tests against a server of their own.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn reaching_local_addresses(
        cache_dir: &Path,
        user_agent: &str,
    ) -> Result<Self, FetchError> {
        Self::build(cache_dir, user_agent, Reach::Local)
    }

    fn build(cache_dir: &Path, user_agent: &str, reach: Reach) -> Result<Self, FetchError> {
        // reqwest's rustls needs a process-wide provider: ring, as sqlx
        // uses. Already installed is fine.
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let builder = || Client::builder().user_agent(user_agent).timeout(TIMEOUT);
        let failed = |error: reqwest::Error| FetchError::Failed(error.to_string());
        let any_address = builder().build().map_err(failed)?;
        let rustpiped = builder()
            .redirect(RustpipedOrigin::redirect_policy())
            .build()
            .map_err(failed)?;
        let client = match reach {
            // A proxy from the environment (`HTTP_PROXY`, `ALL_PROXY`)
            // would resolve the name itself, past `PublicResolver`.
            Reach::Public => builder()
                .no_proxy()
                .dns_resolver(PublicResolver)
                .redirect(public_addresses::redirect_policy())
                .build()
                .map_err(failed)?,
            Reach::Local => any_address.clone(),
        };
        Ok(Self {
            client,
            any_address,
            rustpiped,
            folder: cache_dir.join("remote-images"),
            reach,
            failures: Arc::default(),
            media_turns: Arc::new(Semaphore::new(MAX_MEDIA_FETCHES)),
            gates: Arc::default(),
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
    /// [`FetchError::Gone`] when every URL tried answers 404 or 403, else
    /// [`FetchError::Failed`].
    /// A set of URLs that failed is not tried again for ten minutes.
    pub async fn fetch(&self, urls: &str) -> Result<FetchedImage, FetchError> {
        let _gate = self.gates.enter(urls).await;
        if let Some(path) = self.cached(urls) {
            // Another request fetched it meanwhile.
            return Ok(FetchedImage { path, facts: None });
        }
        if self.failed_recently(urls) {
            return Err(FetchError::Failed("failed recently".to_owned()));
        }
        let Ok(Ok(_turn)) = tokio::time::timeout(TURN_WAIT, self.media_turns.acquire()).await
        else {
            return Err(FetchError::Failed(
                "too many image downloads at once".to_owned(),
            ));
        };
        let fetched = self.fetch_within(urls, Via::Media).await;
        if matches!(fetched, Err(FetchError::Failed(_))) {
            let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
            if failures.len() >= MAX_FAILURES {
                failures.clear();
            }
            failures.insert(urls.to_owned(), Instant::now());
        }
        fetched
    }

    fn failed_recently(&self, urls: &str) -> bool {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        match failures.get(urls) {
            Some(when) if when.elapsed() < RETRY_AFTER => true,
            Some(_) => {
                failures.remove(urls);
                false
            }
            None => false,
        }
    }

    /// [`Self::fetch`] for URLs an administrator gave
    /// (`RemoteImages/Download`): local addresses too.
    ///
    /// # Errors
    /// As [`Self::fetch`].
    pub async fn fetch_trusted(&self, urls: &str) -> Result<FetchedImage, FetchError> {
        self.fetch_within(urls, Via::AnyAddress).await
    }

    /// [`Self::fetch`] for rustpiped's pictures (a service the
    /// administrator set up, often on the same machine): any address, but
    /// only URLs on `origin`, following redirects only within it.
    ///
    /// # Errors
    /// As [`Self::fetch`]; [`FetchError::Failed`] for a URL elsewhere.
    pub async fn fetch_from(
        &self,
        urls: &str,
        origin: &RustpipedOrigin,
    ) -> Result<FetchedImage, FetchError> {
        for url in urls.split('|').map(str::trim).filter(|url| !url.is_empty()) {
            if !origin.holds(url) {
                return Err(FetchError::Failed(format!(
                    "{url} is not on rustpiped's address"
                )));
            }
        }
        let _gate = self.gates.enter(urls).await;
        if let Some(path) = self.cached(urls) {
            return Ok(FetchedImage { path, facts: None });
        }
        self.fetch_within(urls, Via::Rustpiped).await
    }

    /// [`Self::fetch_with`], given up after [`DEADLINE`].
    async fn fetch_within(&self, urls: &str, via: Via) -> Result<FetchedImage, FetchError> {
        match tokio::time::timeout(DEADLINE, self.fetch_with(urls, via)).await {
            Ok(fetched) => fetched,
            Err(_) => Err(FetchError::Failed(format!(
                "no image within {} s",
                DEADLINE.as_secs()
            ))),
        }
    }

    async fn fetch_with(&self, urls: &str, via: Via) -> Result<FetchedImage, FetchError> {
        let public_only = via == Via::Media && self.reach == Reach::Public;
        let client = match via {
            Via::Media if public_only => &self.client,
            Via::Media | Via::AnyAddress => &self.any_address,
            Via::Rustpiped => &self.rustpiped,
        };
        let tried = urls
            .split('|')
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .take(MAX_URLS);
        for url in tried {
            let parsed =
                Url::parse(url).map_err(|error| FetchError::Failed(format!("{url}: {error}")))?;
            if public_only {
                public_addresses::check_url(&parsed).map_err(FetchError::Failed)?;
            }
            let response = client
                .get(parsed)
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
        // Only the formats `cached` looks for: another would be fetched
        // again on every request.
        let Some(extension) = format
            .extensions_str()
            .iter()
            .find(|extension| EXTENSIONS.contains(extension))
        else {
            return Err(FetchError::Failed(format!(
                "{format:?} images are not kept"
            )));
        };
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
    // Two requests for the same image may fetch it at once.
    let temporary = foxden_core::temporary_file::beside(path);
    std::fs::write(&temporary, bytes).map_err(failed)?;
    std::fs::rename(&temporary, path).map_err(failed)
}
