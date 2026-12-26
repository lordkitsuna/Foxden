//! `BrowserSite`: where a browser says a request came from, for the
//! checks against other sites (the setup wizard's routes, the web
//! client's forms).

use axum::http::HeaderMap;
use axum::http::header;

use crate::ClientOrigin;

/// What the request's `Sec-Fetch-Site` and `Origin` say of its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserSite {
    /// The server's own origin, or typed by the user (`none`).
    SameOrigin,
    /// Another origin: another site, a sibling subdomain, another port
    /// or scheme of the same host, or an opaque (`null`) origin.
    OtherOrigin,
    /// Neither header: not a browser, or one too old to say.
    Unsaid,
}

impl BrowserSite {
    /// The sender of a request with `headers`, the request's own origin
    /// being `origin`'s scheme and host. `Sec-Fetch-Site` decides when
    /// present (a browser sets it, and it holds behind a proxy that does
    /// not say its scheme); else `Origin` is compared with the request's
    /// own origin.
    #[must_use]
    pub fn of(headers: &HeaderMap, origin: &ClientOrigin) -> Self {
        if let Some(site) = headers.get("sec-fetch-site") {
            return if site.as_bytes() == b"same-origin" || site.as_bytes() == b"none" {
                Self::SameOrigin
            } else {
                Self::OtherOrigin
            };
        }
        let Some(sent) = headers.get(header::ORIGIN) else {
            return Self::Unsaid;
        };
        let own = origin
            .host
            .as_deref()
            .map(|host| normalized(&format!("{}://{host}", origin.scheme)));
        let sent = sent.to_str().ok().map(normalized);
        match (sent, own) {
            (Some(sent), Some(own)) if sent == own => Self::SameOrigin,
            _ => Self::OtherOrigin,
        }
    }
}

/// `origin` (`scheme://host[:port]`) in lower case, without its scheme's
/// default port, as browsers serialize it.
fn normalized(origin: &str) -> String {
    let origin = origin.trim().to_ascii_lowercase();
    for (scheme, port) in [("http://", ":80"), ("https://", ":443")] {
        if origin.starts_with(scheme)
            && let Some(bare) = origin.strip_suffix(port)
        {
            return bare.to_owned();
        }
    }
    origin
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn origin(scheme: &str, host: &str) -> ClientOrigin {
        ClientOrigin {
            scheme: scheme.to_owned(),
            host: Some(host.to_owned()),
            ..ClientOrigin::unknown()
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(*name, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn fetch_metadata_decides_when_sent() {
        let own = origin("http", "media.example:8096");
        for (site, expected) in [
            ("same-origin", BrowserSite::SameOrigin),
            ("none", BrowserSite::SameOrigin),
            ("same-site", BrowserSite::OtherOrigin),
            ("cross-site", BrowserSite::OtherOrigin),
        ] {
            let sent = headers(&[("sec-fetch-site", site), ("origin", "http://other.example")]);
            assert_eq!(BrowserSite::of(&sent, &own), expected, "{site}");
        }
    }

    #[test]
    fn origins_are_compared_without_fetch_metadata() {
        let own = origin("http", "media.example:8096");
        let of = |value: &'static str| BrowserSite::of(&headers(&[("origin", value)]), &own);
        assert_eq!(of("http://media.example:8096"), BrowserSite::SameOrigin);
        assert_eq!(of("HTTP://Media.Example:8096"), BrowserSite::SameOrigin);
        assert_eq!(of("http://media.example"), BrowserSite::OtherOrigin, "port");
        assert_eq!(of("https://media.example:8096"), BrowserSite::OtherOrigin);
        assert_eq!(of("http://evil.example:8096"), BrowserSite::OtherOrigin);
        assert_eq!(of("null"), BrowserSite::OtherOrigin);
        let proxied = origin("https", "media.example");
        let sent = headers(&[("origin", "https://media.example:443")]);
        assert_eq!(BrowserSite::of(&sent, &proxied), BrowserSite::SameOrigin);
        assert_eq!(
            BrowserSite::of(&HeaderMap::new(), &own),
            BrowserSite::Unsaid
        );
        let hostless = ClientOrigin::unknown();
        let sent = headers(&[("origin", "http://media.example")]);
        assert_eq!(BrowserSite::of(&sent, &hostless), BrowserSite::OtherOrigin);
    }
}
