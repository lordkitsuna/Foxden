//! `VideoPlayer`: the player island (ADR 0034). Until started it shows
//! the item's backdrop and a play button and loads nothing; started
//! (resuming, or from the beginning), it fills the window with our
//! controls (`PlayerOsd`) and plays what `PlaybackInfo` offers
//! (`Player`), reporting as jellyfin-web does (`PlaybackSession`).
//! Escape returns it to the page; leaving the page docks it (ADR 0033).

use leptos::ev;
use leptos::prelude::*;

use crate::playback_session::PlaybackEvent;
use crate::player::PlaybackTarget;
use crate::player::Player;
use crate::player::PlayerState;
use crate::player::StartAt;
use crate::player_osd::PlayerOsd;

/// The player.
#[island]
pub fn VideoPlayer(target: PlaybackTarget) -> impl IntoView {
    let player = Player::new(target);
    let leave = window_event_listener(ev::pagehide, move |_| {
        player
            .target
            .with_value(|target| player.session.stop(target));
    });
    let keys = window_event_listener(ev::keydown, move |event| player.key(&event));
    on_cleanup(move || {
        leave.remove();
        keys.remove();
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
           class:osd-idle=move || ready() && !player.controls.get()
           on:pointermove=move |_| player.poke()
       >
           <PlayerVideo player=player/>
           <StartButtons player=player/>
           <Show when=ready>
               <PlayerOsd player=player/>
           </Show>
           {move || message().map(|text| view! { <p class="player-message" role="alert">{text}</p> })}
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
                player.target.with_value(|target| player.session.played(target));
                player.sync();
                player.poke();
            }
            on:pause=move |_| {
                report(PlaybackEvent::Progress { paused: true });
                player.sync();
                player.controls.set(true);
            }
            on:timeupdate=move |_| {
                player.target.with_value(|target| player.session.tick(target));
                player.sync();
            }
            on:progress=move |_| player.sync()
            on:volumechange=move |_| player.sync()
            on:ratechange=move |_| player.sync()
            on:durationchange=move |_| player.sync()
            on:ended=move |_| player.target.with_value(|target| player.session.stop(target))
            on:click=move |_| if player.state.get_untracked() == PlayerState::Ready { player.toggle_play() }
        >
            {move || subtitle_track(player)}
        </video>
    }
}

/// The selected subtitle stream as a text track, when it is delivered
/// apart (WebVTT; P15.9d holds the first frame for it and styles it).
fn subtitle_track(player: Player) -> Option<impl IntoView> {
    let plan = player.plan.get()?;
    let stream = plan.external_subtitle()?;
    let url = stream.external_url()?;
    let language = stream.language.clone().unwrap_or_default();
    let label = stream.display_title.clone().unwrap_or_default();
    Some(view! { <track kind="subtitles" src=url srclang=language label=label default=true/> })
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
