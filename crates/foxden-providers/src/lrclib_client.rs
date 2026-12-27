//! `LrcLibClient`: LRCLIB (lrclib.net), the open lyrics database
//! Jellyfin's LRCLIB plugin reads, read the way that plugin does
//! (P22d, ADR 0067): `/api/get` for an exact match, `/api/search` for a
//! search, `/api/get/{id}` for one record.
//!
//! Requests go one at a time with at least 200 ms between them, as
//! LRCLIB asks; a 429 is retried once after its `Retry-After` (5 s when
//! absent) when that is 30 s at most. A longer one fails the request, and
//! the requests after it until it has passed (10 minutes at most).

use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header;
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::BodyError;
use crate::BodyLimit;

/// LRCLIB's address.
pub const LRCLIB_URL: &str = "https://lrclib.net";

/// The provider's name, as the plugin calls it (library options list it).
pub const LRCLIB_NAME: &str = foxden_core::LRCLIB_LYRICS;

/// The least time between two requests.
const MIN_GAP: Duration = Duration::from_millis(200);

/// The longest wait a request sits through holding the queue: past it a
/// request fails at once (a 429), instead of every lyrics search waiting
/// behind LRCLIB's `Retry-After` of up to ten minutes.
const MAX_QUEUED_WAIT: Duration = Duration::from_secs(30);

/// The wait after a 429 without `Retry-After`, and its bounds.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(5);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(600);

/// How long one request may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The largest answer read (a search has at most 20 records).
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// One LRCLIB record.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LrcLibRecord {
    pub id: i64,
    pub track_name: Option<String>,
    pub artist_name: Option<String>,
    pub album_name: Option<String>,
    /// In seconds.
    pub duration: Option<f64>,
    pub instrumental: bool,
    pub plain_lyrics: Option<String>,
    pub synced_lyrics: Option<String>,
}

/// What a track is looked up by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LrcLibQuery<'a> {
    pub track: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    /// In seconds (`/api/get` only).
    pub duration: Option<f64>,
}

/// Why LRCLIB gave no answer.
#[derive(Debug, thiserror::Error)]
pub enum LrcLibError {
    #[error("LRCLIB cannot be reached: {0}")]
    Network(String),
    #[error("LRCLIB answered {0}")]
    Status(StatusCode),
    #[error("LRCLIB's answer cannot be read: {0}")]
    Body(#[from] BodyError),
    #[error("LRCLIB's answer is not what was expected: {0}")]
    Json(#[from] serde_json::Error),
}

/// The process's LRCLIB client: one queue of requests.
#[derive(Debug)]
pub struct LrcLibClient {
    http: Client,
    base: Url,
    /// When the next request may be sent (the last one's end and the
    /// gap, or LRCLIB's `Retry-After`); held while one runs.
    next: Mutex<Option<Instant>>,
}

impl LrcLibClient {
    /// A client of the LRCLIB at `base` (`LRCLIB_URL`), identifying itself
    /// as `user_agent`.
    ///
    /// # Errors
    /// `base` is no URL, or the HTTP client cannot be built.
    pub fn new(base: &str, user_agent: &str) -> Result<Arc<Self>, LrcLibError> {
        // reqwest's rustls needs a process-wide provider: ring, as sqlx
        // uses. Already installed is fine.
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = Client::builder()
            .user_agent(user_agent)
            .timeout(TIMEOUT)
            .build()
            .map_err(|error| LrcLibError::Network(error.to_string()))?;
        let base = Url::parse(base).map_err(|error| LrcLibError::Network(error.to_string()))?;
        Ok(Arc::new(Self {
            http,
            base,
            next: Mutex::new(None),
        }))
    }

    /// `/api/get`: the record matching the track exactly (LRCLIB allows
    /// two seconds of difference in length); `None` when there is none.
    ///
    /// # Errors
    /// LRCLIB cannot be reached or answers an error.
    pub async fn exact(
        &self,
        query: &LrcLibQuery<'_>,
    ) -> Result<Option<LrcLibRecord>, LrcLibError> {
        let mut url = self.url("api/get");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("track_name", query.track);
            pairs.append_pair("artist_name", query.artist);
            if let Some(album) = query.album {
                pairs.append_pair("album_name", album);
            }
            if let Some(duration) = query.duration {
                pairs.append_pair("duration", &duration.to_string());
            }
        }
        self.found(url).await
    }

    /// `/api/search`: up to 20 records like the track.
    ///
    /// # Errors
    /// LRCLIB cannot be reached or answers an error.
    pub async fn search(&self, query: &LrcLibQuery<'_>) -> Result<Vec<LrcLibRecord>, LrcLibError> {
        let mut url = self.url("api/search");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("track_name", query.track);
            pairs.append_pair("artist_name", query.artist);
            if let Some(album) = query.album {
                pairs.append_pair("album_name", album);
            }
        }
        let body = self
            .get(url)
            .await?
            .ok_or(LrcLibError::Status(StatusCode::NOT_FOUND))?;
        Ok(serde_json::from_slice(&body)?)
    }

    /// `/api/get/{id}`: one record; `None` when there is none.
    ///
    /// # Errors
    /// LRCLIB cannot be reached or answers an error.
    pub async fn record(&self, id: i64) -> Result<Option<LrcLibRecord>, LrcLibError> {
        let url = self.url(&format!("api/get/{id}"));
        self.found(url).await
    }

    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url
    }

    /// One record, `None` for a 404.
    async fn found(&self, url: Url) -> Result<Option<LrcLibRecord>, LrcLibError> {
        match self.get(url).await? {
            Some(body) => Ok(Some(serde_json::from_slice(&body)?)),
            None => Ok(None),
        }
    }

    /// The body of a successful answer; `None` for a 404.
    async fn get(&self, url: Url) -> Result<Option<Vec<u8>>, LrcLibError> {
        let mut next = self.next.lock().await;
        let mut retried = false;
        loop {
            if let Some(next) = *next {
                if next > Instant::now() + MAX_QUEUED_WAIT {
                    return Err(LrcLibError::Status(StatusCode::TOO_MANY_REQUESTS));
                }
                tokio::time::sleep_until(next).await;
            }
            let sent = self
                .http
                .get(url.clone())
                .header(header::ACCEPT, "application/json")
                .send()
                .await;
            *next = Some(Instant::now() + MIN_GAP);
            let mut response = sent.map_err(|error| LrcLibError::Network(error.to_string()))?;
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = retry_after(response.headers());
                *next = Some(Instant::now() + wait);
                if retried || wait > MAX_QUEUED_WAIT {
                    return Err(LrcLibError::Status(status));
                }
                retried = true;
                continue;
            }
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !status.is_success() {
                return Err(LrcLibError::Status(status));
            }
            let body = BodyLimit::new(MAX_ANSWER_BYTES).read(&mut response).await?;
            *next = Some(Instant::now() + MIN_GAP);
            return Ok(Some(body));
        }
    }
}

/// `Retry-After` in seconds, within bounds.
fn retry_after(headers: &header::HeaderMap) -> Duration {
    headers
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_RETRY_AFTER, Duration::from_secs)
        .clamp(MIN_GAP, MAX_RETRY_AFTER)
}
