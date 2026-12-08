//! `BasePath`: the server's `BaseUrl` (`""` or `"/jellyfin"`), which
//! jf-server puts on each request after stripping it from the path. Pages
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

    /// The `<base href>` value: the base URL with a trailing slash.
    #[must_use]
    pub fn href(&self) -> String {
        format!("{}/", self.0)
    }
}
