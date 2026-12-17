//! `LocalSettings`: the settings pages' fields kept in the browser, as
//! jellyfin-web keeps them in local storage. The server renders the
//! fields (`#local-settings`) with their defaults; this lazy island,
//! which has no view of its own, shows the stored values and stores each
//! change at once. A field says what it holds:
//! - `data-key`: a select's, input's or text area's value, or a
//!   checkbox's "true"/"false", under that key;
//! - `data-quality` (`Video-true`): a streaming limit, "" for "Auto"
//!   (`BrowserSettings`' keys);
//! - `data-cookie` with `data-cookie-path` besides `data-key`: also sets
//!   that cookie for the server's pages and reloads the page (the
//!   display language).
//!
//! A change to a `data-key` field is announced to the page's islands
//! (`foxden-local-setting`, its key the detail).

use leptos::prelude::*;

use crate::browser_cookie;
use crate::browser_settings;
use crate::browser_settings::QualitySlot;

/// The fields' loading and saving.
#[island(lazy)]
pub fn LocalSettings() -> impl IntoView {
    Effect::new(move |_| attach());
}

/// Shows the stored values and listens for changes.
fn attach() {
    use web_sys::wasm_bindgen::JsCast;
    use web_sys::wasm_bindgen::closure::Closure;

    let Some(form) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.get_element_by_id("local-settings"))
    else {
        return;
    };
    let Some(storage) = web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    else {
        return;
    };
    if let Ok(fields) = form.query_selector_all("[data-key], [data-quality]") {
        for index in 0..fields.length() {
            if let Some(field) = fields.item(index).and_then(|node| node.dyn_into().ok()) {
                show_stored(&storage, &field);
            }
        }
    }
    let changes = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        let field = event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok());
        if let Some(field) = field {
            store(&storage, &field);
        }
    });
    drop(form.add_event_listener_with_callback("change", changes.as_ref().unchecked_ref()));
    // The listener lasts as long as the form.
    changes.forget();
}

/// Puts the stored value into `field`.
fn show_stored(storage: &web_sys::Storage, field: &web_sys::Element) {
    use web_sys::wasm_bindgen::JsCast;

    let stored = |key: &str| storage.get_item(key).ok().flatten();
    if let Some(slot) = field
        .get_attribute("data-quality")
        .as_deref()
        .and_then(QualitySlot::from_name)
    {
        let chosen = slot.chosen(
            stored(&slot.auto_key()).as_deref(),
            stored(&slot.limit_key()).as_deref(),
        );
        let value = chosen
            .and_then(|limit| browser_settings::quality_choice(limit, slot.qualities()))
            .map(|quality| quality.to_string())
            .unwrap_or_default();
        set_value(field, &value);
        return;
    }
    let Some(key) = field.get_attribute("data-key") else {
        return;
    };
    let value = stored(&key);
    if let Some(checkbox) = field.dyn_ref::<web_sys::HtmlInputElement>()
        && checkbox.type_() == "checkbox"
    {
        checkbox.set_checked(value.as_deref() == Some("true"));
    } else if let Some(value) = value {
        set_value(field, &value);
    }
}

/// Stores `field`'s value where it says.
fn store(storage: &web_sys::Storage, field: &web_sys::Element) {
    use web_sys::wasm_bindgen::JsCast;

    if let Some(slot) = field
        .get_attribute("data-quality")
        .as_deref()
        .and_then(QualitySlot::from_name)
    {
        let value = value_of(field);
        if value.is_empty() {
            drop(storage.set_item(&slot.auto_key(), "true"));
        } else {
            drop(storage.set_item(&slot.limit_key(), &value));
            drop(storage.set_item(&slot.auto_key(), "false"));
        }
        return;
    }
    let Some(key) = field.get_attribute("data-key") else {
        return;
    };
    let value = match field.dyn_ref::<web_sys::HtmlInputElement>() {
        Some(checkbox) if checkbox.type_() == "checkbox" => checkbox.checked().to_string(),
        _ => value_of(field),
    };
    drop(storage.set_item(&key, &value));
    announce(&key);
    if let (Some(cookie), Some(path)) = (
        field.get_attribute("data-cookie"),
        field.get_attribute("data-cookie-path"),
    ) {
        set_cookie(&cookie, &value, &path);
        if let Some(window) = web_sys::window() {
            drop(window.location().reload());
        }
    }
}

/// Tells the page's islands that `key` changed (`detail`: the key), so a
/// player can take up the new value (the equalizer profile).
fn announce(key: &str) {
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&key.into());
    let event =
        web_sys::CustomEvent::new_with_event_init_dict(crate::equalizer_chain::CHANGE_EVENT, &init);
    if let (Some(window), Ok(event)) = (web_sys::window(), event) {
        drop(window.dispatch_event(&event));
    }
}

/// A select's, other input's or text area's value.
fn value_of(field: &web_sys::Element) -> String {
    use web_sys::wasm_bindgen::JsCast;

    field
        .dyn_ref::<web_sys::HtmlSelectElement>()
        .map(web_sys::HtmlSelectElement::value)
        .or_else(|| {
            field
                .dyn_ref::<web_sys::HtmlInputElement>()
                .map(web_sys::HtmlInputElement::value)
        })
        .or_else(|| {
            field
                .dyn_ref::<web_sys::HtmlTextAreaElement>()
                .map(web_sys::HtmlTextAreaElement::value)
        })
        .unwrap_or_default()
}

/// Puts `value` into a select, input or text area.
fn set_value(field: &web_sys::Element, value: &str) {
    use web_sys::wasm_bindgen::JsCast;

    if let Some(select) = field.dyn_ref::<web_sys::HtmlSelectElement>() {
        select.set_value(value);
    } else if let Some(input) = field.dyn_ref::<web_sys::HtmlInputElement>() {
        input.set_value(value);
    } else if let Some(text) = field.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        text.set_value(value);
    }
}

/// Sets cookie `name` (or clears it, for an empty value) under `path`.
fn set_cookie(name: &str, value: &str, path: &str) {
    let max_age = if value.is_empty() { 0 } else { 31_536_000 };
    browser_cookie::set(&format!(
        "{name}={value}; Path={path}; Max-Age={max_age}; SameSite=Lax"
    ));
}
