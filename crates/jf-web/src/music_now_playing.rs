//! `NowPlayingView`: the music player opened over the page (P15.10b),
//! above the bar, which stays as its controls: the large cover, the
//! track, its artists and album, shuffle and repeat, and beside them the
//! queue (what comes next: drag
//! to reorder, click to play, remove) and the history.

use leptos::html::Ol;
use leptos::prelude::*;
use web_sys::DragEvent;
use web_sys::Element;
use web_sys::Event;
use web_sys::wasm_bindgen::JsCast;

use crate::music_lyrics;
use crate::music_lyrics::LyricsPanel;
use crate::music_playback::MusicPlayback;
use crate::music_queue::QueueEntry;
use crate::music_queue::Repeat;

/// The most tracks "Add to playlist" takes (a selection's limit).
const SAVE_LIMIT: usize = 1000;

/// The view, shown while `music.open`.
#[component]
pub fn NowPlayingView(music: MusicPlayback) -> impl IntoView {
    let labels = music.target.with_value(|target| target.labels.clone());
    let current = move || music.queue.with(|queue| queue.current_entry().cloned());
    let region = labels.next_up.clone();
    let lyrics = music_lyrics::track_lyrics(music);
    let lyrics_pressed = RwSignal::new(false);
    let has_lyrics = move || lyrics.with(Option::is_some);
    let showing_lyrics = Signal::derive(move || lyrics_pressed.get() && has_lyrics());
    let lyrics_label = labels.lyrics.clone();
    let save_label = labels.add_to_playlist.clone();
    // The queue's tracks into a playlist (`playlist_add_page`), as
    // jellyfin-web's "Save" button opens its playlist editor.
    let save_href = move || {
        music.queue.with(|queue| {
            let ids: Vec<String> = queue
                .entries
                .iter()
                .take(SAVE_LIMIT)
                .map(|entry| format!("id={}", entry.id))
                .collect();
            format!("web/add/playlist?{}", ids.join("&"))
        })
    };
    let queue_empty = move || music.queue.with(|queue| queue.entries.is_empty());
    view! {
        <section class="now-playing" hidden=move || !music.open.get() aria-label=region>
            <button class="music-button np-close" type="button" title=labels.close on:click=move |_| music.open.set(false)>
                <SpriteIcon music=music name="collapse"/>
            </button>
            <div class="np-main">
                {move || current().map(|entry| {
                    let cover = entry.image.map(|src| view! { <img class="np-cover" src=src alt=""/> });
                    view! {
                        {cover}
                        <h2 class="np-title">{entry.name}</h2>
                        <p class="np-artists">{entry.artists}</p>
                        <p class="np-album">{entry.album}</p>
                    }
                })}
                <div class="np-actions">
                    <PlayModes music=music/>
                    <button class="np-chip" type="button" hidden=move || !has_lyrics()
                        aria-pressed=move || if lyrics_pressed.get() { "true" } else { "false" }
                        on:click=move |_| lyrics_pressed.update(|pressed| *pressed = !*pressed)>
                        {lyrics_label}
                    </button>
                    <a class="np-chip" href=save_href hidden=queue_empty>{save_label}</a>
                </div>
            </div>
            <LyricsPanel music=music lyrics=lyrics shown=showing_lyrics/>
            <div class="np-side" hidden=move || showing_lyrics.get()>
                <h3>{labels.next_up}</h3>
                <QueueList music=music/>
                <h3>{labels.history}</h3>
                <HistoryList music=music/>
            </div>
        </section>
    }
}

/// An icon of the sprite.
#[component]
fn SpriteIcon(music: MusicPlayback, name: &'static str) -> impl IntoView {
    let href = music
        .target
        .with_value(|target| format!("{}#{name}", target.icons));
    view! { <svg class="icon" aria-hidden="true"><use href=href></use></svg> }
}

/// Shuffle and repeat.
#[component]
fn PlayModes(music: MusicPlayback) -> impl IntoView {
    let labels = music.target.with_value(|target| target.labels.clone());
    let icons = music.target.with_value(|target| target.icons.clone());
    let shuffled = move || music.queue.with(|queue| queue.unshuffled.is_some());
    let repeat = move || music.queue.with(|queue| queue.repeat);
    let repeat_title = move || match repeat() {
        Repeat::Off => labels.repeat.clone(),
        Repeat::All => labels.repeat_all.clone(),
        Repeat::One => labels.repeat_one.clone(),
    };
    let repeat_icon = move || {
        let name = if repeat() == Repeat::One {
            "repeat-one"
        } else {
            "repeat"
        };
        format!("{icons}#{name}")
    };
    view! {
        <div class="np-modes">
            <button class="music-button" type="button" title=labels.shuffle
                aria-pressed=move || if shuffled() { "true" } else { "false" }
                on:click=move |_| music.toggle_shuffle()>
                <SpriteIcon music=music name="shuffle"/>
            </button>
            <CrossfadeButton music=music/>
            <button class="music-button" type="button" title=repeat_title
                aria-pressed=move || if repeat() == Repeat::Off { "false" } else { "true" }
                on:click=move |_| music.cycle_repeat()>
                <svg class="icon" aria-hidden="true"><use href=repeat_icon></use></svg>
            </button>
        </div>
    }
}

/// The crossfade length: off, 3 s, 6 s.
#[component]
fn CrossfadeButton(music: MusicPlayback) -> impl IntoView {
    let (name, off) = music
        .target
        .with_value(|target| (target.labels.crossfade.clone(), target.labels.off.clone()));
    let seconds = move || music.deck.crossfade.get();
    let value = move || match seconds() {
        0 => off.clone(),
        seconds => format!("{seconds} s"),
    };
    let pressed = move || if seconds() > 0 { "true" } else { "false" };
    view! {
        <button class="np-chip" type="button" aria-pressed=pressed
            on:click=move |_| music.deck.cycle_crossfade()>
            {name}": "{value}
        </button>
    }
}

/// What follows the current track: drag to reorder, click to play,
/// remove. The rows are plain DOM written when the queue changes, with
/// one listener per event on the list (it keeps the WASM small).
#[component]
fn QueueList(music: MusicPlayback) -> impl IntoView {
    let list = NodeRef::<Ol>::new();
    let (remove, icons) = music
        .target
        .with_value(|target| (escape(&target.labels.remove), target.icons.clone()));
    Effect::new(move |_| {
        let html = music.queue.with(|queue| {
            let mut html = String::new();
            for (index, entry) in queue.entries.iter().enumerate().skip(queue.current + 1) {
                html.push_str(&format!(
                    "<li class=\"np-row\" draggable=\"true\" data-index=\"{index}\">\
                     <button class=\"np-entry\" type=\"button\" data-action=\"jump\">{}</button>\
                     <button class=\"music-button small\" type=\"button\" data-action=\"remove\" title=\"{remove}\">\
                     <svg class=\"icon\" aria-hidden=\"true\"><use href=\"{icons}#remove\"></use></svg></button></li>",
                    entry_text(entry)
                ));
            }
            html
        });
        if let Some(list) = list.get() {
            list.set_inner_html(&html);
        }
    });
    // The entry being dragged, by queue index.
    let dragged = StoredValue::new(None::<usize>);
    view! {
        <ol class="np-list" node_ref=list
            on:click=move |event| {
                let Some((index, row)) = row_at(&event) else { return };
                let action = event_element(&event)
                    .and_then(|element| element.closest("[data-action]").ok().flatten())
                    .filter(|button| row.contains(Some(button)))
                    .and_then(|button| button.get_attribute("data-action"));
                match action.as_deref() {
                    Some("jump") => music.jump(index),
                    Some("remove") => music.remove(index),
                    _ => {}
                }
            }
            on:dragstart=move |event: DragEvent| dragged.set_value(row_at(&event).map(|(index, _)| index))
            on:dragover=|event: DragEvent| event.prevent_default()
            on:drop=move |event: DragEvent| {
                event.prevent_default();
                if let (Some(from), Some((to, _))) = (dragged.get_value(), row_at(&event)) {
                    music.move_entry(from, to);
                }
                dragged.set_value(None);
            }
        ></ol>
    }
}

/// What played, the latest first; each opens its page.
#[component]
fn HistoryList(music: MusicPlayback) -> impl IntoView {
    let list = NodeRef::<Ol>::new();
    Effect::new(move |_| {
        let html = music.queue.with(|queue| {
            let mut html = String::new();
            for entry in &queue.history {
                html.push_str(&format!(
                    "<li class=\"np-row\"><a class=\"np-entry\" href=\"web/item/{}\">{}</a></li>",
                    escape(&entry.id),
                    entry_text(entry)
                ));
            }
            html
        });
        if let Some(list) = list.get() {
            list.set_inner_html(&html);
        }
    });
    // A link opens its page: the view gives way.
    view! { <ol class="np-list history" node_ref=list on:click=move |_| music.open.set(false)></ol> }
}

/// An entry's title and artists, as HTML.
fn entry_text(entry: &QueueEntry) -> String {
    format!(
        "<span class=\"np-entry-title\">{}</span><span class=\"np-entry-artists\">{}</span>",
        escape(&entry.name),
        escape(&entry.artists)
    )
}

/// The element an event happened on.
pub fn event_element(event: &Event) -> Option<Element> {
    event.target()?.dyn_into::<Element>().ok()
}

/// The queue row an event happened in, with its queue index.
fn row_at(event: &Event) -> Option<(usize, Element)> {
    let row = event_element(event)?.closest("[data-index]").ok()??;
    let index = row.get_attribute("data-index")?.parse::<usize>().ok()?;
    Some((index, row))
}

/// `text` safe inside HTML text and attribute values.
pub fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_for_html() {
        assert_eq!(
            escape(r#"<b>"Tom" & 'Jerry'</b>"#),
            "&lt;b&gt;&quot;Tom&quot; &amp; &#39;Jerry&#39;&lt;/b&gt;"
        );
    }
}
