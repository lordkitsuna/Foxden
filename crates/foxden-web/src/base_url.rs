//! Addresses relative to the page's `<base href>` made absolute, for
//! what does not resolve them itself (a desktop app's mpv, the system's
//! media controls). Compiled on the server too (islands are).

use web_sys::Url;

/// `url` (relative to `<base href>`) made absolute.
pub fn absolute(url: &str) -> Option<String> {
    let base = web_sys::window()?.document()?.base_uri().ok()??;
    Url::new_with_base(url, &base).ok().map(|url| url.href())
}
