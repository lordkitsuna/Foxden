//! `Asset`: the client's static files (theme, icon sprite, logo), built
//! into the server and served under `/web/assets/` with their content's
//! hash in the name, so browsers keep them until they change.

use axum::extract::Path;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::caller::Caller;
use crate::caller::THEME_COOKIE;

/// A static file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    stem: &'static str,
    extension: &'static str,
    content_type: &'static str,
    body: &'static str,
    hash: u64,
}

/// The style sheet.
pub const THEME: Asset = Asset::new(
    "theme",
    "css",
    "text/css; charset=utf-8",
    include_str!("../assets/theme.css"),
);
/// The icon sprite (`<use href="…#name">`).
pub const ICONS: Asset = Asset::new(
    "icons",
    "svg",
    "image/svg+xml",
    include_str!("../assets/icons.svg"),
);
/// The logo and browser icon.
pub const LOGO: Asset = Asset::new(
    "logo",
    "svg",
    "image/svg+xml",
    include_str!("../assets/favicon.svg"),
);

const ALL: [Asset; 3] = [THEME, ICONS, LOGO];

impl Asset {
    const fn new(
        stem: &'static str,
        extension: &'static str,
        content_type: &'static str,
        body: &'static str,
    ) -> Self {
        Self {
            stem,
            extension,
            content_type,
            body,
            hash: fnv1a(body.as_bytes()),
        }
    }

    /// The file name, versioned by content.
    pub fn file_name(&self) -> String {
        format!("{}-{}.{}", self.stem, self.version(), self.extension)
    }

    /// The version: the content's hash.
    pub fn version(&self) -> String {
        format!("{:016x}", self.hash)
    }

    /// The content.
    pub const fn body(&self) -> &'static str {
        self.body
    }

    /// Its address relative to `<base href>`.
    pub fn href(&self) -> String {
        format!("web/assets/{}", self.file_name())
    }
}

/// `GET /web/assets/{file}`: a current asset, cached for a year. The
/// theme also sets a cookie naming its version, so later pages link it
/// instead of inlining it (`page_shell`).
pub async fn serve(Path(file): Path<String>, caller: Caller) -> Response {
    let Some(asset) = ALL.iter().find(|asset| asset.file_name() == file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static(asset.content_type),
        ),
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        ),
    ];
    let mut response = (headers, asset.body).into_response();
    if *asset == THEME {
        let path = caller.base().web("");
        let cookie = format!(
            "{THEME_COOKIE}={}; Path={}; Max-Age=31536000; SameSite=Lax",
            asset.version(),
            path.trim_end_matches('/')
        );
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

/// 64-bit FNV-1a: stable across builds and Rust versions.
const fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_content() {
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c, "the FNV-1a test vector");
        assert!(THEME.file_name().starts_with("theme-") && THEME.file_name().ends_with(".css"));
        assert_ne!(THEME.hash, ICONS.hash, "different files, different names");
    }
}
