//! `RustpipedClient`: one user's view of a rustpiped instance (ADR 0010),
//! through the parts of its API meant for a media server.
//!
//! Every request carries the user's API key (`Authorization: Key ...`).
//! Answers are JSON; errors are `{error, message, reason?}` and are told
//! apart by status alone, as rustpiped's guide asks.

use std::fmt;
use std::time::Duration;

use reqwest::Client;
use reqwest::Method;
use reqwest::Response;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header;
use reqwest::header::HeaderMap;
use reqwest::header::HeaderValue;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::BodyError;
use crate::BodyLimit;
use crate::DashManifest;
use crate::FeedPage;
use crate::FeedStart;
use crate::HistoryPage;
use crate::HlsMaster;
use crate::ItemLookup;
use crate::LiveChannel;
use crate::MAX_FEED_PAGE;
use crate::MAX_LOOKUP;
use crate::RemoteChannel;
use crate::RemoteItemKey;
use crate::RustpipedError;
use crate::RustpipedOrigin;
use crate::TwitchLogin;
use crate::TwitchVodPage;
use crate::VideoDetail;
use crate::VideoId;
use crate::error_chain;

/// How long one request may take. Detail requests reach YouTube.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The wait when a 429 carries no usable `Retry-After`.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(60);

/// How long a relayed answer may take in all: a segment read in one
/// range can be long; a stalled one ends on ffmpeg's read timeout.
const RELAY_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// The largest answer read; a feed page of 200 items is far below.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// A user's rustpiped API key. Its `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct RustpipedKey(String);

impl RustpipedKey {
    #[must_use]
    pub const fn new(key: String) -> Self {
        Self(key)
    }

    /// The key itself, for storing.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RustpipedKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RustpipedKey(..)")
    }
}

/// What `GET /config` says about the instance.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct RustpipedConfig {
    /// The optional parts this instance has (`itemFlags`,
    /// `channelMeta`, `twitchArtwork`, `youtubeLive`, ...).
    #[serde(default)]
    pub extensions: Vec<String>,
}

impl RustpipedConfig {
    /// Whether the instance has shipped the part named `name`.
    #[must_use]
    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.iter().any(|extension| extension == name)
    }
}

/// The body of every rustpiped error.
#[derive(Debug, Default, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// `/x/live`'s answer.
#[derive(Debug, Deserialize)]
struct LiveList {
    items: Vec<LiveChannel>,
}

/// One user's client for one rustpiped instance.
#[derive(Clone)]
pub struct RustpipedClient {
    client: Client,
    base: Url,
    /// None for a client of the routes that need no key (playlists).
    authorization: Option<HeaderValue>,
}

impl fmt::Debug for RustpipedClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RustpipedClient")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl RustpipedClient {
    /// The HTTP client every `RustpipedClient` shares (one connection
    /// pool for all linked users). It follows only redirects that stay
    /// on the origin a request started at
    /// ([`RustpipedOrigin::redirect_policy`]).
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn http_client(user_agent: &str) -> Result<Client, RustpipedError> {
        // reqwest's rustls needs a process-wide provider: ring, as sqlx
        // uses. Already installed is fine.
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        Client::builder()
            .user_agent(user_agent)
            .timeout(TIMEOUT)
            .redirect(RustpipedOrigin::redirect_policy())
            .build()
            .map_err(|error| RustpipedError::Network(error_chain::error_chain(&error)))
    }

    /// A client for the instance at `base_url` (such as
    /// `https://tube.example.org`), acting as the owner of `key`, over
    /// `client` (from `http_client`).
    ///
    /// # Errors
    /// `InvalidAddress`: not an http(s) URL, one carrying a user name or
    /// password, or a key that cannot be a header.
    pub fn try_new(
        client: &Client,
        base_url: &str,
        key: &RustpipedKey,
    ) -> Result<Self, RustpipedError> {
        let mut authorization = HeaderValue::from_str(&format!("Key {}", key.as_str()))
            .map_err(|_| RustpipedError::InvalidAddress("the API key is not text".to_owned()))?;
        authorization.set_sensitive(true);
        Ok(Self {
            authorization: Some(authorization),
            ..Self::without_key(client, base_url)?
        })
    }

    /// A client of the routes that need no key (the HLS playlists).
    ///
    /// # Errors
    /// `InvalidAddress`, as `try_new`.
    pub fn without_key(client: &Client, base_url: &str) -> Result<Self, RustpipedError> {
        let mut base = Url::parse(base_url)
            .map_err(|error| RustpipedError::InvalidAddress(error.to_string()))?;
        if !matches!(base.scheme(), "http" | "https") {
            return Err(RustpipedError::InvalidAddress(
                "the address is not http(s)".to_owned(),
            ));
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err(RustpipedError::InvalidAddress(
                "the address carries a user name or password".to_owned(),
            ));
        }
        // Paths join below the base, also when it has a path of its own.
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        Ok(Self {
            client: client.clone(),
            base,
            authorization: None,
        })
    }

    /// Where the addresses in this instance's answers may lead.
    #[must_use]
    pub fn origin(&self) -> RustpipedOrigin {
        RustpipedOrigin::from_url(self.base.clone())
    }

    /// `GET /config`: the instance's optional parts.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn config(&self) -> Result<RustpipedConfig, RustpipedError> {
        self.get("config", &[]).await
    }

    /// `GET /x/subscriptions`: the user's channels.
    ///
    /// # Errors
    /// See `RustpipedError`; `Unauthorized` for a bad key.
    pub async fn subscriptions(&self) -> Result<Vec<RemoteChannel>, RustpipedError> {
        self.get("x/subscriptions", &[]).await
    }

    /// `GET /x/feed`: up to `limit` items (at most `MAX_FEED_PAGE`) from
    /// `start` on.
    ///
    /// # Errors
    /// See `RustpipedError`; `BadRequest` for a refused cursor.
    pub async fn feed_page(
        &self,
        start: &FeedStart,
        limit: u32,
    ) -> Result<FeedPage, RustpipedError> {
        let limit = limit.clamp(1, MAX_FEED_PAGE).to_string();
        let position = match start {
            FeedStart::Since(time) => ("since", time.timestamp_millis().to_string()),
            FeedStart::After(cursor) => ("cursor", cursor.as_str().to_owned()),
        };
        let query = [position, ("limit", limit)];
        self.get("x/feed", &query).await
    }

    /// `GET /x/live`: the user's channels live now, busiest first.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn live(&self) -> Result<Vec<LiveChannel>, RustpipedError> {
        let list: LiveList = self.get("x/live", &[]).await?;
        Ok(list.items)
    }

    /// `GET /x/feed/items`: the current feed form of stored items (at
    /// most `MAX_LOOKUP`), without rustpiped asking YouTube or Twitch.
    ///
    /// # Errors
    /// See `RustpipedError`; `BadRequest` for more than `MAX_LOOKUP`.
    pub async fn feed_items(&self, keys: &[RemoteItemKey]) -> Result<ItemLookup, RustpipedError> {
        if keys.len() > MAX_LOOKUP {
            return Err(RustpipedError::BadRequest {
                message: format!("at most {MAX_LOOKUP} items per lookup"),
            });
        }
        let ids: Vec<String> = keys.iter().map(RemoteItemKey::to_query_value).collect();
        self.get("x/feed/items", &[("ids", ids.join(","))]).await
    }

    /// `GET /x/channels/twitch/{login}/videos`: a page of the channel's
    /// saved broadcasts, newest first, after `cursor` when given.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn twitch_vods(
        &self,
        login: &TwitchLogin,
        cursor: Option<&str>,
    ) -> Result<TwitchVodPage, RustpipedError> {
        let path = format!("x/channels/twitch/{}/videos", path_segment(login.as_str())?);
        let query: Vec<(&str, String)> = cursor
            .map(|cursor| ("cursor", cursor.to_owned()))
            .into_iter()
            .collect();
        self.get(&path, &query).await
    }

    /// `GET /x/streams/youtube/{id}`: a video's description, chapters
    /// and subtitles, fetched fresh from YouTube (for an opened item,
    /// not for syncing).
    ///
    /// # Errors
    /// See `RustpipedError`; `Unplayable` or `NotFound` mark the item.
    pub async fn video_detail(&self, video: &VideoId) -> Result<VideoDetail, RustpipedError> {
        let path = format!("x/streams/youtube/{}", path_segment(video.as_str())?);
        self.get(&path, &[]).await
    }

    /// `GET /x/history`: a page of the user's watch history, newest
    /// first, before `before` when given.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn history_page(
        &self,
        before: Option<i64>,
        limit: u32,
    ) -> Result<HistoryPage, RustpipedError> {
        let mut query = vec![("limit", limit.clamp(1, 200).to_string())];
        if let Some(before) = before {
            query.push(("before", before.to_string()));
        }
        self.get("x/history", &query).await
    }

    /// `POST /x/history`: records where the user stopped in a video.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn record_history(
        &self,
        video: &VideoId,
        position: Duration,
        duration: Option<Duration>,
    ) -> Result<(), RustpipedError> {
        let mut body = serde_json::json!({
            "videoId": video.as_str(),
            // Whole seconds: rustpiped refuses fractions (400).
            "position": position.as_secs(),
        });
        if let Some(duration) = duration {
            body["duration"] = serde_json::json!(duration.as_secs());
        }
        self.send(Method::POST, "x/history", &[], Some(&body))
            .await?;
        Ok(())
    }

    /// `DELETE /x/history/{videoId}`: forgets a video.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn forget_history(&self, video: &VideoId) -> Result<(), RustpipedError> {
        let path = format!("x/history/{}", path_segment(video.as_str())?);
        self.send(Method::DELETE, &path, &[], None).await?;
        Ok(())
    }

    /// The HLS playlist of a YouTube video (or live stream), at most
    /// `max_height` tall when given. It needs no key; build it at play
    /// time, never store it.
    ///
    /// # Errors
    /// `InvalidAddress`: the id cannot be a path segment.
    pub fn video_playlist(
        &self,
        video: &VideoId,
        max_height: Option<u32>,
    ) -> Result<Url, RustpipedError> {
        let mut url = self.url(&format!("x/hls/{}.m3u8", path_segment(video.as_str())?))?;
        if let Some(height) = max_height {
            url.query_pairs_mut()
                .append_pair("maxHeight", &height.to_string());
        }
        Ok(url)
    }

    /// Fetches the playlist at `url` (from `video_playlist`), following
    /// redirects within rustpiped's origin; the addresses it names must
    /// be on that origin too (`HlsMaster::parse`).
    ///
    /// # Errors
    /// See `RustpipedError`; `InvalidAnswer` when it is not a playlist,
    /// or names (or was answered from) another origin.
    pub async fn master_playlist(&self, url: Url) -> Result<HlsMaster, RustpipedError> {
        let mut response = self.client.get(url).send().await.map_err(|error| {
            RustpipedError::Network(error_chain::error_chain(&error.without_url()))
        })?;
        let status = response.status();
        let retry_after = retry_after(response.headers());
        let address = response.url().clone();
        let body = read_body(&mut response).await?;
        if !status.is_success() {
            return Err(error_for(status, &body, retry_after));
        }
        let text = String::from_utf8_lossy(&body);
        HlsMaster::parse(&text, &address, &self.origin()).map_err(RustpipedError::InvalidAnswer)
    }

    /// Fetches the DASH manifest at `address` (a detail's `dash`) as the
    /// key's user; the addresses it names must be on rustpiped's origin
    /// (`DashManifest::parse`).
    ///
    /// # Errors
    /// See `RustpipedError`; `InvalidAddress` when `address` is not on
    /// rustpiped's origin, `InvalidAnswer` when it is not a manifest.
    pub async fn dash_manifest(&self, address: &str) -> Result<DashManifest, RustpipedError> {
        let mut response = self
            .relay(address, None, false)
            .await?
            .error_for_rustpiped()
            .await?;
        let body = read_body(&mut response).await?;
        let text = String::from_utf8_lossy(&body);
        DashManifest::parse(&text, &self.origin()).map_err(RustpipedError::InvalidAnswer)
    }

    /// Sends `GET` (or `HEAD`) for `address`, on rustpiped's origin, as
    /// the key's user, with the byte `range` asked for; the answer as it
    /// came, whatever its status, for a relay to pass on.
    ///
    /// # Errors
    /// `InvalidAddress` when `address` is elsewhere; `Network`.
    pub async fn relay(
        &self,
        address: &str,
        range: Option<&HeaderValue>,
        head: bool,
    ) -> Result<RelayedAnswer, RustpipedError> {
        let Some(url) = self.origin().own_url(address) else {
            return Err(RustpipedError::InvalidAddress(
                "not on rustpiped's address".to_owned(),
            ));
        };
        let method = if head { Method::HEAD } else { Method::GET };
        let mut request = self.client.request(method, url).timeout(RELAY_TIMEOUT);
        if let Some(authorization) = &self.authorization {
            request = request.header(header::AUTHORIZATION, authorization.clone());
        }
        if let Some(range) = range {
            request = request.header(header::RANGE, range.clone());
        }
        let response = request.send().await.map_err(|error| {
            RustpipedError::Network(error_chain::error_chain(&error.without_url()))
        })?;
        Ok(RelayedAnswer { response })
    }

    /// The HLS playlist of a Twitch channel's live broadcast.
    ///
    /// # Errors
    /// `InvalidAddress`: the login cannot be a path segment.
    pub fn twitch_live_playlist(&self, login: &TwitchLogin) -> Result<Url, RustpipedError> {
        self.url(&format!(
            "x/hls/twitch/{}.m3u8",
            path_segment(login.as_str())?
        ))
    }

    /// The HLS playlist of a saved Twitch broadcast.
    ///
    /// # Errors
    /// `InvalidAddress`: the id cannot be a path segment.
    pub fn twitch_vod_playlist(&self, vod_id: &str) -> Result<Url, RustpipedError> {
        self.url(&format!("x/hls/twitch/vod/{}.m3u8", path_segment(vod_id)?))
    }

    fn url(&self, path: &str) -> Result<Url, RustpipedError> {
        self.base
            .join(path)
            .map_err(|error| RustpipedError::InvalidAddress(format!("{path}: {error}")))
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, RustpipedError> {
        let body = self.send(Method::GET, path, query, None).await?;
        serde_json::from_slice(&body)
            .map_err(|error| RustpipedError::InvalidAnswer(format!("{path}: {error}")))
    }

    /// Sends a request and returns the body of a successful answer.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        json: Option<&serde_json::Value>,
    ) -> Result<Vec<u8>, RustpipedError> {
        let mut url = self.url(path)?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        let mut request = self
            .client
            .request(method, url)
            .header(header::ACCEPT, "application/json");
        if let Some(authorization) = &self.authorization {
            request = request.header(header::AUTHORIZATION, authorization.clone());
        }
        if let Some(json) = json {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(json.to_string());
        }
        let mut response = request.send().await.map_err(|error| {
            RustpipedError::Network(error_chain::error_chain(&error.without_url()))
        })?;
        let status = response.status();
        let retry_after = retry_after(response.headers());
        let body = read_body(&mut response).await?;
        if status.is_success() {
            return Ok(body);
        }
        Err(error_for(status, &body, retry_after))
    }
}

/// An answer from rustpiped for a relay: its status and headers, and
/// its body to stream on.
#[derive(Debug)]
pub struct RelayedAnswer {
    pub response: Response,
}

impl RelayedAnswer {
    /// The response when its status is a success, else rustpiped's
    /// error.
    ///
    /// # Errors
    /// See `RustpipedError`.
    pub async fn error_for_rustpiped(self) -> Result<Response, RustpipedError> {
        let mut response = self.response;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let retry_after = retry_after(response.headers());
        let body = read_body(&mut response).await?;
        Err(error_for(status, &body, retry_after))
    }
}

/// The answer's body, up to `MAX_ANSWER_BYTES`.
async fn read_body(response: &mut Response) -> Result<Vec<u8>, RustpipedError> {
    BodyLimit::new(MAX_ANSWER_BYTES)
        .read(response)
        .await
        .map_err(|error| match error {
            BodyError::TooLarge(_) => RustpipedError::InvalidAnswer(error.to_string()),
            BodyError::Network(error) => {
                RustpipedError::Network(error_chain::error_chain(&error.without_url()))
            }
        })
}

/// `value` as one path segment: `/`, `?`, `#` and `%` are encoded, and
/// ids that are empty or all dots (which a URL reads as `.` or `..`)
/// are refused.
fn path_segment(value: &str) -> Result<String, RustpipedError> {
    if value.bytes().all(|byte| byte == b'.') {
        return Err(RustpipedError::InvalidAddress(format!(
            "not an id: {value:?}"
        )));
    }
    let mut segment = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'@') {
            segment.push(char::from(byte));
        } else {
            segment.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(segment)
}

/// `Retry-After` in seconds (rustpiped sends no dates).
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(header::RETRY_AFTER)?.to_str().ok()?;
    let seconds: u64 = value.trim().parse().ok()?;
    Some(Duration::from_secs(seconds))
}

/// The error for a failed status, with rustpiped's message.
fn error_for(status: StatusCode, body: &[u8], retry_after: Option<Duration>) -> RustpipedError {
    let parsed: ErrorBody = serde_json::from_slice(body).unwrap_or_default();
    let message = parsed
        .message
        .or(parsed.error)
        .unwrap_or_else(|| status.to_string());
    let reason = parsed.reason;
    match status {
        StatusCode::BAD_REQUEST => RustpipedError::BadRequest { message },
        StatusCode::UNAUTHORIZED => RustpipedError::Unauthorized,
        StatusCode::NOT_FOUND => RustpipedError::NotFound { message, reason },
        StatusCode::TOO_MANY_REQUESTS => RustpipedError::RateLimited {
            retry_after: retry_after.unwrap_or(DEFAULT_RETRY_AFTER),
        },
        StatusCode::FORBIDDEN | StatusCode::INTERNAL_SERVER_ERROR => {
            RustpipedError::Unplayable { message, reason }
        }
        StatusCode::BAD_GATEWAY => RustpipedError::UpstreamFailed { message },
        StatusCode::SERVICE_UNAVAILABLE => RustpipedError::Unavailable { message, reason },
        _ => RustpipedError::InvalidAnswer(format!("{status}: {message}")),
    }
}
