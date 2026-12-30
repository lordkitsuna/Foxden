//! `SubtitleTrack`: a subtitle stream delivered apart (WebVTT), drawn by
//! us instead of the browser so that it can be sized, moved above the
//! controls and shifted in time. The browser still fetches and parses it
//! (a hidden `<track>`); each `cuechange` puts the active cues, as the
//! browser's own safe HTML for them, into the player's subtitle layer.
//! Compiled on the server too (islands are), where it is never used.

use wasm_bindgen_futures::JsFuture;
use web_sys::Document;
use web_sys::Element;
use web_sys::HtmlMediaElement;
use web_sys::HtmlTrackElement;
use web_sys::TextTrack;
use web_sys::TextTrackMode;
use web_sys::js_sys::Promise;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::closure::Closure;

use crate::playback_info::StreamAnswer;

/// How long the first frame waits for the subtitles (ADR 0021).
const READY_TIMEOUT_MILLISECONDS: i32 = 4000;

/// A subtitle track attached to the video and drawn into a layer.
pub struct SubtitleTrack {
    element: HtmlTrackElement,
    layer: Element,
    draw: Closure<dyn FnMut()>,
    /// Seconds to shift the cues by once they have loaded.
    offset: f64,
}

impl SubtitleTrack {
    /// Adds `stream` (delivered apart) to `video`, drawn into `layer` and
    /// shifted by `offset` seconds once loaded; `None` when the stream has
    /// no address or the document refuses the element.
    pub fn attach(
        video: &HtmlMediaElement,
        layer: Element,
        stream: &StreamAnswer,
        offset: f64,
    ) -> Option<Self> {
        let url = stream.external_url()?;
        let document = video.owner_document()?;
        let element: HtmlTrackElement = document.create_element("track").ok()?.dyn_into().ok()?;
        element.set_kind("subtitles");
        element.set_src(&url);
        element.set_srclang(stream.language.as_deref().unwrap_or_default());
        element.set_label(stream.display_title.as_deref().unwrap_or_default());
        video.append_child(&element).ok()?;
        let track = element.track()?;
        // Hidden: loaded and timed by the browser, drawn by us.
        track.set_mode(TextTrackMode::Hidden);
        let draw = {
            let track = track.clone();
            let layer = layer.clone();
            Closure::<dyn FnMut()>::new(move || draw_cues(&track, &layer, &document))
        };
        drop(track.add_event_listener_with_callback("cuechange", draw.as_ref().unchecked_ref()));
        Some(Self {
            element,
            layer,
            draw,
            offset,
        })
    }

    /// Resolves when the track has loaded (or failed), or after a few
    /// seconds, whichever comes first; it does not borrow the track.
    pub fn loaded(&self) -> impl Future<Output = ()> + use<> {
        wait_for_load(self.element.clone(), Some(READY_TIMEOUT_MILLISECONDS))
    }

    /// Resolves when the track has loaded (or failed), however long it
    /// takes; it does not borrow the track.
    pub fn finished_loading(&self) -> impl Future<Output = ()> + use<> {
        wait_for_load(self.element.clone(), None)
    }

    /// Whether an offset waits for the track to load.
    pub fn has_pending_offset(&self) -> bool {
        self.offset != 0.0
    }

    /// Applies an offset asked for before the track had loaded (kept
    /// waiting while it still has not).
    pub fn apply_pending_offset(&mut self) {
        let offset = self.offset;
        self.offset = 0.0;
        self.shift(offset);
    }

    /// Shifts every cue by `seconds` (later when positive).
    pub fn shift(&mut self, seconds: f64) {
        if seconds == 0.0 {
            return;
        }
        let cues = self.element.track().and_then(|track| track.cues());
        let Some(cues) = cues.filter(|_| self.element.ready_state() >= HtmlTrackElement::LOADED)
        else {
            // Not loaded yet: `apply_pending_offset` applies it.
            self.offset += seconds;
            return;
        };
        for index in 0..cues.length() {
            if let Some(cue) = cues.get(index) {
                cue.set_start_time(cue.start_time() + seconds);
                cue.set_end_time(cue.end_time() + seconds);
            }
        }
    }

    /// Removes the track and empties the layer.
    pub fn detach(self) {
        if let Some(track) = self.element.track() {
            drop(track.remove_event_listener_with_callback(
                "cuechange",
                self.draw.as_ref().unchecked_ref(),
            ));
        }
        self.element.remove();
        self.layer.set_text_content(None);
    }
}

/// Resolves when `element` has loaded or failed, or after
/// `timeout_milliseconds` when given.
async fn wait_for_load(element: HtmlTrackElement, timeout_milliseconds: Option<i32>) {
    if element.ready_state() >= HtmlTrackElement::LOADED {
        return;
    }
    let promise = Promise::new(&mut |resolve, _reject| {
        drop(element.add_event_listener_with_callback("load", &resolve));
        drop(element.add_event_listener_with_callback("error", &resolve));
        if let (Some(window), Some(timeout)) = (web_sys::window(), timeout_milliseconds) {
            drop(window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, timeout));
        }
    });
    drop(JsFuture::from(promise).await);
}

/// Puts `track`'s active cues into `layer`, one block each.
fn draw_cues(track: &TextTrack, layer: &Element, document: &Document) {
    layer.set_text_content(None);
    let Some(cues) = track.active_cues() else {
        return;
    };
    for index in 0..cues.length() {
        let Some(cue) = cues.get(index) else {
            continue;
        };
        let Ok(block) = document.create_element("div") else {
            continue;
        };
        block.set_class_name("subtitle-cue");
        drop(block.append_child(&cue.get_cue_as_html()));
        drop(layer.append_child(&block));
    }
}
