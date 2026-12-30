//! `AssOverlay`: ASS/SSA subtitles drawn by our own renderer over the
//! video (ADR 0036). Split into a WASM chunk of its own (`ass_renderer`)
//! that loads when an ASS track first plays: `load_renderer` fetches the
//! chunk, then the script, the video's fonts and, when the server enables
//! them, its fallback fonts (`FallbackFonts`), and starts drawing on a
//! canvas laid over the picture, once per animation frame when the
//! active events or the picture change (every frame of playback while
//! one is animated). Each frame resolves the events' animation for the
//! moment, lays them out and moves events placed by their margins out of
//! each other's way (`foxden_ass::AssTrack`). Compiled on the server too
//! (islands are), where it is never called.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;

use leptos::wasm_split::SplitLoaderError;
use wasm_bindgen_futures::JsFuture;
use web_sys::CanvasRenderingContext2d;
use web_sys::Document;
use web_sys::FontFace;
use web_sys::FontFaceDescriptors;
use web_sys::FontFaceSet;
use web_sys::HtmlCanvasElement;
use web_sys::HtmlMediaElement;
use web_sys::HtmlVideoElement;
use web_sys::Response;
use web_sys::js_sys::Array;
use web_sys::js_sys::ArrayBuffer;
use web_sys::js_sys::Promise;
use web_sys::js_sys::Uint8Array;
use web_sys::wasm_bindgen::JsCast;
use web_sys::wasm_bindgen::JsValue;
use web_sys::wasm_bindgen::closure::Closure;

use foxden_ass::AssScript;
use foxden_ass::AssTrack;
use foxden_ass::FontNames;
use foxden_ass::Point;
use foxden_ass::Scale;
use foxden_ass::ShownEvent;

use crate::ass_canvas::AssCanvas;
use crate::fallback_fonts::FallbackFonts;
use crate::sparse_font;

/// How long fonts may take before the subtitles start without them
/// (ADR 0021's wait for the first frame).
const FONT_TIMEOUT_MILLISECONDS: i32 = 4000;

/// What the renderer needs.
pub struct AssSetup {
    pub video: HtmlMediaElement,
    /// The script, relative to `<base href>`.
    pub script_url: String,
    /// The video's font attachments.
    pub fonts: Vec<String>,
    /// Where the server's fallback fonts are asked for.
    pub fallback: FallbackFonts,
    /// Seconds the events are shifted by (later when positive).
    pub offset: f64,
}

/// A running renderer.
pub trait AssDisplay {
    /// Shifts the events by `seconds` more.
    fn shift(&self, seconds: f64);
    /// Stops drawing and removes the canvas.
    fn stop(self: Box<Self>);
}

/// Why the renderer could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssError(pub String);

impl From<SplitLoaderError> for AssError {
    fn from(error: SplitLoaderError) -> Self {
        Self(format!("the renderer did not load: {error:?}"))
    }
}

impl From<JsValue> for AssError {
    fn from(error: JsValue) -> Self {
        Self(format!("{error:?}"))
    }
}

/// The renderer starting.
pub type AssLoading = Pin<Box<dyn Future<Output = Result<Box<dyn AssDisplay>, AssError>>>>;

/// Loads the renderer's chunk; the future it gives starts it.
///
/// # Errors
/// The chunk cannot be loaded.
#[leptos::wasm_split::wasm_split(
    ass_renderer,
    wasm_split_path = ::leptos::wasm_split,
    fallible
)]
pub fn load_renderer(setup: AssSetup) -> Result<AssLoading, AssError> {
    Ok(Box::pin(start(setup)))
}

async fn start(setup: AssSetup) -> Result<Box<dyn AssDisplay>, AssError> {
    let error = |what: &str| AssError(what.to_owned());
    let response = fetch(&setup.script_url).await?;
    let text = JsFuture::from(response.text()?)
        .await?
        .as_string()
        .ok_or_else(|| error("the script is not text"))?;
    let fallback = setup.fallback.urls().await;
    let fonts = load_fonts(&setup.fonts, &fallback).await;
    let fallback_families = fonts.fallback_families();
    let track = AssTrack::new(&AssScript::parse(&text));
    let document = setup
        .video
        .owner_document()
        .ok_or_else(|| error("no document"))?;
    let canvas = new_canvas(&document)?;
    canvas.set_class_name("ass-layer");
    let scratch = new_canvas(&document)?;
    let parent = setup
        .video
        .parent_node()
        .ok_or_else(|| error("the video has no parent"))?;
    parent.insert_before(&canvas, setup.video.next_sibling().as_ref())?;
    let context = context_2d(&canvas)?;
    let scratch_context = context_2d(&scratch)?;
    let state = Rc::new(RefCell::new(Overlay {
        video: setup.video,
        canvas,
        drawing: AssCanvas::new(
            context,
            scratch,
            scratch_context,
            fonts.names,
            &fallback_families,
        ),
        track,
        offset: setup.offset,
        drawn: None,
        frame_request: None,
        fonts: fonts.faces,
    }));
    let display = AssOverlay {
        state: Rc::clone(&state),
        tick: Rc::new(RefCell::new(None)),
    };
    display.run();
    Ok(Box::new(display))
}

/// The renderer's state.
struct Overlay {
    video: HtmlMediaElement,
    canvas: HtmlCanvasElement,
    drawing: AssCanvas,
    track: AssTrack,
    offset: f64,
    drawn: Option<Drawn>,
    frame_request: Option<i32>,
    /// Faces added to the document, removed when the overlay stops.
    fonts: Vec<FontFace>,
}

/// How far the player's controls reach up from the frame's bottom (CSS
/// pixels): the clearance the theme gives text subtitles while they
/// show (`.subtitle-layer`).
const CONTROLS_HEIGHT: f64 = 128.0;

/// The renderer's handle: the state and the animation frame callback.
struct AssOverlay {
    state: Rc<RefCell<Overlay>>,
    tick: FrameCallback,
}

/// The animation frame callback, shared with itself to ask for the next
/// frame.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;

impl AssOverlay {
    /// Draws on every animation frame until stopped.
    fn run(&self) {
        let state = Rc::clone(&self.state);
        let tick = Rc::clone(&self.tick);
        let callback = Closure::<dyn FnMut()>::new(move || {
            state.borrow_mut().render();
            let request = tick.borrow().as_ref().and_then(|callback| {
                web_sys::window()?
                    .request_animation_frame(callback.as_ref().unchecked_ref())
                    .ok()
            });
            state.borrow_mut().frame_request = request;
        });
        let request = web_sys::window().and_then(|window| {
            window
                .request_animation_frame(callback.as_ref().unchecked_ref())
                .ok()
        });
        self.state.borrow_mut().frame_request = request;
        *self.tick.borrow_mut() = Some(callback);
    }
}

impl AssDisplay for AssOverlay {
    fn shift(&self, seconds: f64) {
        let mut state = self.state.borrow_mut();
        state.offset += seconds;
        state.drawn = None;
    }

    fn stop(self: Box<Self>) {
        let mut state = self.state.borrow_mut();
        if let (Some(window), Some(request)) = (web_sys::window(), state.frame_request.take()) {
            drop(window.cancel_animation_frame(request));
        }
        state.canvas.remove();
        if let Some(document) = state.video.owner_document() {
            for face in state.fonts.drain(..) {
                document.fonts().delete(&face);
            }
        }
        drop(state);
        // Ends the callback's cycle through `tick`.
        self.tick.borrow_mut().take();
    }
}

impl Overlay {
    /// Redraws when the active events or the picture changed, or an
    /// active event moves or fades.
    fn render(&mut self) {
        let time = self.video.current_time() - self.offset;
        let Some(geometry) = self.geometry() else {
            return;
        };
        let active = self.track.active(time);
        let controls = self.controls_show();
        let animated = self.track.is_animated(&active);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "pixel sizes in hundredths, times in ms"
        )]
        let drawn = Drawn {
            events: active,
            geometry: geometry.key.map(|value| (value * 100.0) as i64),
            moment: animated.then_some((time * 1000.0) as i64),
            controls,
        };
        if self.drawn.as_ref() == Some(&drawn) {
            return;
        }
        let context = &self.drawing.context;
        drop(context.set_transform(1.0, 0.0, 0.0, 1.0, 0.0, 0.0));
        context.clear_rect(
            0.0,
            0.0,
            f64::from(self.canvas.width()),
            f64::from(self.canvas.height()),
        );
        let scale = geometry.scale;
        let mut shown = self.track.shown(time, &scale, &mut self.drawing);
        if controls {
            // The picture's coordinates: the frame's bottom less the
            // controls, above the picture's own origin.
            let limit = geometry.frame_height - CONTROLS_HEIGHT - self.drawing.picture_origin.y;
            ShownEvent::lift_bottom(&mut shown, limit);
        }
        for shown in shown {
            self.drawing.draw(&shown.event, &shown.layout, &scale, time);
        }
        self.drawn = Some(drawn);
    }

    /// Whether the player's controls show over the picture (its frame
    /// is not `osd-idle`).
    fn controls_show(&self) -> bool {
        self.canvas
            .closest(".player-frame")
            .ok()
            .flatten()
            .is_some_and(|frame| !frame.class_list().contains("osd-idle"))
    }

    /// Sizes the canvases to the frame and works out where the picture
    /// is in it (the video letterboxed by `object-fit: contain`).
    fn geometry(&mut self) -> Option<Geometry> {
        let ratio = web_sys::window()?.device_pixel_ratio().max(1.0);
        let frame = self.canvas.get_bounding_client_rect();
        let element = self.video.get_bounding_client_rect();
        if frame.width() <= 0.0 || element.width() <= 0.0 {
            return None;
        }
        let (width, height) = self.fit_canvases(frame.width() * ratio, frame.height() * ratio);
        let (video_width, video_height) =
            self.video
                .dyn_ref::<HtmlVideoElement>()
                .map_or((0.0, 0.0), |video| {
                    (
                        f64::from(video.video_width()),
                        f64::from(video.video_height()),
                    )
                });
        let (picture_width, picture_height) = contained(
            (element.width(), element.height()),
            (video_width, video_height),
        );
        let origin = (
            element.left() - frame.left() + (element.width() - picture_width) / 2.0,
            element.top() - frame.top() + (element.height() - picture_height) / 2.0,
        );
        self.drawing.pixel_ratio = ratio;
        self.drawing.picture_origin = Point {
            x: origin.0,
            y: origin.1,
        };
        Some(Geometry {
            frame_height: frame.height(),
            scale: self
                .track
                .scale(picture_width, picture_height, video_height),
            key: [
                origin.0,
                origin.1,
                picture_width,
                picture_height,
                f64::from(width),
                f64::from(height),
            ],
        })
    }
}

impl Overlay {
    /// Sizes both canvases to `width` by `height` device pixels; their
    /// size.
    fn fit_canvases(&mut self, width: f64, height: f64) -> (u32, u32) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "canvas sizes in device pixels"
        )]
        let (width, height) = (width.round() as u32, height.round() as u32);
        if self.canvas.width() != width || self.canvas.height() != height {
            for canvas in [&self.canvas, &self.drawing.scratch] {
                canvas.set_width(width);
                canvas.set_height(height);
            }
            self.drawn = None;
        }
        (width, height)
    }
}

/// The size of a `video` sized picture in a `box` (`object-fit:
/// contain`); the box when the video's size is unknown.
fn contained(element: (f64, f64), video: (f64, f64)) -> (f64, f64) {
    if video.0 <= 0.0 || video.1 <= 0.0 {
        return element;
    }
    let fit = (element.0 / video.0).min(element.1 / video.1);
    (video.0 * fit, video.1 * fit)
}

/// What the canvas shows: the events, the geometry (hundredths of a
/// pixel) and, while something moves, the moment (ms): a paused video
/// is not redrawn.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drawn {
    events: Vec<usize>,
    geometry: [i64; 6],
    moment: Option<i64>,
    /// Whether the controls showed (bottom events lifted above them).
    controls: bool,
}

/// Where the picture is.
struct Geometry {
    /// The frame's height (CSS pixels).
    frame_height: f64,
    scale: Scale,
    key: [f64; 6],
}

fn context_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, AssError> {
    canvas
        .get_context("2d")?
        .ok_or_else(|| AssError("no 2D context".to_owned()))?
        .dyn_into()
        .map_err(|_| AssError("not a 2D context".to_owned()))
}

fn new_canvas(document: &Document) -> Result<HtmlCanvasElement, AssError> {
    document
        .create_element("canvas")?
        .dyn_into()
        .map_err(|_| AssError("not a canvas".to_owned()))
}

async fn fetch(url: &str) -> Result<Response, AssError> {
    let window = web_sys::window().ok_or_else(|| AssError("no window".to_owned()))?;
    let response: Response = JsFuture::from(window.fetch_with_str(url))
        .await?
        .dyn_into()?;
    if !response.ok() {
        return Err(AssError(format!("{url}: status {}", response.status())));
    }
    Ok(response)
}

/// The fonts added to the document.
#[derive(Default)]
struct LoadedFonts {
    faces: Vec<FontFace>,
    /// What their files say about them (the fallback fonts' included).
    names: Vec<FontNames>,
    /// The fallback fonts' names, by their place in the server's list
    /// (empty for one not loaded).
    fallback: Vec<Vec<FontNames>>,
    /// The wait is over: a font loading still is not used, and its faces
    /// leave the document again (nothing would remove them).
    closed: bool,
}

impl LoadedFonts {
    /// The fallback fonts' family names in the server's order, each
    /// once.
    fn fallback_families(&self) -> Vec<String> {
        let mut families: Vec<String> = Vec::new();
        for font in self.fallback.iter().flatten() {
            for family in &font.families {
                if !families.contains(family) {
                    families.push(family.clone());
                }
            }
        }
        families
    }
}

/// Fetches the video's fonts (`carried`) and the server's `fallback`
/// ones and adds them to the document under the names their files give;
/// gives up on what is not loaded within a few seconds (and takes out
/// of the document what of it loads later).
async fn load_fonts(carried: &[String], fallback: &[String]) -> LoadedFonts {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return LoadedFonts::default();
    };
    let added = Rc::new(RefCell::new(LoadedFonts {
        fallback: vec![Vec::new(); fallback.len()],
        ..LoadedFonts::default()
    }));
    let loads = Array::new();
    for url in carried {
        loads.push(&load_font(url.clone(), None, &added, document.fonts()));
    }
    for (place, url) in fallback.iter().enumerate() {
        loads.push(&load_font(
            url.clone(),
            Some(place),
            &added,
            document.fonts(),
        ));
    }
    let timeout = Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            drop(
                window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    &resolve,
                    FONT_TIMEOUT_MILLISECONDS,
                ),
            );
        }
    });
    let all = Promise::all(&loads);
    drop(JsFuture::from(Promise::race(&Array::of2(&all, &timeout))).await);
    std::mem::replace(
        &mut *added.borrow_mut(),
        LoadedFonts {
            closed: true,
            ..LoadedFonts::default()
        },
    )
}

/// Fetches the font at `url` and adds its faces to `fonts` and to
/// `added`, at `fallback_place` among the fallback fonts when it is one;
/// the promise resolves when done, also when the font failed (a failed
/// font does not stop the others).
fn load_font(
    url: String,
    fallback_place: Option<usize>,
    added: &Rc<RefCell<LoadedFonts>>,
    fonts: FontFaceSet,
) -> Promise {
    let added = Rc::clone(added);
    wasm_bindgen_futures::future_to_promise(async move {
        let loaded: Result<(), AssError> = async {
            let response = fetch(&url).await?;
            let buffer: ArrayBuffer = JsFuture::from(response.array_buffer()?).await?.dyn_into()?;
            let names = sparse_font::names(|offset, length| {
                let start = u32::try_from(offset).ok()?;
                let end = start.checked_add(u32::try_from(length).ok()?)?;
                (end <= buffer.byte_length())
                    .then(|| Uint8Array::new(&buffer).subarray(start, end).to_vec())
            });
            for face in faces(&names, &buffer) {
                if added.borrow().closed {
                    return Ok(());
                }
                fonts.add(&face)?;
                drop(JsFuture::from(face.load()?).await);
                if added.borrow().closed {
                    fonts.delete(&face);
                    return Ok(());
                }
                added.borrow_mut().faces.push(face);
            }
            let mut known = added.borrow_mut();
            if let Some(slot) = fallback_place.and_then(|place| known.fallback.get_mut(place)) {
                slot.clone_from(&names);
            }
            known.names.extend(names);
            Ok(())
        }
        .await;
        if let Err(error) = loaded {
            leptos::logging::warn!("font {url} not loaded: {error:?}");
        }
        Ok(JsValue::UNDEFINED)
    })
}

/// The faces of a font file whose fonts are `names`: one per family
/// name (with its weight and slant) and one per full or PostScript name,
/// all made from the one `buffer` (each face takes its own copy of the
/// bytes it is given).
fn faces(names: &[FontNames], buffer: &ArrayBuffer) -> Vec<FontFace> {
    let mut faces = Vec::new();
    for font in names {
        let descriptors = FontFaceDescriptors::new();
        descriptors.set_weight(&font.weight.to_string());
        descriptors.set_style(if font.italic { "italic" } else { "normal" });
        for family in &font.families {
            if let Ok(face) =
                FontFace::new_with_array_buffer_and_descriptors(family, buffer, &descriptors)
            {
                faces.push(face);
            }
        }
        for name in &font.full_names {
            if let Ok(face) = FontFace::new_with_array_buffer(name, buffer) {
                faces.push(face);
            }
        }
    }
    faces
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn font(families: &[&str]) -> FontNames {
        FontNames {
            families: families
                .iter()
                .map(|family| (*family).to_owned())
                .collect::<BTreeSet<String>>(),
            ..FontNames::default()
        }
    }

    #[test]
    fn fallback_families_keep_the_servers_order_once_each() {
        let loaded = LoadedFonts {
            fallback: vec![
                vec![font(&["Noto Sans JP"]), font(&["Noto Sans JP"])],
                Vec::new(),
                vec![font(&["Arial Unicode", "Noto Sans JP"])],
            ],
            ..LoadedFonts::default()
        };
        assert_eq!(
            loaded.fallback_families(),
            ["Noto Sans JP", "Arial Unicode"],
            "a font not loaded leaves no name; each family once"
        );
    }
}
