//! `MusicPlayer`: the music player island in the shell's `#music-bar`
//! slot (ADR 0035). It stays across page swaps, restores the queue kept
//! in the browser, plays what pages' `data-music-play` buttons hand it,
//! and shows the mini player bar: cover, title and artists, previous,
//! play/pause and next, the position, volume.

use leptos::ev;
use leptos::prelude::*;

use crate::browser_api::BrowserApi;
use crate::equalizer_chain;
use crate::media_session::MediaSession;
use crate::music_now_playing::NowPlayingView;
use crate::music_playback::FollowEvent;
use crate::music_playback::MusicPlayback;
use crate::playback_report;
use crate::remote_command::RemoteCommand;
use crate::sync_play_link;

/// What the music player is given by the shell.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MusicTarget {
    /// The API as the page's user.
    pub api: BrowserApi,
    /// The browser's device id and token, for the stream addresses.
    pub device_id: String,
    pub api_key: String,
    /// The user's id: the queue is kept per user.
    pub user_id: String,
    /// The icon sprite's address.
    pub icons: String,
    /// Whether playback is reported (`Sessions/Playing`); not for guests
    /// (P21.5), whom the server refuses.
    pub reports: bool,
    pub labels: MusicLabels,
}

/// The bar's words, in the page's language.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MusicLabels {
    pub play: String,
    pub pause: String,
    pub previous: String,
    pub next: String,
    pub mute: String,
    pub unmute: String,
    pub failed: String,
    pub shuffle: String,
    pub repeat: String,
    pub repeat_all: String,
    pub repeat_one: String,
    /// "Next Up": the queue, and the button opening the view.
    pub next_up: String,
    /// "Recently Played".
    pub history: String,
    pub remove: String,
    pub close: String,
    /// "Crossfade".
    pub crossfade: String,
    pub off: String,
    pub lyrics: String,
    /// "Add to playlist": the queue's tracks into a playlist.
    pub add_to_playlist: String,
}

/// The music player.
#[island(lazy)]
pub fn MusicPlayer(target: MusicTarget) -> impl IntoView {
    let music = MusicPlayback::new(target);
    let clicks = window_event_listener(ev::click, move |event| music.on_click(&event));
    let leave = window_event_listener(ev::pagehide, move |_| music.leave());
    // Another client's commands and `Play` of tracks (P23.7a), which
    // navigation.js passes on.
    let remote = window_event_listener_untyped("foxden-remote-music", move |event| {
        if let Some(command) = RemoteCommand::from_event(&event) {
            music.remote(command);
        }
    });
    let remote_play =
        window_event_listener_untyped("foxden-remote-play", move |_| music.take_remote_play());
    let keys = window_event_listener(ev::keydown, move |event| {
        if event.key() == "Escape" && music.open.get_untracked() {
            music.open.set(false);
        }
    });
    // The equalizer profile chosen on the settings page (P23.8p).
    let equalizer = window_event_listener_untyped(equalizer_chain::CHANGE_EVENT, move |event| {
        if music.is_equalizer_change(&event) {
            music.load_equalizer();
        }
    });
    let reports = StoredValue::new(None::<IntervalHandle>);
    on_cleanup(move || {
        if let Some(Some(handle)) = reports.try_get_value() {
            handle.clear();
        }
        equalizer.remove();
        clicks.remove();
        leave.remove();
        keys.remove();
        remote.remove();
        remote_play.remove();
        sync_play_link::leave_music();
    });
    // In the browser only: the queue and crossfade kept there, and the
    // system's media controls (held while the player lives).
    let media_session = StoredValue::new_local(None::<MediaSession>);
    Effect::new(move |_| {
        music.restore();
        music.load_equalizer();
        // A `Play` that brought the player with this page.
        music.take_remote_play();
        music.deck.restore_crossfade();
        sync_play_link::attach_music(music.music_handle());
        media_session.set_value(Some(MediaSession::install(move |action| {
            music.media_action(action)
        })));
        // Progress reports on the clock, paused too (jellyfin-web's
        // progress timer).
        if let Some(handle) = reports.get_value() {
            handle.clear();
        }
        let heartbeat = move || music.heartbeat();
        reports
            .set_value(set_interval_with_handle(heartbeat, playback_report::REPORT_INTERVAL).ok());
    });
    view! {
        <div class="music-bar" hidden=move || music.queue.with(|queue| queue.entries.is_empty())>
            <Deck music=music which=0/>
            <Deck music=music which=1/>
            <NowPlaying music=music/>
            <Controls music=music/>
            <Position music=music/>
            <div class="music-end">
                <Volume music=music/>
                <QueueButton music=music/>
                <CloseButton music=music/>
            </div>
            <NowPlayingView music=music/>
        </div>
    }
}

/// One of the deck's two `<audio>` elements, its events tagged with
/// `which` (only the playing one's count).
#[component]
fn Deck(music: MusicPlayback, which: usize) -> impl IntoView {
    view! {
        <audio
            node_ref=music.deck.elements[which]
            preload="none"
            on:loadedmetadata=move |_| music.loaded(which)
            on:play=move |_| music.played(which)
            on:pause=move |_| music.paused_now(which)
            on:timeupdate=move |_| music.sync(which)
            on:durationchange=move |_| music.sync(which)
            on:ended=move |_| music.ended(which)
            on:canplay=move |_| music.followed(which, FollowEvent::CanPlay)
            on:seeked=move |_| music.followed(which, FollowEvent::CanPlay)
            on:waiting=move |_| music.followed(which, FollowEvent::Waiting)
            on:playing=move |_| music.followed(which, FollowEvent::Playing)
            on:error=move |_| music.failed_now(which)
        ></audio>
    }
}

/// The current track: cover, title, artists.
#[component]
fn NowPlaying(music: MusicPlayback) -> impl IntoView {
    let entry = move || music.queue.with(|queue| queue.current_entry().cloned());
    let failed = music
        .target
        .with_value(|target| target.labels.failed.clone());
    view! {
        <div class="music-now">
            {move || entry().map(|entry| {
                let cover = entry.image.map(|src| view! { <img class="music-cover" src=src alt="" loading="lazy"/> });
                let href = format!("web/item/{}", entry.id);
                view! {
                    {cover}
                    <div class="music-titles">
                        <a class="music-title" href=href>{entry.name}</a>
                        <span class="music-artists">{entry.artists}</span>
                    </div>
                }
            })}
            <Show when=move || music.failed.get()>
                <span class="music-failed" role="alert">{failed.clone()}</span>
            </Show>
        </div>
    }
}

/// Opens (or closes) the Now Playing view.
#[component]
fn QueueButton(music: MusicPlayback) -> impl IntoView {
    let (title, icons) = music
        .target
        .with_value(|target| (target.labels.next_up.clone(), target.icons.clone()));
    view! {
        <button class="music-button" type="button" title=title
            aria-expanded=move || if music.open.get() { "true" } else { "false" }
            on:click=move |_| music.open.update(|open| *open = !*open)>
            <svg class="icon" aria-hidden="true"><use href=format!("{icons}#queue")></use></svg>
        </button>
    }
}

/// Stops the music and puts the bar away (not in a SyncPlay group, which
/// is left on its own bar).
#[component]
fn CloseButton(music: MusicPlayback) -> impl IntoView {
    let (title, icons) = music
        .target
        .with_value(|target| (target.labels.close.clone(), target.icons.clone()));
    view! {
        <button class="music-button music-close" type="button" title=title
            hidden=move || music.group.active.get()
            on:click=move |_| music.close()>
            <svg class="icon" aria-hidden="true"><use href=format!("{icons}#remove")></use></svg>
        </button>
    }
}

/// Previous, play/pause, next.
#[component]
fn Controls(music: MusicPlayback) -> impl IntoView {
    let (labels, icons) = music
        .target
        .with_value(|target| (target.labels.clone(), target.icons.clone()));
    let (play, pause) = (labels.play, labels.pause);
    let icon = move |name: &'static str| format!("{icons}#{name}");
    let toggle_icon = {
        let icon = icon.clone();
        move || icon(if music.paused.get() { "play" } else { "pause" })
    };
    view! {
        <div class="music-controls">
            <button class="music-button" type="button" title=labels.previous on:click=move |_| music.previous()>
                <svg class="icon" aria-hidden="true"><use href=icon("previous")></use></svg>
            </button>
            <button class="music-button big" type="button"
                title=move || if music.paused.get() { play.clone() } else { pause.clone() }
                on:click=move |_| music.toggle_play()>
                <svg class="icon" aria-hidden="true"><use href=toggle_icon></use></svg>
            </button>
            <button class="music-button" type="button" title=labels.next on:click=move |_| music.next()>
                <svg class="icon" aria-hidden="true"><use href=icon("next")></use></svg>
            </button>
        </div>
    }
}

/// Elapsed time, the position slider, the track's length.
#[component]
fn Position(music: MusicPlayback) -> impl IntoView {
    view! {
        <div class="music-position">
            <span class="music-time">{move || clock(music.position.get())}</span>
            <input class="music-seek" type="range" min="0" step="0.5"
                prop:max=move || music.duration.get()
                prop:value=move || music.position.get()
                on:input=move |event| music.seek_to(event_target_value(&event).parse::<f64>().unwrap_or(0.0))/>
            <span class="music-time">{move || clock(music.duration.get())}</span>
        </div>
    }
}

/// Mute and the volume slider.
#[component]
fn Volume(music: MusicPlayback) -> impl IntoView {
    let (labels, icons) = music
        .target
        .with_value(|target| (target.labels.clone(), target.icons.clone()));
    let (mute, unmute) = (labels.mute, labels.unmute);
    let slider_label = mute.clone();
    view! {
        <div class="music-volume">
            <button class="music-button" type="button"
                title=move || if music.muted.get() { unmute.clone() } else { mute.clone() }
                on:click=move |_| music.toggle_mute()>
                <svg class="icon" aria-hidden="true">
                    <use href=move || format!("{icons}#{}", if music.muted.get() { "muted" } else { "volume" })></use>
                </svg>
            </button>
            <input type="range" min="0" max="1" step="0.05" aria-label=slider_label
                prop:value=move || if music.muted.get() { 0.0 } else { music.volume.get() }
                on:input=move |event| music.set_volume(event_target_value(&event).parse::<f64>().unwrap_or(1.0))/>
        </div>
    }
}

/// `seconds` as `3:07` or `1:02:03`.
fn clock(seconds: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a clamped, finite position"
    )]
    let total = seconds.max(0.0).floor() as u64;
    let (hours, minutes, rest) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes}:{rest:02}")
    }
}
