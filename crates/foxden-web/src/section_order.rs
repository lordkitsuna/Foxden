//! `SectionOrder`: reorders the home screen settings' lists (the
//! sections and the libraries, `.section-order`) by dragging a row's
//! handle or with its arrow buttons; the form posts the rows' order as it
//! stands. A lazy island
//! with no view of its own, so the settings page alone loads its code.

use leptos::prelude::*;

/// The list's reordering.
#[island(lazy)]
pub fn SectionOrder() -> impl IntoView {
    Effect::new(move |_| attach());
}

/// Listens on each list.
fn attach() {
    use web_sys::wasm_bindgen::JsCast;

    let Some(lists) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.query_selector_all(".section-order").ok())
    else {
        return;
    };
    for index in 0..lists.length() {
        if let Some(list) = lists.item(index).and_then(|node| node.dyn_into().ok()) {
            attach_to(list);
        }
    }
}

/// Listens on `list` for arrow clicks and handle drags. The listeners
/// take the list from their event: one holding it would keep it, and
/// its page, for as long as the tab is open (islands outlive their page).
fn attach_to(list: web_sys::Element) {
    use web_sys::wasm_bindgen::JsCast;
    use web_sys::wasm_bindgen::closure::Closure;

    let clicks = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(|event: web_sys::MouseEvent| {
        if let Some(list) = listening(&event) {
            move_by_button(&list, &event);
        }
    });
    let drags = Closure::<dyn FnMut(web_sys::PointerEvent)>::new(|event: web_sys::PointerEvent| {
        if let Some(list) = listening(&event) {
            drag(&list, &event);
        }
    });
    drop(list.add_event_listener_with_callback("click", clicks.as_ref().unchecked_ref()));
    for kind in ["pointerdown", "pointermove", "pointerup", "pointercancel"] {
        drop(list.add_event_listener_with_callback(kind, drags.as_ref().unchecked_ref()));
    }
    // The listeners last as long as the list.
    clicks.forget();
    drags.forget();
}

/// The list listening for `event`.
fn listening(event: &web_sys::Event) -> Option<web_sys::Element> {
    use web_sys::wasm_bindgen::JsCast;

    event.current_target()?.dyn_into().ok()
}

/// The row `event` happened in, and the element it happened on.
fn row_of(event: &web_sys::Event) -> Option<(web_sys::Element, web_sys::Element)> {
    use web_sys::wasm_bindgen::JsCast;

    let target: web_sys::Element = event.target()?.dyn_into().ok()?;
    let row = target.closest(".section-choice").ok()??;
    Some((row, target))
}

/// An arrow button moves its row one place.
fn move_by_button(list: &web_sys::Element, event: &web_sys::MouseEvent) {
    use web_sys::wasm_bindgen::JsCast;

    let Some((row, target)) = row_of(event) else {
        return;
    };
    let Ok(Some(button)) = target.closest("[data-move]") else {
        return;
    };
    let moved = if button.get_attribute("data-move").as_deref() == Some("up") {
        row.previous_element_sibling()
            .map(|previous| list.insert_before(&row, Some(&previous)))
    } else {
        row.next_element_sibling()
            .map(|next| list.insert_before(&next, Some(&row)))
    };
    if moved.is_some()
        && let Some(button) = button.dyn_ref::<web_sys::HtmlElement>()
    {
        drop(button.focus());
    }
}

/// A drag on a row's handle moves the row where the pointer is.
fn drag(list: &web_sys::Element, event: &web_sys::PointerEvent) {
    match event.type_().as_str() {
        "pointerdown" => {
            let Some((row, target)) = row_of(event) else {
                return;
            };
            if !target.class_list().contains("drag-handle") {
                return;
            }
            event.prevent_default();
            drop(target.set_pointer_capture(event.pointer_id()));
            drop(row.class_list().add_1("dragging"));
        }
        "pointermove" => {
            let Ok(Some(row)) = list.query_selector(".dragging") else {
                return;
            };
            let y = f64::from(event.client_y());
            let rows = list.children();
            for index in 0..rows.length() {
                let Some(other) = rows.item(index) else {
                    continue;
                };
                let bounds = other.get_bounding_client_rect();
                let middle = bounds.top() + bounds.height() / 2.0;
                if other != row && y < middle {
                    drop(list.insert_before(&row, Some(&other)));
                    return;
                }
            }
            drop(list.append_child(&row));
        }
        _ => {
            if let Ok(Some(row)) = list.query_selector(".dragging") {
                drop(row.class_list().remove_1("dragging"));
            }
        }
    }
}
