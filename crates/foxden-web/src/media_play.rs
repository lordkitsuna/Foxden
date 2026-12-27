//! `play`: starts a media element and takes the answer of its `play()`
//! promise, which rejects when a pause or a new source comes first
//! (`AbortError`) or the browser refuses to start (`NotAllowedError`).
//! Left alone, a rejection is an unhandled page error; the element's own
//! events (`playing`, `pause`, `error`) already say what happened.

use wasm_bindgen_futures::JsFuture;
use web_sys::HtmlMediaElement;

/// Starts `element`, ignoring a refused or interrupted start.
pub fn play(element: &HtmlMediaElement) {
    if let Ok(promise) = element.play() {
        leptos::task::spawn_local(async move {
            drop(JsFuture::from(promise).await);
        });
    }
}
