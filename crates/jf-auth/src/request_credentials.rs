//! `RequestCredentials`: the client and token a request claims, before any
//! lookup (the first half of Jellyfin's
//! `AuthorizationContext.GetAuthorizationInfoFromDictionary`).

use crate::authorization_parameters;

/// The raw values a request carries; a header or query value with several
/// occurrences is joined with `,` (.NET `StringValues.ToString`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CredentialSources<'a> {
    /// The first `Authorization` header.
    pub authorization: Option<&'a str>,
    /// The first `X-Emby-Authorization` header.
    pub emby_authorization: Option<&'a str>,
    pub emby_token: Option<&'a str>,
    pub media_browser_token: Option<&'a str>,
    /// The `ApiKey` query parameter (any case).
    pub api_key: Option<&'a str>,
    /// The `api_key` query parameter (any case).
    pub legacy_api_key: Option<&'a str>,
}

/// What the request says about its client, device and token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestCredentials {
    pub client: Option<String>,
    pub device: Option<String>,
    pub device_id: Option<String>,
    pub version: Option<String>,
    pub token: Option<String>,
}

impl RequestCredentials {
    /// Reads the sources in Jellyfin's order. `legacy` is
    /// `EnableLegacyAuthorization`: it allows `X-Emby-Authorization` (when
    /// `Authorization` is missing or empty), the `Emby` scheme,
    /// `X-Emby-Token`, `X-MediaBrowser-Token` and `api_key`. The token sources
    /// are tried while the token is still missing or empty.
    #[must_use]
    pub fn from_sources(sources: &CredentialSources<'_>, legacy: bool) -> Self {
        let header = match sources.authorization {
            Some(header) if !header.is_empty() || !legacy => Some(header),
            _ if legacy => sources.emby_authorization,
            _ => None,
        };
        let mut parameters = header
            .and_then(|header| authorization_parameters(header, legacy))
            .unwrap_or_default();
        let mut take = |key: &str| parameters.remove(key);
        let mut credentials = Self {
            device_id: take("DeviceId"),
            device: take("Device"),
            client: take("Client"),
            version: take("Version"),
            token: take("Token"),
        };
        let fallbacks = [
            (legacy, sources.emby_token),
            (legacy, sources.media_browser_token),
            (true, sources.api_key),
            (legacy, sources.legacy_api_key),
        ];
        for (allowed, value) in fallbacks {
            if allowed
                && credentials.token.as_deref().is_none_or(str::is_empty)
                && let Some(value) = value
            {
                credentials.token = Some(value.to_owned());
            }
        }
        credentials
    }

    /// Jellyfin `AuthorizationInfo.HasToken`: not null, empty or white
    /// space.
    #[must_use]
    pub fn has_token(&self) -> bool {
        self.token
            .as_deref()
            .is_some_and(|token| !token.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "MediaBrowser Client=\"Jellyfin Web\", Device=\"Firefox\", DeviceId=\"abc\", Version=\"10.11.11\", Token=\"t1\"";

    #[test]
    fn the_authorization_header_fills_everything() {
        let sources = CredentialSources {
            authorization: Some(HEADER),
            ..CredentialSources::default()
        };
        let credentials = RequestCredentials::from_sources(&sources, false);
        assert_eq!(
            credentials,
            RequestCredentials {
                client: Some("Jellyfin Web".to_owned()),
                device: Some("Firefox".to_owned()),
                device_id: Some("abc".to_owned()),
                version: Some("10.11.11".to_owned()),
                token: Some("t1".to_owned()),
            }
        );
    }

    #[test]
    fn token_fallbacks_in_order() {
        let sources = CredentialSources {
            authorization: Some("MediaBrowser Client=\"x\""),
            emby_token: Some("emby"),
            media_browser_token: Some("mb"),
            api_key: Some("key"),
            legacy_api_key: Some("legacy"),
            ..CredentialSources::default()
        };
        let token = |sources: &CredentialSources<'_>, legacy| {
            RequestCredentials::from_sources(sources, legacy).token
        };
        assert_eq!(token(&sources, true).as_deref(), Some("emby"));
        assert_eq!(token(&sources, false).as_deref(), Some("key"));
        let only_legacy_query = CredentialSources {
            legacy_api_key: Some("legacy"),
            ..CredentialSources::default()
        };
        assert_eq!(token(&only_legacy_query, true).as_deref(), Some("legacy"));
        assert_eq!(token(&only_legacy_query, false), None);
    }

    #[test]
    fn an_empty_header_token_falls_back() {
        let sources = CredentialSources {
            authorization: Some("MediaBrowser Token=\"\""),
            api_key: Some("key"),
            ..CredentialSources::default()
        };
        let credentials = RequestCredentials::from_sources(&sources, false);
        assert_eq!(credentials.token.as_deref(), Some("key"));
        assert!(credentials.has_token());
    }

    #[test]
    fn emby_authorization_needs_legacy_and_an_empty_authorization() {
        let sources = CredentialSources {
            authorization: Some(""),
            emby_authorization: Some("Emby Token=\"e\""),
            ..CredentialSources::default()
        };
        assert_eq!(
            RequestCredentials::from_sources(&sources, true)
                .token
                .as_deref(),
            Some("e")
        );
        assert_eq!(
            RequestCredentials::from_sources(&sources, false).token,
            None
        );
        let with_header = CredentialSources {
            authorization: Some("MediaBrowser Client=\"c\""),
            ..sources
        };
        assert_eq!(
            RequestCredentials::from_sources(&with_header, true).token,
            None
        );
    }
}
