//! The system's media controls (P15.10d, ADR 0035): the Media Session
//! API, as jellyfin-web's `mediaSessionSubscriber` uses it: the track's
//! title, artists, album and cover, the play, pause, previous, next and
//! seek actions, and the position. Reached through `Reflect`, since
//! web-sys puts the API behind its unstable flag; browsers without it
//! are skipped.
//!
//! Inside the Jellyfin Android app, whose WebView has no Media Session
//! API, the same goes to the app's shell (`NativeShell.updateMediaSession`
//! and `hideMediaSession`), as jellyfin-web's subscriber sends it there:
//! that call is what starts the app's media notification and foreground
//! service, without which Android stops the page about half a minute
//! after the app leaves the screen. The notification's buttons and the
//! headset's keys call `NavigationHelper.playbackManager`, which
//! navigation.js turns into `foxden-media-action` events.

use std::cell::RefCell;

use web_sys::js_sys::Array;
use web_sys::js_sys::Date;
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
    PlayPause,
    Previous,
    Next,
    Stop,
    /// Seconds.
    SeekTo(f64),
    /// Seconds from the position (back when negative).
    SeekBy(f64),
}

/// The actions handled, by their Media Session names.
const ACTIONS: [&str; 5] = ["play", "pause", "previoustrack", "nexttrack", "seekto"];
/// The event navigation.js turns the app's `playbackManager` calls into.
const SHELL_EVENT: &str = "foxden-media-action";
/// How far the app's rewind and fast forward buttons go (jellyfin-web's
/// default skip lengths).
const REWIND_SECONDS: f64 = -10.0;
const FAST_FORWARD_SECONDS: f64 = 30.0;
/// Position updates sent to the app's shell at most this often.
const SHELL_POSITION_INTERVAL_MS: f64 = 1000.0;

/// The installed action handlers (kept alive while the player is).
pub struct MediaSession {
    #[expect(dead_code, reason = "held so that the browser's handlers stay valid")]
    handlers: Vec<Closure<dyn FnMut(JsValue)>>,
    /// The listener for the app's commands, removed with the player.
    shell_listener: Closure<dyn FnMut(JsValue)>,
}

impl MediaSession {
    /// Sends the system's actions, and the Android app's, to `act`.
    pub fn install(act: impl Fn(MediaAction) + Clone + 'static) -> Self {
        let shell_act = act.clone();
        let shell_listener = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            let detail = Reflect::get(&event, &JsValue::from_str("detail")).unwrap_or_default();
            let name = Reflect::get(&detail, &JsValue::from_str("action"))
                .ok()
                .and_then(|name| name.as_string())
                .unwrap_or_default();
            if let Some(action) = shell_action(&name, number(&detail, "ms")) {
                shell_act(action);
            }
        });
        if let Some(window) = web_sys::window() {
            drop(window.add_event_listener_with_callback(
                SHELL_EVENT,
                shell_listener.as_ref().unchecked_ref(),
            ));
        }
        let mut handlers = Vec::new();
        let browser = session().and_then(|session| {
            let set_handler = method(&session, "setActionHandler")?;
            Some((session, set_handler))
        });
        if let Some((session, set_handler)) = browser {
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
        }
        Self {
            handlers,
            shell_listener,
        }
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        if let Some(window) = web_sys::window() {
            drop(window.remove_event_listener_with_callback(
                SHELL_EVENT,
                self.shell_listener.as_ref().unchecked_ref(),
            ));
        }
    }
}

/// The action of the app's `playbackManager` method `name` (`ms` for
/// `seekMs`), as its notification and headset keys call them.
fn shell_action(name: &str, ms: f64) -> Option<MediaAction> {
    Some(match name {
        "unpause" => MediaAction::Play,
        "pause" => MediaAction::Pause,
        "playPause" => MediaAction::PlayPause,
        "previousTrack" => MediaAction::Previous,
        "nextTrack" => MediaAction::Next,
        "rewind" => MediaAction::SeekBy(REWIND_SECONDS),
        "fastForward" => MediaAction::SeekBy(FAST_FORWARD_SECONDS),
        "stop" => MediaAction::Stop,
        "seekMs" => MediaAction::SeekTo(ms / 1000.0),
        _ => return None,
    })
}

/// What the app's notification shows, sent again with each change.
#[derive(Default)]
struct ShellState {
    entry: Option<QueueEntry>,
    playing: bool,
    /// Seconds.
    position: f64,
    duration: f64,
    /// When the position was last sent (`Date.now()`).
    sent_at: f64,
}

thread_local! {
    static SHELL: RefCell<ShellState> = RefCell::default();
}

/// Sends the shell state to the app with jellyfin-web's event name
/// `action`; a position update (`timeupdate`) at most once a second.
fn report_to_shell(action: &str) {
    let Some((shell, update)) = shell_method("updateMediaSession") else {
        return;
    };
    let now = Date::now();
    let info = SHELL.with_borrow_mut(|state| {
        let entry = state.entry.as_ref()?;
        if action == "timeupdate" && now - state.sent_at < SHELL_POSITION_INTERVAL_MS {
            return None;
        }
        state.sent_at = now;
        let duration = if state.duration > 0.0 {
            state.duration
        } else {
            entry.seconds
        };
        let info = Object::new();
        set(&info, "action", &JsValue::from_str(action));
        set(&info, "isLocalPlayer", &JsValue::TRUE);
        set(&info, "itemId", &JsValue::from_str(&entry.id));
        set(&info, "title", &JsValue::from_str(&entry.name));
        set(&info, "artist", &JsValue::from_str(&entry.artists));
        set(&info, "album", &JsValue::from_str(&entry.album));
        set(
            &info,
            "duration",
            &JsValue::from_f64((duration * 1000.0).round()),
        );
        set(
            &info,
            "position",
            &JsValue::from_f64((state.position * 1000.0).round()),
        );
        if let Some(src) = entry.image.as_deref().and_then(base_url::absolute) {
            set(&info, "imageUrl", &JsValue::from_str(&src));
        }
        set(&info, "canSeek", &JsValue::from_bool(duration > 0.0));
        set(&info, "isPaused", &JsValue::from_bool(!state.playing));
        Some(info)
    });
    if let Some(info) = info {
        drop(update.call1(&shell, &info));
    }
}

/// `window.NativeShell` and its method `name`, inside the Android app.
fn shell_method(name: &str) -> Option<(JsValue, Function)> {
    let window = web_sys::window()?;
    let shell = Reflect::get(&window, &JsValue::from_str("NativeShell"))
        .ok()
        .filter(JsValue::is_object)?;
    let function = method(&shell, name)?;
    Some((shell, function))
}

/// Shows `entry` in the system's controls.
pub fn set_metadata(entry: &QueueEntry) {
    SHELL.with_borrow_mut(|state| {
        state.entry = Some(entry.clone());
        state.position = 0.0;
        state.duration = entry.seconds;
    });
    report_to_shell("playbackstart");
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
    SHELL.with_borrow_mut(|state| *state = ShellState::default());
    if let Some((shell, hide)) = shell_method("hideMediaSession") {
        drop(hide.call0(&shell));
    }
    if let Some(session) = session() {
        set(&session, "metadata", &JsValue::NULL);
        set(&session, "playbackState", &JsValue::from_str("none"));
    }
}

/// Whether the system shows playing or paused.
pub fn set_playing(playing: bool) {
    SHELL.with_borrow_mut(|state| state.playing = playing);
    report_to_shell(if playing { "unpause" } else { "pause" });
    if let Some(session) = session() {
        let state = if playing { "playing" } else { "paused" };
        set(&session, "playbackState", &JsValue::from_str(state));
    }
}

/// The position the system shows (seconds).
pub fn set_position(position: f64, duration: f64) {
    SHELL.with_borrow_mut(|state| {
        state.position = position;
        if duration.is_finite() && duration > 0.0 {
            state.duration = duration;
        }
    });
    report_to_shell("timeupdate");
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
