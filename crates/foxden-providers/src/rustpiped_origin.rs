//! `RustpipedOrigin`: where the addresses in rustpiped's answers may
//! lead (ADR 0010). Every picture and subtitle rustpiped answers with is
//! on its own proxy, so an address elsewhere (another host, another
//! port, http for https), or a path that is not an address at all, is
//! refused: an answer must not make the server fetch from, or read,
//! anything the administrator did not name.

use reqwest::Url;
use reqwest::redirect::Policy;

/// How many redirects one request may follow.
const MAX_REDIRECTS: usize = 10;

/// The scheme, host and port of the configured rustpiped instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustpipedOrigin {
    /// The address named, whose origin counts.
    address: Url,
}

impl RustpipedOrigin {
    /// The origin of `address` (rustpiped's, as the administrator named
    /// it); `None` when it is not an http(s) URL.
    #[must_use]
    pub fn from_address(address: &str) -> Option<Self> {
        let address = Url::parse(address.trim()).ok()?;
        is_web(&address).then_some(Self { address })
    }

    /// The origin of `address`, already checked to be http(s).
    pub(crate) fn from_url(address: Url) -> Self {
        Self { address }
    }

    /// `url` parsed, when it is an http(s) address on this origin.
    #[must_use]
    pub fn own_url(&self, url: &str) -> Option<Url> {
        let parsed = Url::parse(url.trim()).ok()?;
        (is_web(&parsed) && parsed.origin() == self.address.origin()).then_some(parsed)
    }

    /// Whether `url` is an http(s) address on this origin.
    #[must_use]
    pub fn holds(&self, url: &str) -> bool {
        self.own_url(url).is_some()
    }

    /// Whether `other` names the same scheme, host and port (a new path
    /// alone keeps the stored keys going to the same place).
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.address.origin() == other.address.origin()
    }

    /// Follows up to [`MAX_REDIRECTS`] redirects that stay on the origin
    /// of the request's first address: a request made to rustpiped stays
    /// with rustpiped.
    #[must_use]
    pub fn redirect_policy() -> Policy {
        Policy::custom(|attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            let stays = attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin());
            if stays && is_web(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("a redirect away from rustpiped's address")
            }
        })
    }
}

fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_on_the_origin_are_its_own() {
        let origin = RustpipedOrigin::from_address("https://tube.example.org/base")
            .expect("an http(s) address");
        for own in [
            "https://tube.example.org/proxy/vi/a.jpg?host=i.ytimg.com",
            "https://TUBE.example.org:443/other",
        ] {
            assert!(origin.holds(own), "{own} is rustpiped's");
        }
        for foreign in [
            "http://tube.example.org/proxy/a.jpg",
            "https://tube.example.org:8443/proxy/a.jpg",
            "https://evil.example.org/proxy/a.jpg",
            "https://tube.example.org.evil.example/a.jpg",
            "/etc/passwd",
            "file:///etc/passwd",
            "proxy/a.jpg",
            "",
        ] {
            assert!(!origin.holds(foreign), "{foreign} is not rustpiped's");
        }
        assert_eq!(RustpipedOrigin::from_address("file:///srv"), None);
        assert_eq!(RustpipedOrigin::from_address("nonsense"), None);
    }

    #[test]
    fn a_new_path_is_the_same_origin() {
        let origin = |address: &str| RustpipedOrigin::from_address(address).expect("an address");
        assert!(origin("https://tube.example.org").is_same(&origin("https://tube.example.org/x/")));
        assert!(!origin("https://tube.example.org").is_same(&origin("http://tube.example.org")));
        assert!(!origin("https://tube.example.org").is_same(&origin("https://new.example.org")));
        assert!(
            !origin("https://tube.example.org").is_same(&origin("https://tube.example.org:8443"))
        );
    }
}
