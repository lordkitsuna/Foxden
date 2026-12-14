//! `LyricsPanel`: the playing track's lyrics in the Now Playing view
//! (P22e), in place of the queue while the Lyrics chip is pressed.
//! Synced lyrics follow the track: the playing line is marked and kept
//! in the middle, and a click on a line seeks there. Plain lyrics are
//! text.
//!
//! The lyrics are asked for (`GET Audio/{id}/Lyrics`) while the view is
//! open, once per track, unless the track's `HasLyrics` said it has
//! none; the chip shows only for a track that has some.
//! Lines are plain DOM written when the lyrics change, with one click
//! listener on the panel (as the queue's rows).

use leptos::html::Div;
use leptos::prelude::*;
use serde::Deserialize;

use crate::music_now_playing;
use crate::music_playback::MusicPlayback;

/// Ticks (100 ns) in a second.
const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// `LyricDto`, the part shown.
#[derive(Debug, Deserialize)]
struct LyricsAnswer {
    #[serde(rename = "Lyrics", default)]
    lyrics: Vec<LineAnswer>,
}

#[derive(Debug, Deserialize)]
struct LineAnswer {
    #[serde(rename = "Text", default)]
    text: String,
    /// In ticks.
    #[serde(rename = "Start", default)]
    start: Option<i64>,
}

/// One line of lyrics.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricsLine {
    pub text: String,
    /// Where it starts, in seconds (synced lyrics).
    pub start: Option<f64>,
}

/// A track's lyrics.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackLyrics {
    /// The track's id.
    pub item_id: String,
    pub lines: Vec<LyricsLine>,
}

impl TrackLyrics {
    fn from_answer(item_id: String, answer: LyricsAnswer) -> Self {
        let mut lines = Vec::with_capacity(answer.lyrics.len());
        for line in answer.lyrics {
            #[expect(clippy::cast_precision_loss, reason = "a track's ticks fit")]
            let start = line.start.map(|ticks| ticks as f64 / TICKS_PER_SECOND);
            lines.push(LyricsLine {
                text: line.text,
                start,
            });
        }
        Self { item_id, lines }
    }

    /// Synced, as jellyfin-web tells: the first line has a start.
    #[must_use]
    pub fn is_synced(&self) -> bool {
        self.lines.first().is_some_and(|line| line.start.is_some())
    }

    /// The line playing at `seconds`: the last one started (none before
    /// the first, or for plain lyrics). The server sorts synced lines.
    #[must_use]
    pub fn line_at(&self, seconds: f64) -> Option<usize> {
        if !self.is_synced() {
            return None;
        }
        self.lines
            .partition_point(|line| line.start.is_some_and(|start| start <= seconds))
            .checked_sub(1)
    }

    /// The lines as HTML: buttons carrying their start when synced.
    fn to_html(&self) -> String {
        let mut html = String::new();
        for (index, line) in self.lines.iter().enumerate() {
            let text = music_now_playing::escape(&line.text);
            match line.start {
                Some(start) => html.push_str(&format!(
                    "<button class=\"np-lyric\" type=\"button\" data-line=\"{index}\" data-start=\"{start}\">{text}</button>"
                )),
                None => html.push_str(&format!("<p class=\"np-lyric\">{text}</p>")),
            }
        }
        html
    }
}

/// The current track's lyrics, asked for while the view is open; `None`
/// when it has none (or until they come).
pub fn track_lyrics(music: MusicPlayback) -> RwSignal<Option<TrackLyrics>> {
    let lyrics = RwSignal::new(None::<TrackLyrics>);
    // The track last asked about.
    let asked = StoredValue::new(None::<String>);
    Effect::new(move |_| {
        if !music.open.get() {
            return;
        }
        let current = music.queue.with(|queue| {
            queue
                .current_entry()
                .map(|entry| (entry.id.clone(), entry.has_lyrics))
        });
        let current_id = current.as_ref().map(|(id, _)| id.clone());
        if asked.with_value(|asked| *asked == current_id) {
            return;
        }
        asked.set_value(current_id);
        lyrics.set(None);
        // Known to have none: not asked (unknown in older queues).
        let Some((item_id, None | Some(true))) = current else {
            return;
        };
        let api = music.target.with_value(|target| target.api.clone());
        leptos::task::spawn_local(async move {
            let path = format!("Audio/{item_id}/Lyrics");
            let Ok(answer) = api.get_json::<LyricsAnswer>(&path).await else {
                return;
            };
            // Another track may be playing by now.
            if asked.with_value(|asked| asked.as_deref() != Some(item_id.as_str())) {
                return;
            }
            let found = TrackLyrics::from_answer(item_id, answer);
            if !found.lines.is_empty() {
                lyrics.set(Some(found));
            }
        });
    });
    lyrics
}

/// The lyrics, shown while `shown`.
#[component]
pub fn LyricsPanel(
    music: MusicPlayback,
    lyrics: RwSignal<Option<TrackLyrics>>,
    shown: Signal<bool>,
) -> impl IntoView {
    let panel = NodeRef::<Div>::new();
    let label = music
        .target
        .with_value(|target| target.labels.lyrics.clone());
    let playing = Memo::new(move |_| {
        let seconds = music.position.get();
        lyrics.with(|lyrics| lyrics.as_ref().and_then(|lyrics| lyrics.line_at(seconds)))
    });
    // The track whose lines the panel holds.
    let written = StoredValue::new(None::<String>);
    // The lines written when the lyrics change; the playing line marked
    // and brought to the middle, again when the panel shows.
    Effect::new(move |_| {
        let line = playing.get();
        let visible = shown.get();
        let Some(panel) = panel.get() else { return };
        lyrics.with(|lyrics| {
            let item_id = lyrics.as_ref().map(|lyrics| lyrics.item_id.clone());
            if written.with_value(|written| *written != item_id) {
                let html = lyrics.as_ref().map(TrackLyrics::to_html);
                panel.set_inner_html(&html.unwrap_or_default());
                panel.set_scroll_top(0);
                written.set_value(item_id);
            }
        });
        if let Ok(Some(old)) = panel.query_selector("[aria-current]") {
            drop(old.remove_attribute("aria-current"));
        }
        if let Some(index) = line
            && let Ok(Some(row)) = panel.query_selector(&format!("[data-line=\"{index}\"]"))
        {
            drop(row.set_attribute("aria-current", "true"));
            if visible {
                center(&panel, &row);
            }
        }
    });
    let synced = move || lyrics.with(|lyrics| lyrics.as_ref().is_some_and(TrackLyrics::is_synced));
    view! {
        <div class="np-lyrics" class:plain=move || !synced() node_ref=panel aria-label=label
            hidden=move || !shown.get()
            on:click=move |event| {
                let start = music_now_playing::event_element(&event)
                    .and_then(|element| element.closest("[data-start]").ok().flatten())
                    .and_then(|line| line.get_attribute("data-start"))
                    .and_then(|start| start.parse::<f64>().ok());
                if let Some(start) = start {
                    music.seek_to(start);
                }
            }
        ></div>
    }
}

/// Scrolls `panel` so that `row` is in its middle.
fn center(panel: &web_sys::Element, row: &web_sys::Element) {
    let panel_box = panel.get_bounding_client_rect();
    let row_box = row.get_bounding_client_rect();
    let offset = row_box.top() - panel_box.top() + f64::from(panel.scroll_top());
    let target = offset - (f64::from(panel.client_height()) - row_box.height()) / 2.0;
    #[expect(clippy::cast_possible_truncation, reason = "pixels")]
    panel.set_scroll_top(target.max(0.0) as i32);
}

#[cfg(test)]
mod tests {
    use super::LyricsLine;
    use super::TrackLyrics;

    fn lyrics(starts: &[Option<f64>]) -> TrackLyrics {
        let lines = starts
            .iter()
            .map(|start| LyricsLine {
                text: "a <b>".to_owned(),
                start: *start,
            })
            .collect();
        TrackLyrics {
            item_id: "1".to_owned(),
            lines,
        }
    }

    #[test]
    fn the_playing_line_is_the_last_started() {
        let synced = lyrics(&[Some(1.0), Some(2.5), Some(4.0)]);
        assert_eq!(synced.line_at(0.5), None, "before the first");
        assert_eq!(synced.line_at(1.0), Some(0));
        assert_eq!(synced.line_at(3.0), Some(1));
        assert_eq!(synced.line_at(99.0), Some(2));
        assert_eq!(lyrics(&[None, None]).line_at(3.0), None, "plain");
    }

    #[test]
    fn lines_are_escaped_and_synced_ones_seek() {
        assert_eq!(
            lyrics(&[Some(1.5)]).to_html(),
            "<button class=\"np-lyric\" type=\"button\" data-line=\"0\" data-start=\"1.5\">a &lt;b&gt;</button>"
        );
        assert_eq!(
            lyrics(&[None]).to_html(),
            "<p class=\"np-lyric\">a &lt;b&gt;</p>"
        );
    }
}
