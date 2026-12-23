//! `MultiSelect`: selecting several cards to mark them played or not, as
//! jellyfin-web's `multiSelect`: a long press on a card (550 ms, mouse or
//! touch, moving less than 5 px) starts the selection with that card, as
//! does the "Select" button; then a click (or Enter) on a card selects or
//! deselects it, and the bar shows the count, "Select all", the marks and
//! a close button. The marks are the bar's form (`SelectionBar`), posted
//! with the selected cards' ids. A lazy island with no view of its own,
//! working on the cards of the `[data-multi-select]` container it is in.

use std::time::Duration;

use leptos::prelude::*;

/// How long a press lasts before it selects (jellyfin-web's).
const PRESS: Duration = Duration::from_millis(550);
/// How far a press may move and still select, in CSS pixels.
const PRESS_SLACK: i32 = 5;

/// A press in progress, or one that just started the selection.
#[derive(Default)]
struct Press {
    timer: Option<TimeoutHandle>,
    x: i32,
    y: i32,
    /// The press selected: the click that ends it must not open the card.
    fired: bool,
}

/// The selection's elements.
#[derive(Clone)]
struct Parts {
    container: web_sys::Element,
    bar: web_sys::HtmlElement,
    count: web_sys::Element,
}

/// The selection.
#[island(lazy)]
pub fn MultiSelect() -> impl IntoView {
    let press = StoredValue::new_local(Press::default());
    Effect::new(move |_| attach(press));
}

/// Finds the container and listens on it and its bar. The listeners
/// find the elements from their event rather than holding them: islands
/// outlive their page (navigation.js), and a listener holding its
/// container would keep the whole grid of every library page visited.
fn attach(press: StoredValue<Press, LocalStorage>) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(parts) = document
        .query_selector("[data-multi-select]")
        .ok()
        .flatten()
        .and_then(|container| parts_of(&container))
    else {
        return;
    };
    listen_for_presses(&parts, press);
    listen_for_clicks(&parts, press);
    listen_on_bar(&parts);
    listen_for_escape(&document);
}

/// The selection's elements around `element` (the container or an
/// element inside it).
fn parts_of(element: &web_sys::Element) -> Option<Parts> {
    use web_sys::wasm_bindgen::JsCast;

    let container = element.closest("[data-multi-select]").ok().flatten()?;
    let bar = container
        .query_selector(".selection-bar")
        .ok()
        .flatten()?
        .dyn_into::<web_sys::HtmlElement>()
        .ok()?;
    let count = container
        .query_selector(".selection-count")
        .ok()
        .flatten()?;
    Some(Parts {
        container,
        bar,
        count,
    })
}

/// The selection's elements around the element listening for `event`.
fn parts_from(event: &web_sys::Event) -> Option<Parts> {
    use web_sys::wasm_bindgen::JsCast;

    let element = event
        .current_target()?
        .dyn_into::<web_sys::Element>()
        .ok()?;
    parts_of(&element)
}

/// Long presses on cards start the selection.
fn listen_for_presses(parts: &Parts, press: StoredValue<Press, LocalStorage>) {
    let down = move |event: web_sys::Event| {
        if let Some(parts) = parts_from(&event) {
            press_started(&parts, press, &event);
        }
    };
    let moved = move |event: web_sys::Event| {
        use web_sys::wasm_bindgen::JsCast;

        let Some(event) = event.dyn_ref::<web_sys::PointerEvent>() else {
            return;
        };
        let far = press.with_value(|press| {
            press.timer.is_some()
                && ((event.client_x() - press.x).abs() >= PRESS_SLACK
                    || (event.client_y() - press.y).abs() >= PRESS_SLACK)
        });
        if far {
            cancel(press);
        }
    };
    let ended = move |_: web_sys::Event| cancel(press);
    // A long touch would open the browser's link menu.
    let menu = move |event: web_sys::Event| {
        if press.with_value(|press| press.fired || press.timer.is_some()) {
            event.prevent_default();
        }
    };
    add_listener(&parts.container, "pointerdown", down, false);
    add_listener(&parts.container, "pointermove", moved, false);
    for kind in ["pointerup", "pointercancel", "pointerleave"] {
        add_listener(&parts.container, kind, ended, false);
    }
    add_listener(&parts.container, "contextmenu", menu, false);
}

/// A press on a card starts the timer that selects it.
fn press_started(parts: &Parts, press: StoredValue<Press, LocalStorage>, event: &web_sys::Event) {
    use web_sys::wasm_bindgen::JsCast;

    cancel(press);
    press.update_value(|press| press.fired = false);
    let Some(event) = event.dyn_ref::<web_sys::PointerEvent>() else {
        return;
    };
    if event.button() != 0 || is_selecting(parts) {
        return;
    }
    let Some(card) = card_of(event) else {
        return;
    };
    let parts = parts.clone();
    let fire = move || {
        press.update_value(|press| {
            press.timer = None;
            press.fired = true;
        });
        start(&parts, Some(&card));
    };
    let timer = set_timeout_with_handle(fire, PRESS).ok();
    press.set_value(Press {
        timer,
        x: event.client_x(),
        y: event.client_y(),
        fired: false,
    });
}

/// While selecting, a click on a card selects it instead of opening it
/// (seen before the page script's link handling).
fn listen_for_clicks(parts: &Parts, press: StoredValue<Press, LocalStorage>) {
    let click = move |event: web_sys::Event| {
        let Some(parts) = parts_from(&event) else {
            return;
        };
        let fired = press.with_value(|press| press.fired);
        if fired {
            press.update_value(|press| press.fired = false);
            event.prevent_default();
            event.stop_propagation();
            return;
        }
        if !is_selecting(&parts) {
            return;
        }
        if let Some(card) = card_of(&event) {
            event.prevent_default();
            event.stop_propagation();
            toggle(&parts, &card);
        }
    };
    add_listener(&parts.container, "click", click, true);
}

/// Escape leaves the selection. One listener on the document serves
/// every page shown in it: it looks for the selecting container.
fn listen_for_escape(document: &web_sys::Document) {
    thread_local! {
        static LISTENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if LISTENING.with(|listening| listening.replace(true)) {
        return;
    }
    let keys = |event: web_sys::Event| {
        use web_sys::wasm_bindgen::JsCast;

        let escape = event
            .dyn_ref::<web_sys::KeyboardEvent>()
            .is_some_and(|event| event.key() == "Escape");
        if !escape {
            return;
        }
        let selecting = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| {
                document
                    .query_selector("[data-multi-select].selecting")
                    .ok()
                    .flatten()
            })
            .and_then(|container| parts_of(&container));
        if let Some(parts) = selecting {
            stop(&parts);
        }
    };
    add_listener(document, "keydown", keys, false);
}

/// The bar's buttons, and the ids sent with its form.
fn listen_on_bar(parts: &Parts) {
    use web_sys::wasm_bindgen::JsCast;

    let buttons = move |event: web_sys::Event| {
        let Some(parts) = parts_from(&event) else {
            return;
        };
        let Some(button) = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
            .and_then(|target| target.closest("button").ok().flatten())
        else {
            return;
        };
        if button.has_attribute("data-select-start") {
            start(&parts, None);
        } else if button.has_attribute("data-select-close") {
            stop(&parts);
        } else if button.has_attribute("data-select-all") {
            for card in cards(&parts.container) {
                drop(card.class_list().add_1("selected"));
            }
            show_count(&parts);
        }
    };
    add_listener(&parts.container, "click", buttons, false);
    let submit = move |event: web_sys::Event| {
        let Some(parts) = parts_from(&event) else {
            return;
        };
        let Ok(form) = parts.bar.clone().dyn_into::<web_sys::HtmlFormElement>() else {
            return;
        };
        let selected = selected(&parts.container);
        if selected.is_empty() {
            event.prevent_default();
            return;
        }
        let Some(document) = form.owner_document() else {
            return;
        };
        for id in selected {
            if let Ok(input) = document.create_element("input") {
                drop(input.set_attribute("type", "hidden"));
                drop(input.set_attribute("name", "id"));
                drop(input.set_attribute("value", &id));
                drop(form.append_child(&input));
            }
        }
    };
    add_listener(&parts.bar, "submit", submit, false);
}

/// Enters selection, with `card` selected.
fn start(parts: &Parts, card: Option<&web_sys::Element>) {
    drop(parts.container.class_list().add_1("selecting"));
    parts.bar.set_hidden(false);
    if let Some(card) = card {
        drop(card.class_list().add_1("selected"));
    }
    show_count(parts);
}

/// Leaves selection, deselecting every card.
fn stop(parts: &Parts) {
    drop(parts.container.class_list().remove_1("selecting"));
    parts.bar.set_hidden(true);
    for card in cards(&parts.container) {
        drop(card.class_list().remove_1("selected"));
    }
}

/// Selects or deselects `card`.
fn toggle(parts: &Parts, card: &web_sys::Element) {
    drop(card.class_list().toggle("selected"));
    show_count(parts);
}

fn show_count(parts: &Parts) {
    parts
        .count
        .set_text_content(Some(&selected(&parts.container).len().to_string()));
}

fn is_selecting(parts: &Parts) -> bool {
    parts.container.class_list().contains("selecting")
}

/// The ids of the selected cards.
fn selected(container: &web_sys::Element) -> Vec<String> {
    cards(container)
        .into_iter()
        .filter(|card| card.class_list().contains("selected"))
        .filter_map(|card| card.get_attribute("data-id"))
        .collect()
}

/// The container's cards.
fn cards(container: &web_sys::Element) -> Vec<web_sys::Element> {
    use web_sys::wasm_bindgen::JsCast;

    let Ok(list) = container.query_selector_all(".card[data-id]") else {
        return Vec::new();
    };
    (0..list.length())
        .filter_map(|index| list.item(index))
        .filter_map(|node| node.dyn_into::<web_sys::Element>().ok())
        .collect()
}

/// The card an event happened in.
fn card_of(event: &web_sys::Event) -> Option<web_sys::Element> {
    use web_sys::wasm_bindgen::JsCast;

    let target: web_sys::Element = event.target()?.dyn_into().ok()?;
    target.closest(".card[data-id]").ok()?
}

/// Stops a press's timer.
fn cancel(press: StoredValue<Press, LocalStorage>) {
    let timer = press.try_update_value(|press| press.timer.take()).flatten();
    if let Some(timer) = timer {
        timer.clear();
    }
}

/// Listens for `kind` on `target` for as long as it lives.
fn add_listener(
    target: &web_sys::EventTarget,
    kind: &str,
    listener: impl FnMut(web_sys::Event) + 'static,
    capture: bool,
) {
    use web_sys::wasm_bindgen::JsCast;
    use web_sys::wasm_bindgen::closure::Closure;

    let closure = Closure::<dyn FnMut(web_sys::Event)>::new(listener);
    drop(target.add_event_listener_with_callback_and_bool(
        kind,
        closure.as_ref().unchecked_ref(),
        capture,
    ));
    closure.forget();
}
