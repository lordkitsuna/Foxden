//! `SyncPlayClient`: the SyncPlay bar's work (P21.3b, ADR 0064). It
//! opens the server's WebSocket (answering `ForceKeepAlive`, reopening
//! after a drop), measures the server's clock with `GetUtcTime` (three
//! samples, then one a minute, the best round trip reported as the
//! member's ping), joins the group the browser's cookie names (a page
//! that reloads is restored quietly), and turns the group's messages
//! into what the bar shows and the steps the player takes
//! (`SyncPlayFollower`, `sync_play_link`). Compiled on the server too
//! (islands are), where nothing runs.

use std::rc::Rc;

use leptos::prelude::*;
use leptos::serde_json;
use leptos::serde_json::Value;
use serde::Deserialize;
use serde::Serialize;
use web_sys::CustomEvent;
use web_sys::CustomEventInit;
use web_sys::MessageEvent;
use web_sys::WebSocket;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;
use web_sys::wasm_bindgen::closure::Closure;

use crate::base_url;
use crate::browser_api::Delivery;
use crate::browser_cookie;
use crate::browser_time;
use crate::clock_sync::ClockSample;
use crate::clock_sync::ClockSync;
use crate::group_message::GroupMessage;
use crate::music_queue::Repeat;
use crate::sync_play_bar::SYNC_PLAY_COOKIE;
use crate::sync_play_bar::SyncPlayLabels;
use crate::sync_play_bar::SyncPlayTarget;
use crate::sync_play_follower;
use crate::sync_play_follower::PlayerStep;
use crate::sync_play_follower::SyncPlayFollower;
use crate::sync_play_link;
use crate::sync_play_link::GroupRequest;
use crate::utc_time::UtcTime;

/// Quick clock samples after the socket opens.
const FIRST_SAMPLES: usize = 3;
/// Between later samples, in milliseconds.
const SAMPLE_EVERY: i32 = 60_000;
/// Before reopening a dropped socket, in milliseconds.
const REOPEN_AFTER: i32 = 3000;
/// How long a notice shows, in milliseconds.
const NOTICE_FOR: i32 = 5000;
/// Where a guest goes when its group ends or puts it out.
const GUEST_LEFT: &str = "web/guest/left";

/// Gives navigation.js a message of the server's
/// (`foxden-socket-message`, its text as the detail).
fn pass_on(text: &str) {
    let init = CustomEventInit::new();
    init.set_detail(&JsValue::from_str(text));
    let event = CustomEvent::new_with_event_init_dict("foxden-socket-message", &init);
    if let (Some(window), Ok(event)) = (web_sys::window(), event) {
        drop(window.dispatch_event(&event));
    }
}

/// `GET /GetUtcTime`'s answer.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UtcTimeAnswer {
    request_reception_time: String,
    response_transmission_time: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct JoinBody<'a> {
    group_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct PingBody {
    ping: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct SeekBody {
    position_ticks: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct EntryBody {
    playlist_item_id: String,
}

/// The open socket and its handlers (dropped with it).
struct Socket {
    socket: WebSocket,
    _on_open: Closure<dyn FnMut()>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_close: Closure<dyn FnMut()>,
}

/// The bar's handles; all `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct SyncPlayClient {
    target: StoredValue<SyncPlayTarget>,
    /// The group's name, and who is in it.
    pub name: RwSignal<String>,
    pub members: RwSignal<Vec<String>>,
    /// A passing message ("Ada has joined the group.").
    pub notice: RwSignal<Option<String>>,
    /// The browser is in the group (else the bar hides).
    pub active: RwSignal<bool>,
    clock: StoredValue<ClockSync>,
    follower: StoredValue<SyncPlayFollower>,
    socket: StoredValue<Option<Socket>, LocalStorage>,
    /// Bumped for every socket: an older one's tasks stop.
    generation: StoredValue<u32>,
    notice_generation: StoredValue<u32>,
}

impl SyncPlayClient {
    pub fn new(target: SyncPlayTarget) -> Self {
        Self {
            target: StoredValue::new(target),
            name: RwSignal::new(String::new()),
            members: RwSignal::new(Vec::new()),
            notice: RwSignal::new(None),
            active: RwSignal::new(true),
            clock: StoredValue::new(ClockSync::default()),
            follower: StoredValue::new(SyncPlayFollower::default()),
            socket: StoredValue::new_local(None),
            generation: StoredValue::new(0),
            notice_generation: StoredValue::new(0),
        }
    }

    /// Opens the socket; the player's requests come here from now on.
    pub fn connect(self) {
        let guest = self.target.with_value(|target| target.guest);
        let watch_pages = if guest {
            "web/guest/item"
        } else {
            "web/syncplay/room"
        };
        sync_play_link::attach_group(Rc::new(move |request| self.request(request)), watch_pages);
        let generation = self.generation.get_value() + 1;
        self.generation.set_value(generation);
        self.close_socket();
        let Some(url) = self.socket_url() else {
            return;
        };
        let Ok(socket) = WebSocket::new(&url) else {
            return;
        };
        let on_open = Closure::<dyn FnMut()>::new(move || self.opened(generation));
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(text) = event.data().as_string() {
                self.received(&text, generation);
            }
        });
        let on_close = Closure::<dyn FnMut()>::new(move || self.closed(generation));
        socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        self.socket.set_value(Some(Socket {
            socket,
            _on_open: on_open,
            _on_message: on_message,
            _on_close: on_close,
        }));
    }

    /// The page goes away: the socket closes without reopening.
    pub fn disconnect(self) {
        self.generation.update_value(|generation| *generation += 1);
        sync_play_link::leave_group();
        self.close_socket();
    }

    fn close_socket(self) {
        if let Some(socket) = self.socket.try_update_value(Option::take).flatten() {
            // Detached first: the handlers are dropped with `socket`, and
            // the browser may still fire `close` afterwards.
            socket.socket.set_onopen(None);
            socket.socket.set_onmessage(None);
            socket.socket.set_onclose(None);
            drop(socket.socket.close());
        }
    }

    fn socket_url(self) -> Option<String> {
        let path = self.target.with_value(|target| {
            format!(
                "socket?api_key={}&deviceId={}",
                target.api_key, target.device_id
            )
        });
        let url = base_url::absolute(&path)?;
        Some(format!("ws{}", url.strip_prefix("http")?))
    }

    fn is_current(self, generation: u32) -> bool {
        self.generation.get_value() == generation
    }

    fn opened(self, generation: u32) {
        leptos::task::spawn_local(async move {
            for _ in 0..FIRST_SAMPLES {
                self.measure_clock().await;
            }
            self.join().await;
            while self.is_current(generation) {
                self.report_ping().await;
                browser_time::sleep(SAMPLE_EVERY).await;
                self.measure_clock().await;
            }
        });
    }

    fn closed(self, generation: u32) {
        if !self.is_current(generation) || !self.active.get_untracked() {
            return;
        }
        leptos::task::spawn_local(async move {
            browser_time::sleep(REOPEN_AFTER).await;
            if self.is_current(generation) {
                self.connect();
            }
        });
    }

    fn received(self, text: &str, generation: u32) {
        if let Some(message) = GroupMessage::read(text) {
            self.on_group(message);
            return;
        }
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if message["MessageType"] == "ForceKeepAlive" {
            let seconds = message["Data"].as_i64().unwrap_or(60);
            self.keep_alive(generation, seconds);
        } else if matches!(
            message["MessageType"].as_str(),
            Some("Play" | "Playstate" | "GeneralCommand")
        ) {
            // Another client's command reached this socket rather than
            // the page's (the server picks one): navigation.js handles
            // it as its own (P23.7a).
            pass_on(text);
        }
    }

    /// `KeepAlive` at half the server's interval, as jellyfin-web.
    fn keep_alive(self, generation: u32, seconds: i64) {
        let every = i32::try_from(seconds.clamp(10, 600) * 500).unwrap_or(30_000);
        leptos::task::spawn_local(async move {
            loop {
                browser_time::sleep(every).await;
                if !self.is_current(generation) {
                    return;
                }
                self.socket.with_value(|socket| {
                    if let Some(socket) = socket {
                        drop(
                            socket
                                .socket
                                .send_with_str(r#"{"MessageType":"KeepAlive"}"#),
                        );
                    }
                });
            }
        });
    }

    async fn measure_clock(self) {
        let api = self.target.with_value(|target| target.api.clone());
        let sent = browser_time::now();
        let Ok(answer) = api.get_json::<UtcTimeAnswer>("GetUtcTime").await else {
            return;
        };
        let received = browser_time::now();
        let (Some(server_received), Some(server_answered)) = (
            UtcTime::parse(&answer.request_reception_time),
            UtcTime::parse(&answer.response_transmission_time),
        ) else {
            return;
        };
        self.clock.update_value(|clock| {
            clock.add(ClockSample {
                sent,
                server_received,
                server_answered,
                received,
            });
        });
    }

    async fn report_ping(self) {
        let Some(round_trip) = self.clock.with_value(ClockSync::round_trip) else {
            return;
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "milliseconds of a round trip"
        )]
        let ping = round_trip.round().max(1.0) as i64;
        self.post("SyncPlay/Ping", &PingBody { ping }).await;
    }

    async fn join(self) {
        let group_id = self.target.with_value(|target| target.group_id.clone());
        self.post(
            "SyncPlay/Join",
            &JoinBody {
                group_id: &group_id,
            },
        )
        .await;
    }

    /// A group request; failures show in the group's own messages.
    pub async fn post<B: Serialize>(self, path: &str, body: &B) {
        let api = self.target.with_value(|target| target.api.clone());
        drop(api.post_and_forget(path, body, Delivery::Normal).await);
    }

    fn on_group(self, message: GroupMessage) {
        let now = browser_time::now();
        match message {
            GroupMessage::Joined(group) => {
                self.name.set(group.name.clone());
                self.members.set(group.participants.clone());
                sync_play_link::members_changed(&group.participants);
                self.follower
                    .update_value(|follower| follower.joined(&group));
            }
            GroupMessage::UserJoined(name) => {
                self.show(&self.label(|labels| &labels.user_joined), &name);
                self.members.update(|members| members.push(name));
                self.members
                    .with_untracked(|members| sync_play_link::members_changed(members));
            }
            GroupMessage::UserLeft(name) => {
                self.show(&self.label(|labels| &labels.user_left), &name);
                self.members.update(|members| {
                    if let Some(at) = members.iter().position(|member| *member == name) {
                        members.remove(at);
                    }
                });
                self.members
                    .with_untracked(|members| sync_play_link::members_changed(members));
            }
            GroupMessage::Left | GroupMessage::NotInGroup => self.end(None),
            GroupMessage::GroupDoesNotExist => {
                self.end(Some(self.label(|labels| &labels.group_missing)));
            }
            GroupMessage::LibraryAccessDenied => {
                self.show(&self.label(|labels| &labels.access_denied), "");
            }
            GroupMessage::Queue(update) => {
                sync_play_link::queue_changed(&update);
                let step = self.clock.with_value(|clock| {
                    self.follower
                        .try_update_value(|follower| follower.queue(&update, now, clock))
                        .flatten()
                });
                if let Some(step) = step {
                    self.step(step);
                }
            }
            GroupMessage::Command(command) => {
                let Some(media) = sync_play_link::media() else {
                    return;
                };
                let steps = self.clock.with_value(|clock| {
                    self.follower
                        .try_update_value(|follower| follower.command(&command, now, clock, media))
                        .unwrap_or_default()
                });
                for step in steps {
                    self.step(step);
                }
            }
            GroupMessage::State(_) => {}
        }
    }

    /// A step to the player; a new entry without one goes to the music
    /// player or opens its page, whose player then starts it.
    fn step(self, step: PlayerStep) {
        sync_play_link::hand(step);
    }

    /// A request of the player's, sent to the group.
    fn request(self, request: GroupRequest) {
        let now = browser_time::now();
        leptos::task::spawn_local(async move {
            match request {
                GroupRequest::Report(kind, media) => {
                    let report = self.clock.with_value(|clock| {
                        self.follower
                            .with_value(|follower| follower.report(media, now, clock))
                    });
                    if let Some(report) = report {
                        self.post(kind.path(), &report).await;
                    }
                }
                GroupRequest::Unpause => self.post("SyncPlay/Unpause", &()).await,
                GroupRequest::Pause => self.post("SyncPlay/Pause", &()).await,
                GroupRequest::Seek(seconds) => {
                    let body = SeekBody {
                        position_ticks: sync_play_follower::seconds_to_ticks(seconds),
                    };
                    self.post("SyncPlay/Seek", &body).await;
                }
                GroupRequest::NextItem | GroupRequest::PreviousItem => {
                    let entry = self
                        .follower
                        .with_value(|follower| follower.entry().map(str::to_owned));
                    if let Some(entry) = entry {
                        let body = EntryBody {
                            playlist_item_id: entry,
                        };
                        let path = if request == GroupRequest::NextItem {
                            "SyncPlay/NextItem"
                        } else {
                            "SyncPlay/PreviousItem"
                        };
                        self.post(path, &body).await;
                    }
                }
                GroupRequest::SetEntry(entry) => {
                    let body = EntryBody {
                        playlist_item_id: entry,
                    };
                    self.post("SyncPlay/SetPlaylistItem", &body).await;
                }
                GroupRequest::RemoveEntry(entry) => {
                    let body = serde_json::json!({
                        "PlaylistItemIds": [entry],
                        "ClearPlaylist": false,
                        "ClearPlayingItem": false,
                    });
                    self.post("SyncPlay/RemoveFromPlaylist", &body).await;
                }
                GroupRequest::MoveEntry { entry, index } => {
                    let body = serde_json::json!({ "PlaylistItemId": entry, "NewIndex": index });
                    self.post("SyncPlay/MovePlaylistItem", &body).await;
                }
                GroupRequest::Shuffle(on) => {
                    let mode = if on { "Shuffle" } else { "Sorted" };
                    let body = serde_json::json!({ "Mode": mode });
                    self.post("SyncPlay/SetShuffleMode", &body).await;
                }
                GroupRequest::Repeat(repeat) => {
                    let mode = match repeat {
                        Repeat::Off => "RepeatNone",
                        Repeat::All => "RepeatAll",
                        Repeat::One => "RepeatOne",
                    };
                    let body = serde_json::json!({ "Mode": mode });
                    self.post("SyncPlay/SetRepeatMode", &body).await;
                }
                GroupRequest::NewQueue { item_ids, index } => {
                    let body = serde_json::json!({
                        "PlayingQueue": item_ids,
                        "PlayingItemPosition": index,
                        "StartPositionTicks": 0,
                    });
                    self.post("SyncPlay/SetNewQueue", &body).await;
                }
                GroupRequest::Queue { item_ids, next } => {
                    let mode = if next { "QueueNext" } else { "Queue" };
                    let body = serde_json::json!({ "ItemIds": item_ids, "Mode": mode });
                    self.post("SyncPlay/Queue", &body).await;
                }
            }
        });
    }

    /// The browser is no longer in the group: the cookie goes, the bar
    /// hides, the socket closes.
    fn end(self, notice: Option<String>) {
        self.active.set(false);
        self.follower.update_value(SyncPlayFollower::left);
        let path = self.target.with_value(|target| target.cookie_path.clone());
        browser_cookie::set(&format!(
            "{SYNC_PLAY_COOKIE}=; Path={path}; Max-Age=0; SameSite=Lax"
        ));
        sync_play_link::hand(PlayerStep::Stop);
        self.disconnect();
        if self.target.with_value(|target| target.guest) {
            // A guest has nowhere else to be (P21.5).
            if let (Some(window), Some(url)) = (web_sys::window(), base_url::absolute(GUEST_LEFT)) {
                drop(window.location().assign(&url));
            }
            return;
        }
        if let Some(notice) = notice {
            self.show(&notice, "");
        }
    }

    fn label(self, pick: impl Fn(&SyncPlayLabels) -> &String) -> String {
        self.target
            .with_value(|target| pick(&target.labels).clone())
    }

    /// Shows `template` with `{0}` replaced, for a few seconds.
    fn show(self, template: &str, value: &str) {
        let generation = self.notice_generation.get_value() + 1;
        self.notice_generation.set_value(generation);
        self.notice.set(Some(template.replace("{0}", value)));
        leptos::task::spawn_local(async move {
            browser_time::sleep(NOTICE_FOR).await;
            if self.notice_generation.get_value() == generation {
                self.notice.set(None);
            }
        });
    }
}
