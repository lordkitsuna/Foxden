//! Cookies the browser sets itself (settings, the music queue): `Secure`
//! when the page came over HTTPS, as the server's are.

use web_sys::HtmlDocument;
use web_sys::wasm_bindgen::JsCast;

/// Sets `cookie` (`name=value; attributes`), adding `Secure` on HTTPS.
pub fn set(cookie: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let https = window
        .location()
        .protocol()
        .is_ok_and(|protocol| protocol == "https:");
    let text = if https {
        format!("{cookie}; Secure")
    } else {
        cookie.to_owned()
    };
    if let Some(document) = window
        .document()
        .and_then(|document| document.dyn_into::<HtmlDocument>().ok())
    {
        drop(document.set_cookie(&text));
    }
}
