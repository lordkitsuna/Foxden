//! The Jellyfin Android app's fullscreen: its shell's
//! `NativeShell.enableFullscreen()` turns the phone to landscape and
//! hides the system bars (`disableFullscreen()` undoes it), which
//! jellyfin-web calls for its video page. The app's WebView does not
//! take the page's own fullscreen requests.

use web_sys::js_sys::Function;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;

/// The player frame's class while the app shows it fullscreen
/// (navigation.js undoes it when the page is left).
pub const APP_FULLSCREEN: &str = "app-fullscreen";

/// Whether the page runs in a shell with fullscreen of its own.
#[must_use]
pub fn is_available() -> bool {
    method("enableFullscreen").is_some()
}

/// Asks the shell for fullscreen, or to leave it.
pub fn set(on: bool) {
    let name = if on {
        "enableFullscreen"
    } else {
        "disableFullscreen"
    };
    if let Some((shell, function)) = method(name) {
        drop(function.call0(&shell));
    }
}

/// `NativeShell` and its function `name`, when the shell has it.
fn method(name: &str) -> Option<(JsValue, Function)> {
    let window = web_sys::window()?;
    let shell = Reflect::get(&window, &JsValue::from_str("NativeShell")).ok()?;
    if shell.is_undefined() || shell.is_null() {
        return None;
    }
    let function = Reflect::get(&shell, &JsValue::from_str(name))
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    Some((shell, function))
}
