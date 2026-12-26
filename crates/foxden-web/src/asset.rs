//! `Asset`: the client's static files (theme, icon sprite, logo), built
//! into the server and served under `/web/assets/` with their content's
//! hash in the name, so browsers keep them until they change.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;

use crate::caller;
use crate::caller::Caller;
use crate::caller::THEME_COOKIE;
use crate::web_state::WebState;

/// A static file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    stem: &'static str,
    extension: &'static str,
    content_type: &'static str,
    body: &'static str,
    hash: u64,
    /// `stem.version.extension` instead of `stem-version.extension`.
    dotted: bool,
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

/// Page navigation and the service worker's registration (ADR 0033).
pub const NAVIGATION: Asset = Asset::new(
    "navigation",
    "js",
    "text/javascript; charset=utf-8",
    include_str!("../assets/navigation.js"),
);
/// Named for the Jellyfin Android app, which looks for jellyfin-web's
/// `main.*.bundle.js` (the file says why); it runs nothing.
pub const APP_BRIDGE: Asset = Asset {
    stem: "main",
    extension: "bundle.js",
    content_type: "text/javascript; charset=utf-8",
    body: include_str!("../assets/main.bundle.js"),
    hash: fnv1a(include_str!("../assets/main.bundle.js").as_bytes()),
    dotted: true,
};
/// The service worker, served at a fixed address (`web/sw.js`).
const SERVICE_WORKER: &str = include_str!("../assets/service-worker.js");

const ALL: [Asset; 5] = [THEME, ICONS, LOGO, NAVIGATION, APP_BRIDGE];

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
            dotted: false,
        }
    }

    /// The file name, versioned by content.
    pub fn file_name(&self) -> String {
        let separator = if self.dotted { "." } else { "-" };
        format!(
            "{}{separator}{}.{}",
            self.stem,
            self.version(),
            self.extension
        )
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

/// `GET /web/assets/{file}`: a current asset, cached for a year (but
/// `APP_BRIDGE`). The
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
            // The Android app must see the bridge's request on every page
            // load (it answers it itself), so that one is never cached.
            HeaderValue::from_static(if *asset == APP_BRIDGE {
                "no-cache"
            } else {
                "public, max-age=31536000, immutable"
            }),
        ),
    ];
    let mut response = (headers, asset.body).into_response();
    if *asset == THEME {
        let cookie = caller::cookie_text(&caller, THEME_COOKIE, &asset.version(), 31_536_000);
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

/// `GET /web/sw.js`: the service worker, its version the assets' and
/// the WASM package's versions (a new release installs a new worker,
/// which drops the old caches), allowed to control the whole base URL
/// (images live outside `/web/`).
pub async fn service_worker(State(state): State<WebState>, caller: Caller) -> Response {
    let mut versions = String::new();
    for asset in ALL {
        versions.push_str(&asset.version());
    }
    versions.push_str(&state.package_version);
    let version = format!("{:016x}", fnv1a(versions.as_bytes()));
    let body = SERVICE_WORKER.replace("__VERSION__", &version);
    let scope = caller.base().href();
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(scope) = HeaderValue::from_str(&scope) {
        headers.insert("service-worker-allowed", scope);
    }
    response
}

/// 64-bit FNV-1a: stable across builds and Rust versions.
pub const fn fnv1a(bytes: &[u8]) -> u64 {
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
        let bridge = APP_BRIDGE.file_name();
        assert!(
            bridge.starts_with("main.") && bridge.ends_with(".bundle.js") && !bridge.contains('/'),
            "the name the Android app looks for (main.*.bundle.js): {bridge}"
        );
    }
}
