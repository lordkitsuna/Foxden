//! `SyncPlayBar`: the SyncPlay island in the shell's `#sync-play-bar`
//! slot (P21.3b), rendered on every page while the browser's cookie
//! names a group. It stays across page swaps, holds the WebSocket
//! (`SyncPlayClient`), and shows the group's name, its members, passing
//! notices, and a Leave button (a plain form: it works without script).

use leptos::ev;
use leptos::prelude::*;

use crate::browser_api::BrowserApi;
use crate::sync_play_client::SyncPlayClient;

/// The cookie naming the browser's group (readable by the island, which
/// clears it when the group ends).
pub const SYNC_PLAY_COOKIE: &str = "foxden-syncplay";

/// What the bar is given by the shell.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SyncPlayTarget {
    /// The API as the page's user.
    pub api: BrowserApi,
    pub group_id: String,
    /// The browser's device id and token, for the socket's address.
    pub device_id: String,
    pub api_key: String,
    /// The cookie's path (the web client's).
    pub cookie_path: String,
    /// The browser is a guest let in by a link (P21.5): items open on
    /// guest pages, and leaving or the group's end leads to its farewell.
    pub guest: bool,
    pub labels: SyncPlayLabels,
}

/// The bar's words, in the page's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SyncPlayLabels {
    /// "SyncPlay".
    pub title: String,
    /// "Leave group".
    pub leave: String,
    /// "{0} has joined the group."
    pub user_joined: String,
    /// "{0} has left the group."
    pub user_left: String,
    pub group_missing: String,
    pub access_denied: String,
}

/// The bar.
#[island(lazy)]
pub fn SyncPlayBar(target: SyncPlayTarget) -> impl IntoView {
    let labels = target.labels.clone();
    let leave_action = if target.guest {
        "web/guest/leave"
    } else {
        "web/syncplay/leave"
    };
    let client = SyncPlayClient::new(target);
    let leave = window_event_listener(ev::pagehide, move |_| client.disconnect());
    on_cleanup(move || leave.remove());
    // In the browser only.
    Effect::new(move |_| client.connect());
    let members = move || client.members.get().join(", ");
    view! {
        <div class="sync-play-bar" hidden=move || !client.active.get() && client.notice.get().is_none()>
            <span class="sync-play-title">{labels.title}</span>
            <span class="sync-play-name">{move || client.name.get()}</span>
            <span class="sync-play-members muted">{members}</span>
            <span class="sync-play-notice" aria-live="polite">{move || client.notice.get()}</span>
            <form method="post" action=leave_action data-reload="">
                <button class="button secondary" type="submit">{labels.leave}</button>
            </form>
        </div>
    }
}
