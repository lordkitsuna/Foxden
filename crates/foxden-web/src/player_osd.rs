//! `PlayerOsd`: the player's on-screen controls (jellyfin-web's video
//! OSD, our own look): a back button and the title on top; a seek bar
//! with what is buffered and the chapters, elapsed and remaining time,
//! and a bubble with the time, chapter and trickplay thumbnail under the
//! pointer;
//! play/pause, ten seconds back and on, volume, the subtitle, audio,
//! speed and quality menus, the sleep timer (episodes with a next one; ADR 0038),
//! audio only (not in the desktop apps; P37.2), picture-in-picture
//! (where the browser offers it) and fullscreen below.

use leptos::prelude::*;

use crate::browser_settings;
use crate::browser_settings::VIDEO_QUALITIES;
use crate::native_player::NativePlayer;
use crate::player::ChapterMark;
use crate::player::Menu;
use crate::player::Player;
use crate::player::StreamChoice;
use crate::player_keys::SPEEDS;
use crate::sleep_timer;
use crate::subtitles::OFFSET_STEP;
use crate::subtitles::SubtitleSize;
use crate::trickplay;
use crate::trickplay::TrickplaySheet;

/// The controls of `player`.
#[component]
pub fn PlayerOsd(player: Player) -> impl IntoView {
    let (labels, title, has_next) = player.target.with_value(|target| {
        (
            target.labels.clone(),
            target.title.clone(),
            target.next.is_some(),
        )
    });
    // Known in the browser only: the button appears once hydrated.
    let picture_in_picture = RwSignal::new(false);
    Effect::new(move || picture_in_picture.set(player.picture_in_picture_available()));
    let pip_label = labels.picture_in_picture.clone();
    // Not with a desktop app's mpv (known in the browser only).
    let sound_alone = RwSignal::new(false);
    Effect::new(move || sound_alone.set(!NativePlayer::is_present()));
    let audio_only_label = labels.audio_only.clone();
    let sleep = has_next.then(|| {
        view! {
            <span class="osd-sleep" class:osd-active=move || player.sleep.remaining.get().is_some()>
                <MenuButton player=player menu=Menu::Sleep title=labels.sleep_timer.clone() icon="sleep"/>
            </span>
        }
    });
    view! {
       <div class="osd" class:osd-hidden=move || !player.controls.get() on:click=|event| event.stop_propagation()>
           <div class="osd-top">
               <button class="osd-button" type="button" data-player-back="" title=labels.back.clone() on:click=move |_| player.set_theatre(false)>
                   <OsdIcon player=player name="back"/>
               </button>
               <span class="osd-title">{title}</span>
           </div>
           <div class="osd-bottom">
               <SeekBar player=player/>
               <div class="osd-row">
                   <PlayButtons player=player/>
                   <VolumeControl player=player/>
                   <span class="osd-spacer"></span>
                   <MenuButton player=player menu=Menu::Subtitles title=labels.subtitles.clone() icon="subtitles"/>
                   <MenuButton player=player menu=Menu::Audio title=labels.audio.clone() icon="audio"/>
                   <MenuButton player=player menu=Menu::Speed title=labels.speed.clone() icon="speed"/>
                   <MenuButton player=player menu=Menu::Quality title=labels.quality.clone() icon="quality"/>
                   {sleep}
                   {move || sound_alone.get().then(|| view! {
                       <button class="osd-button" type="button" data-audio-only=""
                           class:osd-active=move || player.audio_only.get()
                           aria-pressed=move || if player.audio_only.get() { "true" } else { "false" }
                           title=audio_only_label.clone()
                           on:click=move |_| player.set_audio_only(!player.audio_only.get_untracked())>
                           <OsdIcon player=player name="headphones"/>
                       </button>
                   })}
                   {move || picture_in_picture.get().then(|| view! {
                       <button class="osd-button" type="button" title=pip_label.clone() on:click=move |_| player.toggle_picture_in_picture()>
                           <OsdIcon player=player name="picture-in-picture"/>
                       </button>
                   })}
                   <button class="osd-button osd-fullscreen" type="button" title=labels.fullscreen.clone() on:click=move |_| player.toggle_fullscreen()>
                       <OsdIcon player=player name="fullscreen"/>
                   </button>
               </div>
           </div>
           <MenuList player=player off=labels.off auto=labels.auto/>
       </div>
    }
}

/// Play/pause, ten seconds back and ten on.
#[component]
fn PlayButtons(player: Player) -> impl IntoView {
    let labels = player.target.with_value(|target| target.labels.clone());
    let (play, pause) = (labels.play.clone(), labels.pause.clone());
    let title = move || {
        if player.paused.get() {
            play.clone()
        } else {
            pause.clone()
        }
    };
    view! {
        <button class="osd-button big" type="button" title=title on:click=move |_| player.toggle_play()>
            <OsdIcon player=player name=move || if player.paused.get() { "play" } else { "pause" }/>
        </button>
        <button class="osd-button" type="button" title=labels.rewind on:click=move |_| player.skip(false)>
            <OsdIcon player=player name="replay"/>
        </button>
        <button class="osd-button" type="button" title=labels.fast_forward on:click=move |_| player.skip(true)>
            <OsdIcon player=player name="forward"/>
        </button>
    }
}

/// Mute and the volume slider.
#[component]
fn VolumeControl(player: Player) -> impl IntoView {
    let (mute, unmute) = player
        .target
        .with_value(|target| (target.labels.mute.clone(), target.labels.unmute.clone()));
    let slider_label = mute.clone();
    let title = move || {
        if player.muted.get() {
            unmute.clone()
        } else {
            mute.clone()
        }
    };
    view! {
        <div class="osd-volume">
            <button class="osd-button" type="button" title=title on:click=move |_| player.toggle_mute()>
                <OsdIcon player=player name=move || if player.muted.get() { "muted" } else { "volume" }/>
            </button>
            <input type="range" min="0" max="1" step="0.05" aria-label=slider_label
                prop:value=move || if player.muted.get() { 0.0 } else { player.volume.get() }
                on:input=move |event| player.set_volume(event_target_value(&event).parse::<f64>().unwrap_or(1.0))/>
        </div>
    }
}

/// A sprite icon (the sprite's address comes with the page).
#[component]
fn OsdIcon(player: Player, #[prop(into)] name: Signal<&'static str>) -> impl IntoView {
    let sprite = player.target.with_value(|target| target.icons.clone());
    view! {
        <svg class="icon" aria-hidden="true"><use href=move || format!("{sprite}#{}", name.get())></use></svg>
    }
}

/// The seek bar: buffered ranges and chapter marks under a range input,
/// elapsed time before it and remaining time after it; above the pointer
/// a bubble with the moment's time, chapter and trickplay thumbnail.
#[component]
fn SeekBar(player: Player) -> impl IntoView {
    let chapters = player.target.with_value(|target| target.chapters.clone());
    let percent = move |seconds: f64| {
        let duration = player.duration.get().max(0.001);
        (seconds / duration * 100.0).clamp(0.0, 100.0)
    };
    // The moment under the pointer, while it is over the bar.
    let hover = RwSignal::new(None::<f64>);
    let track = NodeRef::<leptos::html::Div>::new();
    let pointed = move |event: leptos::ev::PointerEvent| {
        let Some(track) = track.get_untracked() else {
            return;
        };
        let rect = track.get_bounding_client_rect();
        let fraction =
            ((f64::from(event.client_x()) - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
        hover.set(Some(fraction * player.duration.get_untracked()));
    };
    let chapter_marks = chapters.clone();
    view! {
        <div class="seek">
            <span class="osd-time">{move || clock(player.position.get())}</span>
            <div class="seek-track" node_ref=track on:pointermove=pointed on:pointerleave=move |_| hover.set(None)>
                <SeekBubble player=player hover=hover chapters=chapters/>
                <div class="seek-rail">
                    {move || player.buffered.get().into_iter().map(|range| {
                        let (start, end) = (percent(range.start), percent(range.end));
                        view! { <span class="seek-buffered" style=format!("left:{start:.3}%;width:{:.3}%", end - start)></span> }
                    }).collect_view()}
                    <span class="seek-played" style=move || format!("width:{:.3}%", percent(player.position.get()))></span>
                    {chapter_marks.into_iter().filter(|chapter| chapter.start_seconds > 0.5).map(|chapter| {
                        let start = chapter.start_seconds;
                        view! { <span class="seek-chapter" title=chapter.name style=move || format!("left:{:.3}%", percent(start))></span> }
                    }).collect_view()}
                </div>
                <input class="seek-input" type="range" min="0" step="0.1"
                    prop:max=move || player.duration.get()
                    prop:value=move || player.position.get()
                    on:input=move |event| player.seek_to(event_target_value(&event).parse::<f64>().unwrap_or(0.0))/>
            </div>
            <span class="osd-time">{move || format!("-{}", clock((player.duration.get() - player.position.get()).max(0.0)))}</span>
        </div>
    }
}

/// The bubble over the seek bar while the pointer is over it (`hover`,
/// the moment under it): the thumbnail of that moment (the trickplay
/// sheet about a fifth of the display wide, as jellyfin-web picks), its
/// chapter's name and the time. Built once: a pointer move changes its
/// place, text and thumbnail tile, never its elements.
#[component]
fn SeekBubble(
    player: Player,
    hover: RwSignal<Option<f64>>,
    chapters: Vec<ChapterMark>,
) -> impl IntoView {
    let (sheets, item_id, source_id, api_key) = player.target.with_value(|target| {
        (
            target.trickplay.clone(),
            target.item_id.clone(),
            target.media_source_id.clone(),
            target.api_key.clone(),
        )
    });
    let shown = Memo::new(move |_| hover.with(Option::is_some));
    // Chosen as the bubble appears (for the window's width then), kept
    // while it moves.
    let sheet = Memo::new(move |previous: Option<&Option<TrickplaySheet>>| {
        if shown.get() {
            trickplay::choose(&sheets, thumbnail_width())
        } else {
            previous.copied().flatten()
        }
    });
    let chapter = Memo::new(move |_| {
        let seconds = hover.get()?;
        chapters
            .iter()
            .take_while(|chapter| chapter.start_seconds <= seconds)
            .last()
            .map(|chapter| chapter.name.clone())
            .filter(|name| !name.is_empty())
    });
    // Half the bubble's width, to keep it over the bar at either end.
    let half = move || sheet.get().map_or(40, |sheet| sheet.width / 2 + 8);
    let place = move || {
        let Some(seconds) = hover.get() else {
            return String::new();
        };
        let duration = player.duration.get().max(0.001);
        let left = (seconds / duration * 100.0).clamp(0.0, 100.0);
        let half = half();
        format!("left:clamp({half}px, {left:.3}%, calc(100% - {half}px))")
    };
    let thumbnail = move || {
        let sheet = sheet.get()?;
        let (item_id, source_id, api_key) = (item_id.clone(), source_id.clone(), api_key.clone());
        let tile = move || {
            let Some(seconds) = hover.get() else {
                return String::new();
            };
            let spot = sheet.spot(seconds);
            let src = format!(
                "Videos/{item_id}/Trickplay/{}/{}.jpg?ApiKey={api_key}&MediaSourceId={source_id}",
                sheet.width, spot.image
            );
            format!(
                "width:{}px;height:{}px;background-image:url('{src}');background-position:-{}px -{}px",
                sheet.width, sheet.height, spot.x, spot.y
            )
        };
        Some(view! { <div class="seek-thumb" style=tile></div> })
    };
    view! {
        <div class="seek-bubble" hidden=move || !shown.get() style=place>
            {thumbnail}
            {move || chapter.get().map(|name| view! { <span class="seek-bubble-chapter">{name}</span> })}
            <span class="seek-bubble-time">{move || hover.get().map(clock).unwrap_or_default()}</span>
        </div>
    }
}

/// The widest trickplay sheet the bubble shows: a fifth of the display,
/// in device pixels.
fn thumbnail_width() -> f64 {
    web_sys::window().map_or(0.0, |window| {
        let width = window
            .inner_width()
            .ok()
            .and_then(|width| width.as_f64())
            .unwrap_or(0.0);
        width * window.device_pixel_ratio() * 0.2
    })
}

/// The sleep timer's choices: off, after this episode, after 2 to 5.
fn sleep_entries(player: Player, off: String) -> Vec<MenuEntry> {
    let (after_this, after) = player.target.with_value(|target| {
        (
            target.labels.sleep_after_this.clone(),
            target.labels.sleep_after.clone(),
        )
    });
    let current = player.sleep.remaining.get();
    let mut entries = vec![MenuEntry {
        label: off,
        checked: current.is_none(),
        choose: Box::new(move || player.sleep.set(None)),
    }];
    for episodes in sleep_timer::CHOICES {
        let label = if episodes == 1 {
            after_this.clone()
        } else {
            after.replace("{0}", &episodes.to_string())
        };
        entries.push(MenuEntry {
            label,
            checked: current == Some(episodes),
            choose: Box::new(move || player.sleep.set(Some(episodes))),
        });
    }
    entries
}

/// The quality menu: "Auto" and jellyfin-web's bitrates; the one the
/// stream was asked with is checked.
fn quality_entries(player: Player, auto: String) -> Vec<MenuEntry> {
    let current = player.limit.get();
    let checked =
        current.and_then(|limit| browser_settings::quality_choice(limit, &VIDEO_QUALITIES));
    let mut entries = vec![MenuEntry {
        label: auto,
        checked: current.is_none(),
        choose: Box::new(move || player.choose_quality(None)),
    }];
    for quality in VIDEO_QUALITIES {
        entries.push(MenuEntry {
            label: browser_settings::quality_name(quality),
            checked: checked == Some(quality),
            choose: Box::new(move || player.choose_quality(Some(quality))),
        });
    }
    // Stats for nerds, where people look for how it streams.
    entries.push(MenuEntry {
        label: player
            .target
            .with_value(|target| target.labels.stats.playback_info.clone()),
        checked: player.stats.get(),
        choose: Box::new(move || {
            player.stats.update(|shown| *shown = !*shown);
            player.menu.set(None);
        }),
    });
    entries
}

/// A button opening (or closing) `menu`.
#[component]
fn MenuButton(player: Player, menu: Menu, title: String, icon: &'static str) -> impl IntoView {
    view! {
        <button class="osd-button" type="button" title=title
            aria-expanded=move || if player.menu.get() == Some(menu) { "true" } else { "false" }
            on:click=move |_| player.menu.update(|open| *open = if *open == Some(menu) { None } else { Some(menu) })>
            <OsdIcon player=player name=icon/>
        </button>
    }
}

/// One entry of the open menu.
struct MenuEntry {
    label: String,
    checked: bool,
    choose: Box<dyn Fn() + Send + Sync>,
}

/// The open menu's entries: the source's subtitle streams (and off), its
/// audio streams, or the speeds.
#[component]
fn MenuList(player: Player, off: String, auto: String) -> impl IntoView {
    let off = StoredValue::new(off);
    let auto = StoredValue::new(auto);
    let entries = move || -> Vec<MenuEntry> {
        let Some(menu) = player.menu.get() else {
            return Vec::new();
        };
        if menu == Menu::Sleep {
            return sleep_entries(player, off.get_value());
        }
        if menu == Menu::Quality {
            return quality_entries(player, auto.get_value());
        }
        if menu == Menu::Speed {
            let current = player.speed.get();
            return SPEEDS
                .iter()
                .map(|speed| MenuEntry {
                    label: format!("{speed}×"),
                    checked: (current - speed).abs() < 0.01,
                    choose: Box::new(move || player.set_speed(*speed)),
                })
                .collect();
        }
        let Some(plan) = player.plan.get() else {
            return Vec::new();
        };
        let (kind, selected) = match menu {
            Menu::Audio => ("Audio", plan.audio_stream_index),
            _ => ("Subtitle", plan.subtitle_stream_index),
        };
        let mut entries = Vec::new();
        if menu == Menu::Subtitles {
            entries.push(MenuEntry {
                label: off.get_value(),
                checked: selected.is_none(),
                choose: Box::new(move || {
                    player.change_streams(StreamChoice {
                        audio: None,
                        subtitle: Some(-1),
                    })
                }),
            });
        }
        for stream in plan.streams.iter().filter(|stream| stream.r#type == kind) {
            let index = stream.index;
            let choice = if menu == Menu::Audio {
                StreamChoice {
                    audio: Some(index),
                    subtitle: None,
                }
            } else {
                StreamChoice {
                    audio: None,
                    subtitle: Some(index),
                }
            };
            entries.push(MenuEntry {
                label: stream
                    .display_title
                    .clone()
                    .or_else(|| stream.language.clone())
                    .unwrap_or_else(|| format!("#{index}")),
                checked: selected == Some(index),
                choose: Box::new(move || player.change_streams(choice)),
            });
        }
        entries
    };
    view! {
        <Show when=move || player.menu.get().is_some()>
            <div class="osd-menu" role="menu">
                {move || entries().into_iter().map(|entry| {
                    let checked = if entry.checked { "true" } else { "false" };
                    let choose = entry.choose;
                    view! {
                        <button class="osd-menu-item" type="button" role="menuitemradio" aria-checked=checked on:click=move |_| choose()>
                            {entry.label}
                        </button>
                    }
                }).collect_view()}
                <Show when=move || player.menu.get() == Some(Menu::Subtitles) && shows_text_subtitles(player)>
                    <SubtitleTools player=player/>
                </Show>
            </div>
        </Show>
    }
}

/// Whether the plan's subtitles are drawn by us (delivered apart).
fn shows_text_subtitles(player: Player) -> bool {
    player.plan.with(|plan| {
        plan.as_ref()
            .is_some_and(|plan| plan.external_subtitle().is_some())
    })
}

/// The subtitle menu's text size and offset.
#[component]
fn SubtitleTools(player: Player) -> impl IntoView {
    let labels = player.target.with_value(|target| target.labels.clone());
    let subtitles = player.subtitles;
    let mut sizes = Vec::new();
    let named = SubtitleSize::ALL.into_iter().zip(labels.sizes);
    for (size, label) in named {
        let pressed = move || {
            if subtitles.size.get() == size {
                "true"
            } else {
                "false"
            }
        };
        sizes.push(view! {
            <button class="osd-chip" type="button" aria-pressed=pressed on:click=move |_| subtitles.set_size(size)>{label}</button>
        });
    }
    view! {
        <div class="osd-menu-tools">
            <span class="osd-menu-label">{labels.text_size}</span>
            <div class="osd-chips">{sizes}</div>
            <span class="osd-menu-label">{labels.subtitle_offset}</span>
            <div class="osd-chips">
                <button class="osd-chip" type="button" aria-label=format!("-{OFFSET_STEP} s") on:click=move |_| subtitles.shift(-OFFSET_STEP)>"−"</button>
                <span class="osd-offset">{move || offset_text(subtitles.offset.get())}</span>
                <button class="osd-chip" type="button" aria-label=format!("+{OFFSET_STEP} s") on:click=move |_| subtitles.shift(OFFSET_STEP)>"+"</button>
            </div>
        </div>
    }
}

/// An offset as `+0.5 s`, or `0 s`.
fn offset_text(seconds: f64) -> String {
    if seconds.abs() < 0.05 {
        "0 s".to_owned()
    } else {
        format!("{seconds:+.1} s")
    }
}

/// `seconds` as `1:02:03` or `2:03`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_read_like_players() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(125.7), "2:05");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn offsets_carry_their_sign() {
        assert_eq!(offset_text(0.0), "0 s");
        assert_eq!(offset_text(0.5), "+0.5 s");
        assert_eq!(offset_text(-1.5), "-1.5 s");
    }
}
