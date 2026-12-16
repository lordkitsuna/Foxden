//! `PosterGrid`: an island holding a grid of server-rendered cards and a
//! slider that resizes them (the prototype's check that hydration works;
//! the cards themselves ship no WASM).

use leptos::prelude::*;

/// The narrowest and widest card, in CSS pixels.
const MIN_WIDTH: u32 = 110;
const MAX_WIDTH: u32 = 260;

/// The cards in `children`, `initial_width` wide until the slider (named
/// `label`) moves.
#[island]
pub fn PosterGrid(initial_width: u32, label: String, children: Children) -> impl IntoView {
    let width = RwSignal::new(initial_width.clamp(MIN_WIDTH, MAX_WIDTH));
    let on_input = move |event| {
        if let Ok(value) = event_target_value(&event).parse::<u32>() {
            width.set(value.clamp(MIN_WIDTH, MAX_WIDTH));
        }
    };
    view! {
        <label class="card-size">
            {label}
            <input
                type="range"
                min=MIN_WIDTH
                max=MAX_WIDTH
                step="10"
                prop:value=move || width.get().to_string()
                on:input=on_input
            />
        </label>
        <div class="poster-grid" style=move || format!("--card:{}px", width.get())>
            {children()}
        </div>
    }
}
