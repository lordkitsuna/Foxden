//! `BasePath`: the server's `BaseUrl` (`""` or `"/jellyfin"`), which
//! foxden-server puts on each request after stripping it from the path. Pages
//! link relative to `<base href="{BasePath}/">`; redirects and cookies
//! need it spelled out.

/// The server's base URL, without a trailing slash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BasePath(pub String);

impl BasePath {
    /// The absolute path of `rest` below the web client (`/web/{rest}`).
    #[must_use]
    pub fn web(&self, rest: &str) -> String {
        format!("{}/web/{rest}", self.0)
    }

    /// Where to go after signing in: `next` (a path below `/web/` without
    /// the base URL, as the sign-in redirect recorded it), else home.
    /// Anything else is ignored, so the parameter cannot send the browser
    /// to another site.
    #[must_use]
    pub fn return_to(&self, next: Option<&str>) -> String {
        match next {
            Some(path)
                if path.starts_with("/web/") && !path.contains("//") && !path.contains('\\') =>
            {
                format!("{}{path}", self.0)
            }
            _ => self.web(""),
        }
    }

    /// The `<base href>` value: the base URL with a trailing slash.
    #[must_use]
    pub fn href(&self) -> String {
        format!("{}/", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_addresses_stay_in_the_client() {
        let base = BasePath("/jf".to_owned());
        assert_eq!(
            base.return_to(Some("/web/item/abc?x=1")),
            "/jf/web/item/abc?x=1"
        );
        assert_eq!(base.return_to(None), "/jf/web/");
        for hostile in [
            "//evil.example/web/",
            "https://evil.example",
            "/web//evil",
            "/Items/x",
            "/web\\x",
        ] {
            assert_eq!(base.return_to(Some(hostile)), "/jf/web/", "{hostile}");
        }
    }
}
