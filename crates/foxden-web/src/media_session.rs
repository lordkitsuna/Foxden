//! The system's media controls (P15.10d, ADR 0035): the Media Session
//! API, as jellyfin-web's `mediaSessionSubscriber` uses it: the track's
//! title, artists, album and cover, the play, pause, previous, next and
//! seek actions, and the position. Reached through `Reflect`, since
//! web-sys puts the API behind its unstable flag; browsers without it
//! are skipped.

use web_sys::js_sys::Array;
use web_sys::js_sys::Function;
use web_sys::js_sys::Object;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;
use web_sys::wasm_bindgen::closure::Closure;

use crate::base_url;
use crate::music_queue::QueueEntry;

/// An action the system's controls ask for.
pub enum MediaAction {
    Play,
    Pause,
    Previous,
    Next,
    /// Seconds.
    SeekTo(f64),
}

/// The actions handled, by their Media Session names.
const ACTIONS: [&str; 5] = ["play", "pause", "previoustrack", "nexttrack", "seekto"];

/// The installed action handlers (kept alive while the player is).
pub struct MediaSession {
    #[expect(dead_code, reason = "held so that the browser's handlers stay valid")]
    handlers: Vec<Closure<dyn FnMut(JsValue)>>,
}

impl MediaSession {
    /// Sends the system's actions to `act`; `None` without the API.
    pub fn install(act: impl Fn(MediaAction) + Clone + 'static) -> Option<Self> {
        let session = session()?;
        let set_handler = method(&session, "setActionHandler")?;
        let mut handlers = Vec::new();
        for name in ACTIONS {
            let act = act.clone();
            let handler = Closure::<dyn FnMut(JsValue)>::new(move |details: JsValue| {
                act(match name {
                    "play" => MediaAction::Play,
                    "pause" => MediaAction::Pause,
                    "previoustrack" => MediaAction::Previous,
                    "nexttrack" => MediaAction::Next,
                    _ => MediaAction::SeekTo(number(&details, "seekTime")),
                });
            });
            // A browser may refuse an action it does not know.
            drop(set_handler.call2(&session, &JsValue::from_str(name), handler.as_ref()));
            handlers.push(handler);
        }
        Some(Self { handlers })
    }
}

/// Shows `entry` in the system's controls.
pub fn set_metadata(entry: &QueueEntry) {
    let (Some(session), Some(window)) = (session(), web_sys::window()) else {
        return;
    };
    let Some(constructor) = Reflect::get(&window, &JsValue::from_str("MediaMetadata"))
        .ok()
        .and_then(|constructor| constructor.dyn_into::<Function>().ok())
    else {
        return;
    };
    let init = Object::new();
    set(&init, "title", &JsValue::from_str(&entry.name));
    set(&init, "artist", &JsValue::from_str(&entry.artists));
    set(&init, "album", &JsValue::from_str(&entry.album));
    let artwork = Array::new();
    if let Some(src) = entry.image.as_deref().and_then(base_url::absolute) {
        let image = Object::new();
        set(&image, "src", &JsValue::from_str(&src));
        artwork.push(&image);
    }
    set(&init, "artwork", &artwork);
    if let Ok(metadata) = Reflect::construct(&constructor, &Array::of1(&init)) {
        set(&session, "metadata", &metadata);
    }
}

/// Nothing playing any more: the system's controls let go.
pub fn clear() {
    if let Some(session) = session() {
        set(&session, "metadata", &JsValue::NULL);
        set(&session, "playbackState", &JsValue::from_str("none"));
    }
}

/// Whether the system shows playing or paused.
pub fn set_playing(playing: bool) {
    if let Some(session) = session() {
        let state = if playing { "playing" } else { "paused" };
        set(&session, "playbackState", &JsValue::from_str(state));
    }
}

/// The position the system shows (seconds).
pub fn set_position(position: f64, duration: f64) {
    let Some(session) = session() else {
        return;
    };
    if !duration.is_finite() || duration <= 0.0 {
        return;
    }
    let Some(set_state) = method(&session, "setPositionState") else {
        return;
    };
    let state = Object::new();
    set(&state, "duration", &JsValue::from_f64(duration));
    set(
        &state,
        "position",
        &JsValue::from_f64(position.clamp(0.0, duration)),
    );
    set(&state, "playbackRate", &JsValue::from_f64(1.0));
    drop(set_state.call1(&session, &state));
}

/// `navigator.mediaSession`, where the browser has it.
fn session() -> Option<JsValue> {
    let navigator = web_sys::window()?.navigator();
    Reflect::get(&navigator, &JsValue::from_str("mediaSession"))
        .ok()
        .filter(JsValue::is_object)
}

fn method(object: &JsValue, name: &str) -> Option<Function> {
    Reflect::get(object, &JsValue::from_str(name))
        .ok()?
        .dyn_into::<Function>()
        .ok()
}

fn number(object: &JsValue, key: &str) -> f64 {
    Reflect::get(object, &JsValue::from_str(key))
        .ok()
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0)
}

fn set(object: &JsValue, key: &str, value: &JsValue) {
    drop(Reflect::set(object, &JsValue::from_str(key), value));
}
