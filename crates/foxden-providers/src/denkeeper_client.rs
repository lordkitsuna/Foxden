//! `DenkeeperClient`: the parts of a Denkeeper instance's API (its
//! Sonarr-shaped `/api/v5`) that Foxden asks about episodes (ADR 0081).
//!
//! Every request carries the key as `X-Api-Key`. Requests are short:
//! a player waits for them, so a slow Denkeeper must not hold it up.
//!
//! Redirects are not followed: reqwest would send `X-Api-Key` on to
//! whatever host one names, also from https to http. A 3xx answer is
//! [`DenkeeperError::Redirected`].

use std::fmt;
use std::time::Duration;

use foxden_core::ProviderIds;
use reqwest::Client;
use reqwest::Method;
use reqwest::Response;
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header;
use reqwest::header::HeaderValue;
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::BodyError;
use crate::BodyLimit;
use crate::DenkeeperCommand;
use crate::DenkeeperEpisode;
use crate::DenkeeperError;
use crate::DenkeeperSeries;
use crate::error_chain;

/// How long one request may take.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The largest answer read: a long series' episode list is far below.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// The header the key goes in.
const KEY_HEADER: &str = "x-api-key";

/// A Denkeeper API key. Its `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct DenkeeperKey(String);

impl DenkeeperKey {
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

impl fmt::Debug for DenkeeperKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DenkeeperKey(..)")
    }
}

/// What `GET /api/v5/system/status` says of the instance.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DenkeeperStatus {
    pub app_name: Option<String>,
    pub version: Option<String>,
}

/// A client for one Denkeeper instance.
#[derive(Clone)]
pub struct DenkeeperClient {
    client: Client,
    base: Url,
    key: HeaderValue,
}

impl fmt::Debug for DenkeeperClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DenkeeperClient")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl DenkeeperClient {
    /// The HTTP client `DenkeeperClient`s use: its own, following no
    /// redirects, as the key would go with them.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn http_client(user_agent: &str) -> Result<Client, DenkeeperError> {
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
            .redirect(Policy::none())
            .build()
            .map_err(|error| DenkeeperError::Network(error_chain::error_chain(&error)))
    }

    /// A client for the instance at `base_url` (such as
    /// `https://denkeeper.example.org`, or one below a path) with `key`,
    /// over `client` (from [`Self::http_client`]).
    ///
    /// # Errors
    /// `InvalidAddress`: not an http(s) URL, one carrying a user name or
    /// password, or a key that cannot be a header.
    pub fn try_new(
        client: &Client,
        base_url: &str,
        key: &DenkeeperKey,
    ) -> Result<Self, DenkeeperError> {
        let mut base = Url::parse(base_url)
            .map_err(|error| DenkeeperError::InvalidAddress(error.to_string()))?;
        if !matches!(base.scheme(), "http" | "https") {
            return Err(DenkeeperError::InvalidAddress(
                "the address is not http(s)".to_owned(),
            ));
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err(DenkeeperError::InvalidAddress(
                "the address carries a user name or password".to_owned(),
            ));
        }
        if base.query().is_some() || base.fragment().is_some() {
            return Err(DenkeeperError::InvalidAddress(
                "the address carries a query or fragment".to_owned(),
            ));
        }
        // Paths join below the base, also when it has a path of its own.
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let mut key = HeaderValue::from_str(key.as_str())
            .map_err(|_| DenkeeperError::InvalidAddress("the API key is not text".to_owned()))?;
        key.set_sensitive(true);
        Ok(Self {
            client: client.clone(),
            base,
            key,
        })
    }

    /// `GET /api/v5/system/status`: whether the instance answers and
    /// takes the key.
    ///
    /// # Errors
    /// See `DenkeeperError`.
    pub async fn status(&self) -> Result<DenkeeperStatus, DenkeeperError> {
        self.get("api/v5/system/status", &[]).await
    }

    /// `GET /api/v5/episode/{id}`.
    ///
    /// # Errors
    /// See `DenkeeperError`; `NotFound` for no such episode.
    pub async fn episode(&self, id: i64) -> Result<DenkeeperEpisode, DenkeeperError> {
        self.get(&format!("api/v5/episode/{id}"), &[]).await
    }

    /// `GET /api/v5/episode?seriesId=&seasonNumber=`: a season's
    /// episodes.
    ///
    /// # Errors
    /// See `DenkeeperError`.
    pub async fn season_episodes(
        &self,
        series_id: i64,
        season: i32,
    ) -> Result<Vec<DenkeeperEpisode>, DenkeeperError> {
        let query = [
            ("seriesId", series_id.to_string()),
            ("seasonNumber", season.to_string()),
        ];
        self.get("api/v5/episode", &query).await
    }

    /// `POST /api/v5/command` with `EpisodeSearch`: Denkeeper searches
    /// its indexers for the episodes `ids`. A search already queued or
    /// running for them is answered instead of a new one.
    ///
    /// # Errors
    /// See `DenkeeperError`.
    pub async fn search_episodes(&self, ids: &[i64]) -> Result<DenkeeperCommand, DenkeeperError> {
        let body = serde_json::json!({"name": "EpisodeSearch", "episodeIds": ids});
        let answer = self
            .send(Method::POST, "api/v5/command", &[], Some(&body))
            .await?;
        serde_json::from_slice(&answer)
            .map_err(|error| DenkeeperError::InvalidAnswer(format!("api/v5/command: {error}")))
    }

    /// `GET /api/v5/command/{id}`: how far a command got.
    ///
    /// # Errors
    /// See `DenkeeperError`; `NotFound` for no such command.
    pub async fn command(&self, id: i64) -> Result<DenkeeperCommand, DenkeeperError> {
        self.get(&format!("api/v5/command/{id}"), &[]).await
    }

    /// The Denkeeper series of a library series: the one holding its
    /// episode's `sonarr` id (Denkeeper's own episode id, from the
    /// episode NFO), else the one with its tvdb id, else with its tmdb or
    /// imdb id; `None` when Denkeeper has none of them.
    ///
    /// # Errors
    /// See `DenkeeperError`.
    pub async fn find_series(
        &self,
        episode: &ProviderIds,
        series: &ProviderIds,
    ) -> Result<Option<i64>, DenkeeperError> {
        if let Some(id) = positive_id(episode.get("sonarr")) {
            match self.episode(id).await {
                Ok(found) => return Ok(Some(found.series_id)),
                Err(DenkeeperError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(tvdb) = positive_id(series.get("Tvdb")) {
            let query = [("tvdbId", tvdb.to_string())];
            let found: Vec<DenkeeperSeries> = self.get("api/v5/series", &query).await?;
            if let Some(first) = found.first() {
                return Ok(Some(first.id));
            }
        }
        let tmdb = positive_id(series.get("Tmdb"));
        let imdb = series
            .get("Imdb")
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if tmdb.is_none() && imdb.is_none() {
            return Ok(None);
        }
        let all: Vec<DenkeeperSeries> = self.get("api/v5/series", &[]).await?;
        for candidate in &all {
            let same_tmdb = tmdb.is_some() && candidate.tmdb_id == tmdb;
            let same_imdb = imdb.is_some_and(|imdb| {
                candidate
                    .imdb_id
                    .as_deref()
                    .is_some_and(|theirs| theirs.eq_ignore_ascii_case(imdb))
            });
            if same_tmdb || same_imdb {
                return Ok(Some(candidate.id));
            }
        }
        Ok(None)
    }

    fn url(&self, path: &str) -> Result<Url, DenkeeperError> {
        self.base
            .join(path)
            .map_err(|error| DenkeeperError::InvalidAddress(format!("{path}: {error}")))
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, DenkeeperError> {
        let body = self.send(Method::GET, path, query, None).await?;
        serde_json::from_slice(&body)
            .map_err(|error| DenkeeperError::InvalidAnswer(format!("{path}: {error}")))
    }

    /// Sends a request and returns the body of a successful answer.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        json: Option<&serde_json::Value>,
    ) -> Result<Vec<u8>, DenkeeperError> {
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
            .timeout(TIMEOUT)
            .header(header::ACCEPT, "application/json")
            .header(KEY_HEADER, self.key.clone());
        if let Some(json) = json {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(json.to_string());
        }
        let mut response = request.send().await.map_err(|error| {
            DenkeeperError::Network(error_chain::error_chain(&error.without_url()))
        })?;
        let status = response.status();
        if status.is_redirection() {
            // Not followed (`http_client`); its body is not read.
            return Err(DenkeeperError::Redirected);
        }
        let body = read_body(&mut response).await?;
        if status.is_success() {
            return Ok(body);
        }
        Err(match status {
            StatusCode::UNAUTHORIZED => DenkeeperError::Unauthorized,
            StatusCode::FORBIDDEN => DenkeeperError::Forbidden,
            StatusCode::NOT_FOUND => DenkeeperError::NotFound,
            _ => DenkeeperError::InvalidAnswer(format!("{path}: {status}")),
        })
    }
}

/// A provider id that is a number above zero (Denkeeper answers 0 for
/// none).
fn positive_id(id: Option<&str>) -> Option<i64> {
    id?.trim().parse::<i64>().ok().filter(|id| *id > 0)
}

/// The answer's body, up to `MAX_ANSWER_BYTES`.
async fn read_body(response: &mut Response) -> Result<Vec<u8>, DenkeeperError> {
    BodyLimit::new(MAX_ANSWER_BYTES)
        .read(response)
        .await
        .map_err(|error| match error {
            BodyError::TooLarge(_) => DenkeeperError::InvalidAnswer(error.to_string()),
            BodyError::Network(error) => {
                DenkeeperError::Network(error_chain::error_chain(&error.without_url()))
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client with the crypto provider installed, as the server's.
    fn http() -> Client {
        DenkeeperClient::http_client("foxden-test").expect("an HTTP client")
    }

    fn client(address: &str) -> Result<DenkeeperClient, DenkeeperError> {
        DenkeeperClient::try_new(&http(), address, &DenkeeperKey::new("key".to_owned()))
    }

    #[test]
    fn addresses_join_below_their_path() {
        let below = client("https://example.test/denkeeper").expect("an address");
        assert_eq!(
            below.url("api/v5/system/status").expect("a URL").as_str(),
            "https://example.test/denkeeper/api/v5/system/status"
        );
        for refused in [
            "ftp://example.test",
            "https://user:secret@example.test",
            "https://example.test/?a=b",
            "nonsense",
        ] {
            assert!(
                matches!(client(refused), Err(DenkeeperError::InvalidAddress(_))),
                "{refused} is refused"
            );
        }
    }

    #[test]
    fn keys_stay_out_of_debug() {
        let key = DenkeeperKey::new("very-secret".to_owned());
        assert_eq!(format!("{key:?}"), "DenkeeperKey(..)");
        let client =
            DenkeeperClient::try_new(&http(), "https://example.test", &key).expect("an address");
        assert!(
            !format!("{client:?}").contains("very-secret"),
            "{client:?} hides the key"
        );
    }
}
