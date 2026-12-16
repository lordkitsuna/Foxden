//! `NativePlayer`: the desktop apps' mpv player (Jellyfin Media Player,
//! Jellyfin Desktop), reached through what the app injects into the page:
//! `window.NativeShell` (its device profile) and `window.api.player` (a
//! Qt web channel object: calls are fire-and-forget, events are signals
//! with `connect`/`disconnect`). Positions are milliseconds, the rate a
//! thousandth, the volume a percentage; the app's documentation for web
//! developers describes them (ADR 0034 notes). mpv draws the video under
//! the page, which turns transparent over it.
//! Compiled on the server too (islands are), where there is no shell.

use leptos::serde_json;
use leptos::serde_json::Value;
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::Array;
use web_sys::js_sys::Function;
use web_sys::js_sys::JSON;
use web_sys::js_sys::Object;
use web_sys::js_sys::Promise;
use web_sys::js_sys::Reflect;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;
use web_sys::wasm_bindgen::closure::Closure;

/// What the player hears from mpv.
pub enum NativeEvent {
    Playing,
    Paused,
    /// Seconds.
    Position(f64),
    /// Seconds.
    Duration(f64),
    Finished,
    Error,
    /// Waiting for data (or a seek), while not paused.
    Buffering,
}

/// The signals listened to, with their event.
const SIGNALS: [&str; 7] = [
    "playing",
    "paused",
    "positionUpdate",
    "updateDuration",
    "finished",
    "error",
    "buffering",
];

/// What `load` plays.
pub struct NativeMedia<'a> {
    /// `video`, or `music` (mpv then draws nothing).
    pub kind: &'static str,
    /// The stream's absolute address.
    pub url: &'a str,
    pub start_seconds: f64,
    /// Plays once loaded; else stays paused there (mpv's `pause=yes`).
    pub autoplay: bool,
    /// `#N` (the Nth audio track, from 1), or empty for mpv's choice.
    pub audio: String,
    /// `#N`, `#,{url}` for a subtitle file, or empty for none.
    pub subtitle: String,
}

/// mpv, connected.
pub struct NativePlayer {
    player: JsValue,
    connections: Vec<Connection>,
}

/// A handler connected to one of mpv's signals.
struct Connection {
    signal: &'static str,
    handler: Closure<dyn FnMut(JsValue)>,
}

impl NativePlayer {
    /// Whether the page runs inside a desktop app with a native player.
    pub fn is_present() -> bool {
        let Some(window) = web_sys::window() else {
            return false;
        };
        let has = |name: &str| Reflect::has(&window, &JsValue::from_str(name)).unwrap_or(false);
        has("NativeShell") && (has("api") || has("apiPromise"))
    }

    /// The app's device profile (`NativeShell.AppHost.getDeviceProfile()`),
    /// as JSON.
    pub fn device_profile() -> Option<Value> {
        let window = web_sys::window()?;
        let host = Reflect::get(
            &Reflect::get(&window, &JsValue::from_str("NativeShell")).ok()?,
            &JsValue::from_str("AppHost"),
        )
        .ok()?;
        let get = Reflect::get(&host, &JsValue::from_str("getDeviceProfile"))
            .ok()?
            .dyn_into::<Function>()
            .ok()?;
        let profile = get.call0(&host).ok()?;
        let text = JSON::stringify(&profile).ok()?.as_string()?;
        serde_json::from_str(&text).ok()
    }

    /// Connects to mpv (`window.api`, or `window.apiPromise` while the
    /// channel opens), sending its events to `listen`.
    pub async fn connect(listen: impl Fn(NativeEvent) + Clone + 'static) -> Option<Self> {
        let window = web_sys::window()?;
        let mut api = Reflect::get(&window, &JsValue::from_str("api"))
            .ok()
            .filter(|api| api.is_object());
        if api.is_none() {
            let promise: Promise = Reflect::get(&window, &JsValue::from_str("apiPromise"))
                .ok()?
                .dyn_into()
                .ok()?;
            api = JsFuture::from(promise).await.ok();
        }
        let player = Reflect::get(&api?, &JsValue::from_str("player"))
            .ok()
            .filter(JsValue::is_object)?;
        let mut connections = Vec::new();
        for name in SIGNALS {
            let listen = listen.clone();
            let handler = Closure::<dyn FnMut(JsValue)>::new(move |value: JsValue| {
                let seconds = || value.as_f64().unwrap_or(0.0) / 1000.0;
                listen(match name {
                    "playing" => NativeEvent::Playing,
                    "paused" => NativeEvent::Paused,
                    "positionUpdate" => NativeEvent::Position(seconds()),
                    "updateDuration" => NativeEvent::Duration(seconds()),
                    "finished" => NativeEvent::Finished,
                    "buffering" => NativeEvent::Buffering,
                    _ => NativeEvent::Error,
                });
            });
            signal_call(&player, name, "connect", &handler);
            connections.push(Connection {
                signal: name,
                handler,
            });
        }
        Some(Self {
            player,
            connections,
        })
    }

    /// Plays `media` (`load(url, positionData, streamData, audio,
    /// subtitle)`).
    pub fn load(&self, media: &NativeMedia<'_>) {
        let position = Object::new();
        set(
            &position,
            "startMilliseconds",
            &JsValue::from_f64((media.start_seconds * 1000.0).round()),
        );
        set(&position, "autoplay", &JsValue::from_bool(media.autoplay));
        let stream = Object::new();
        set(&stream, "type", &JsValue::from_str(media.kind));
        set(&stream, "headers", &Object::new());
        set(&stream, "metadata", &Object::new());
        set(&stream, "media", &Object::new());
        self.call(
            "load",
            &[
                JsValue::from_str(media.url),
                JsValue::from(position),
                JsValue::from(stream),
                JsValue::from_str(&media.audio),
                JsValue::from_str(&media.subtitle),
            ],
        );
    }

    pub fn play(&self) {
        self.call("play", &[]);
    }

    pub fn pause(&self) {
        self.call("pause", &[]);
    }

    pub fn stop(&self) {
        self.call("stop", &[]);
    }

    pub fn seek_to(&self, seconds: f64) {
        self.call("seekTo", &[JsValue::from_f64((seconds * 1000.0).round())]);
    }

    /// `volume` from 0 to 1.
    pub fn set_volume(&self, volume: f64) {
        self.call("setVolume", &[JsValue::from_f64((volume * 100.0).round())]);
    }

    pub fn set_muted(&self, muted: bool) {
        self.call("setMuted", &[JsValue::from_bool(muted)]);
    }

    /// `rate` 1.0 for normal speed.
    pub fn set_rate(&self, rate: f64) {
        self.call(
            "setPlaybackRate",
            &[JsValue::from_f64((rate * 1000.0).round())],
        );
    }

    /// Stops listening (the player stays as it is).
    pub fn disconnect(self) {
        for connection in &self.connections {
            signal_call(
                &self.player,
                connection.signal,
                "disconnect",
                &connection.handler,
            );
        }
    }

    /// `api.player[name](...arguments)`, fire-and-forget.
    fn call(&self, name: &str, arguments: &[JsValue]) {
        let Ok(function) = Reflect::get(&self.player, &JsValue::from_str(name))
            .and_then(JsCast::dyn_into::<Function>)
        else {
            return;
        };
        let list = Array::new();
        for argument in arguments {
            list.push(argument);
        }
        drop(function.apply(&self.player, &list));
    }
}

/// `player[signal][method](handler)`: connects or disconnects a handler.
fn signal_call(
    player: &JsValue,
    signal: &str,
    method: &str,
    handler: &Closure<dyn FnMut(JsValue)>,
) {
    let Ok(target) = Reflect::get(player, &JsValue::from_str(signal)) else {
        return;
    };
    let Ok(function) =
        Reflect::get(&target, &JsValue::from_str(method)).and_then(JsCast::dyn_into::<Function>)
    else {
        return;
    };
    drop(function.call1(&target, handler.as_ref()));
}

/// `object[key] = value`.
fn set(object: &Object, key: &str, value: &JsValue) {
    drop(Reflect::set(object, &JsValue::from_str(key), value));
}
