//! Reading `foxden_auth::RequestCredentials` from a request's headers and query.

use axum::http::HeaderMap;
use foxden_auth::CredentialSources;
use foxden_auth::RequestCredentials;

use crate::QueryParams;

/// The credentials a request carries. `legacy` is the server's
/// `EnableLegacyAuthorization`. Header values that are not UTF-8 are read
/// lossily; repeated token headers and query values are joined with `,`.
#[must_use]
pub fn request_credentials(
    headers: &HeaderMap,
    query: &QueryParams,
    legacy: bool,
) -> RequestCredentials {
    let first = |name: &str| {
        headers
            .get(name)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
    };
    let joined = |name: &str| {
        let values: Vec<String> = headers
            .get_all(name)
            .iter()
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .collect();
        (!values.is_empty()).then(|| values.join(","))
    };
    let authorization = first("authorization");
    let emby_authorization = first("x-emby-authorization");
    let emby_token = joined("x-emby-token");
    let media_browser_token = joined("x-mediabrowser-token");
    let api_key = query.joined("ApiKey");
    let legacy_api_key = query.joined("api_key");
    let sources = CredentialSources {
        authorization: authorization.as_deref(),
        emby_authorization: emby_authorization.as_deref(),
        emby_token: emby_token.as_deref(),
        media_browser_token: media_browser_token.as_deref(),
        api_key: api_key.as_deref(),
        legacy_api_key: legacy_api_key.as_deref(),
    };
    RequestCredentials::from_sources(&sources, legacy)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn reads_headers_and_query() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_static("MediaBrowser Client=\"Android\", DeviceId=\"d1\""),
        );
        headers.append("x-emby-token", HeaderValue::from_static("a"));
        headers.append("x-emby-token", HeaderValue::from_static("b"));
        let query = QueryParams::from_query("APIKEY=q");
        let credentials = request_credentials(&headers, &query, true);
        assert_eq!(credentials.client.as_deref(), Some("Android"));
        assert_eq!(credentials.device_id.as_deref(), Some("d1"));
        assert_eq!(credentials.token.as_deref(), Some("a,b"));
        let credentials = request_credentials(&headers, &query, false);
        assert_eq!(credentials.token.as_deref(), Some("q"));
    }
}
