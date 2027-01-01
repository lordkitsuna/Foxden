//! `VideoPlayer`: the player island (ADR 0034). Until started it shows
//! the item's backdrop and a play button and loads nothing; started
//! (resuming, or from the beginning), it fills the window with our
//! controls (`PlayerOsd`) and plays what `PlaybackInfo` offers
//! (`Player`), reporting as jellyfin-web does (`PlaybackSession`).
//! Escape returns it to the page; leaving the page stops it (ADR 0033).

use leptos::ev;
use leptos::prelude::*;
use web_sys::HtmlMediaElement;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::closure::Closure;

use crate::episode_search_run;
use crate::equalizer_chain;
use crate::media_session;
use crate::media_session::MediaSession;
use crate::playback_report;
use crate::playback_report::PlaybackEvent;
use crate::player;
use crate::player::EpisodeSearch;
use crate::player::PlaybackTarget;
use crate::player::Player;
use crate::player::PlayerState;
use crate::player::StartAt;
use crate::player_osd::PlayerOsd;
use crate::player_stats::PlayerStats;
use crate::remote_command::RemoteCommand;

/// The player.
#[island(lazy)]
pub fn VideoPlayer(target: PlaybackTarget) -> impl IntoView {
    let player = Player::new(target);
    let leave = window_event_listener(ev::pagehide, move |_| {
        player.stop_native();
        player
            .target
            .with_value(|target| player.session.stop(target));
    });
    // navigation.js leaves the page for another: the video stops where it
    // is, reported as stopped (its resume point), and goes with the page;
    // so does its HLS loader.
    let leave_page = window_event_listener_untyped("foxden-leave", move |_| player.leave());
    let keys = window_event_listener(ev::keydown, move |event| player.key(&event));
    // navigation.js is about to swap the page: mpv, which no page shows,
    // stops.
    let navigate = window_event_listener_untyped("foxden-navigate", move |_| player.stop_native());
    // Another client's command, which navigation.js gives the playing
    // video (P23.7a).
    let remote = window_event_listener_untyped("foxden-remote-video", move |event| {
        if let Some(command) = RemoteCommand::from_event(&event) {
            player.remote(command);
        }
    });
    // The equalizer profile chosen on the settings page (P23.8p).
    let equalizer = window_event_listener_untyped(equalizer_chain::CHANGE_EVENT, move |event| {
        if player.is_equalizer_change(&event) {
            player.load_equalizer();
        }
    });
    let reports = StoredValue::new(None::<IntervalHandle>);
    // The system's media controls, and the Android app's notification
    // and foreground service, which keep playback going off the screen
    // (P37.2).
    let controls = StoredValue::new_local(None::<MediaSession>);
    // The page leaving the screen and coming back (P37.3); on the
    // document, where `visibilitychange` fires.
    let visibility = StoredValue::new_local(None::<Closure<dyn FnMut()>>);
    on_cleanup(move || {
        if let Some(Some(listener)) = visibility.try_update_value(Option::take)
            && let Some(document) = web_sys::window().and_then(|window| window.document())
        {
            drop(document.remove_event_listener_with_callback(
                "visibilitychange",
                listener.as_ref().unchecked_ref(),
            ));
        }
        if controls.try_update_value(Option::take).flatten().is_some() {
            media_session::clear();
        }
        if let Some(Some(handle)) = reports.try_get_value() {
            handle.clear();
        }
        equalizer.remove();
        if player.group.is_active() {
            player.group.end();
        }
        leave.remove();
        keys.remove();
        navigate.remove();
        leave_page.remove();
        remote.remove();
    });
    // In the browser only: the viewer's subtitle size, the tab's sleep
    // timer, and playback when the page was opened to play (the next
    // episode).
    Effect::new(move |_| {
        controls.set_value(Some(MediaSession::install(move |action| {
            player.media_action(action);
        })));
        let listener = Closure::<dyn FnMut()>::new(move || {
            if player::page_visible() {
                player.page_shown();
            } else {
                player.page_hidden();
            }
        });
        if let Some(document) = web_sys::window().and_then(|window| window.document()) {
            drop(document.add_event_listener_with_callback(
                "visibilitychange",
                listener.as_ref().unchecked_ref(),
            ));
        }
        visibility.set_value(Some(listener));
        player.subtitles.restore_settings();
        player.sleep.restore();
        player.load_equalizer();
        player.autoplay();
    });
    // In the browser only: progress reports on the clock, paused too
    // (jellyfin-web's progress timer), for as long as a playback lasts.
    Effect::new(move |_| {
        if let Some(handle) = reports.get_value() {
            handle.clear();
        }
        let heartbeat = move || {
            let paused = player.paused.get_untracked();
            player
                .target
                .with_value(|target| player.session.heartbeat(target, paused));
        };
        let handle = set_interval_with_handle(heartbeat, playback_report::REPORT_INTERVAL).ok();
        reports.set_value(handle);
    });
    let labels = player.target.with_value(|target| target.labels.clone());
    let ready = move || player.state.get() == PlayerState::Ready;
    let message = move || match player.state.get() {
        PlayerState::NoStream => Some(labels.no_stream.clone()),
        PlayerState::Failed => Some(labels.failed.clone()),
        _ => None,
    };
    view! {
       <div class="player-frame" node_ref=player.frame
           class:audio-only=move || player.audio_only.get()
           class:osd-idle=move || ready() && !player.controls.get()
           on:pointermove=move |_| player.poke()
       >
           <PlayerVideo player=player/>
           <div class="subtitle-layer" node_ref=player.subtitles.layer
               style=move || player.subtitles.layer_style()></div>
           <StartButtons player=player/>
           <Show when=ready>
               <PlayerOsd player=player/>
               <SkipButton player=player/>
               <UpNextCard player=player/>
               <AudioOnlyCard player=player/>
               <PlayerStats player=player/>
           </Show>
           {move || message().map(|text| {
               let (back, sprite) = player
                   .target
                   .with_value(|target| (target.labels.back.clone(), target.icons.clone()));
               view! {
                   <button class="osd-button player-leave" type="button" data-player-back="" title=back
                       on:click=move |_| player.set_theatre(false)>
                       <svg class="icon" aria-hidden="true"><use href=format!("{sprite}#back")></use></svg>
                   </button>
                   <p class="player-message" role="alert">{text}</p>
               }
           })}
       </div>
    }
}

/// The video element: its events report to the server and keep the
/// controls in step.
#[component]
fn PlayerVideo(player: Player) -> impl IntoView {
    let (item_id, poster) = player
        .target
        .with_value(|target| (target.item_id.clone(), target.poster.clone()));
    let report = move |event| {
        player
            .target
            .with_value(|target| player.session.report(target, event));
    };
    view! {
        <video
            class="player"
            node_ref=player.video
            data-href=format!("web/item/{item_id}")
            poster=poster
            preload="none"
            playsinline=true
            on:loadedmetadata=move |_| player.loaded()
            on:play=move |_| {
                media_session::set_playing(true);
                leptos::task::spawn_local(player.route_audio());
                player.target.with_value(|target| player.session.played(target));
                player.sync();
                player.poke();
            }
            on:pause=move |_| {
                media_session::set_playing(false);
                report(PlaybackEvent::Progress { paused: true });
                player.sync();
                player.controls.set(true);
            }
            on:timeupdate=move |_| {
                player.target.with_value(|target| player.session.tick(target));
                player.sync();
                media_session::set_position(player.position.get_untracked(), player.duration.get_untracked());
                player.watch();
                with_element(player, |element| player.group.keep_in_step(element));
            }
            on:progress=move |_| player.sync()
            on:volumechange=move |_| player.sync()
            on:ratechange=move |_| player.sync()
            on:durationchange=move |_| player.sync()
            on:ended=move |_| player.ended()
            on:error=move |_| with_element(player, |element| {
                if let Some(error) = element.error() {
                    player.media_failed(error.code());
                }
            })
            on:canplay=move |_| with_element(player, |element| player.group.can_play(element))
            on:seeked=move |_| with_element(player, |element| player.group.can_play(element))
            on:waiting=move |_| with_element(player, |element| player.group.waiting(element))
            on:playing=move |_| with_element(player, |element| player.group.playing(element))
            on:click=move |_| if player.state.get_untracked() == PlayerState::Ready { player.toggle_play() }
        ></video>
    }
}

/// `act` on the player's media element, if it is there.
fn with_element(player: Player, act: impl FnOnce(&HtmlMediaElement)) {
    if let Some(element) = player.video.get_untracked() {
        let element: HtmlMediaElement = element.into();
        act(&element);
    }
}

/// The big play button (resume) and the hidden "from the beginning" one
/// the page's buttons press, until playback starts.
#[component]
fn StartButtons(player: Player) -> impl IntoView {
    let label = player
        .target
        .with_value(|target| target.labels.play.clone());
    let waiting = move || matches!(player.state.get(), PlayerState::Idle | PlayerState::Loading);
    view! {
        <Show when=waiting>
            <button
                class="player-start"
                type="button"
                data-start=""
                aria-label=label.clone()
                aria-busy=move || if player.state.get() == PlayerState::Loading { "true" } else { "false" }
                on:click=move |_| player.start(StartAt::Resume)
            >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M8 5.5v13a1 1 0 0 0 1.53.85l10.4-6.5a1 1 0 0 0 0-1.7L9.53 4.65A1 1 0 0 0 8 5.5z" fill="currentColor"></path>
                </svg>
            </button>
            <button type="button" hidden=true data-start-over="" on:click=move |_| player.start(StartAt::Beginning)></button>
        </Show>
    }
}

/// Back on the screen after the page left it while a video played
/// (P37.3): the sound alone played on; the video again, or not.
#[component]
fn AudioOnlyCard(player: Player) -> impl IntoView {
    let labels = player.target.with_value(|target| target.labels.clone());
    view! {
        <Show when=move || player.away.asking.get()>
            <aside class="up-next audio-only-card" role="status" on:click=|event| event.stop_propagation()>
                <div class="up-next-text">
                    <p class="up-next-title">{labels.audio_only_playing.clone()}</p>
                    <div class="up-next-actions">
                        <button class="button" type="button" data-back-to-video=""
                            on:click=move |_| player.set_audio_only(false)>{labels.back_to_video.clone()}</button>
                        <button class="button secondary" type="button" data-keep-listening=""
                            on:click=move |_| player.away.settle()>{labels.keep_listening.clone()}</button>
                    </div>
                </div>
            </aside>
        </Show>
    }
}

/// "Skip Intro" while playback is in a segment the viewer is asked about.
#[component]
fn SkipButton(player: Player) -> impl IntoView {
    let label = move || {
        let index = player.skipper.offered.get()?;
        player.target.with_value(|target| {
            target
                .segments
                .get(index)
                .map(|segment| segment.label.clone())
        })
    };
    view! {
        {move || label().map(|label| view! {
            <button class="skip-button" type="button" on:click=move |event| {
                event.stop_propagation();
                player.skip_offered();
            }>{label}</button>
        })}
    }
}

/// "Search for it" on the "Up next" card (ADR 0081): asks Denkeeper to
/// search for the missing episodes `episode_ids`, then says how the
/// search ended. Following it stops when the player leaves its page.
#[component]
fn SearchButton(player: Player, search: EpisodeSearch, episode_ids: Vec<i64>) -> impl IntoView {
    let said = RwSignal::new(None::<String>);
    let start = search.start.clone();
    let search = StoredValue::new(search);
    let episode_ids = StoredValue::new(episode_ids);
    let run = move |_| {
        if said.get_untracked().is_some() {
            return;
        }
        let searching = search.with_value(|search| search.searching.clone());
        said.set(Some(searching));
        let api = player.target.with_value(|target| target.api.clone());
        let search = search.get_value();
        let episode_ids = episode_ids.get_value();
        leptos::task::spawn_local(async move {
            let left = move || player.has_left();
            if let Some(ended) = episode_search_run::run(&api, &episode_ids, &search, left).await {
                said.set(Some(ended));
            }
        });
    };
    view! {
        <button class="button secondary up-next-search-button" type="button" disabled=move || said.get().is_some() on:click=run>{start}</button>
        <p class="up-next-search" role="status">{move || said.get()}</p>
    }
}

/// "Search for it" once Denkeeper says episodes in the gap are missing
/// and the viewer may search (ADR 0081).
#[component]
fn SearchOffer(player: Player, search: Option<EpisodeSearch>) -> impl IntoView {
    move || {
        let episode_ids = player.gap_search_ids();
        let search = search.clone().filter(|_| !episode_ids.is_empty())?;
        Some(view! { <SearchButton player search episode_ids/> })
    }
}

/// The next episode, with a countdown to its start when it plays by
/// itself, else only asking. What seems to be missing before it, and
/// the search for it, follow Denkeeper's answer when it comes.
#[component]
fn UpNextCard(player: Player) -> impl IntoView {
    let (next, labels, autoplay) = player.target.with_value(|target| {
        (
            target.next.clone(),
            target.labels.clone(),
            target.preferences.autoplay_next,
        )
    });
    let next = next?;
    let (next_in, seconds, asking) = (labels.next_in, labels.seconds, labels.next_episode);
    let countdown = move || {
        if !autoplay || player.gap_warning().is_some() {
            return asking.clone();
        }
        let left = seconds.replace("{0}", &player.up_next.remaining.get().to_string());
        next_in.replace("{0}", &left)
    };
    let image = next
        .image
        .map(|src| view! { <img class="up-next-image" src=src alt="" loading="lazy"/> });
    Some(view! {
        <Show when=move || player.up_next.shown.get()>
            <aside class="up-next" on:click=|event| event.stop_propagation()>
                {image.clone()}
                <div class="up-next-text">
                    <p class="up-next-countdown">{countdown.clone()}</p>
                    {move || player.gap_warning().map(|missing| view! { <p class="up-next-missing" role="alert">{missing}</p> })}
                    <SearchOffer player search=next.search.clone()/>
                    <p class="up-next-title">{next.title.clone()}</p>
                    <div class="up-next-actions">
                        <button class="button" type="button" on:click=move |_| player.play_next()>{labels.start_now.clone()}</button>
                        <button class="button secondary" type="button" on:click=move |_| player.up_next.dismiss()>{labels.hide.clone()}</button>
                    </div>
                </div>
            </aside>
        </Show>
    })
}
