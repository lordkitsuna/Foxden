//! `PosterGrid`: a grid of server-rendered cards and a slider that
//! resizes them. Plain HTML: `navigation.js` moves the grid's `--card`
//! with the slider (`data-card-size`). It was an island, whose state
//! (the cards it held as children) Leptos keeps for the tab's life, as
//! the page swaps never unmount islands: every grid visited stayed in
//! memory.

use leptos::prelude::*;

/// The narrowest and widest card, in CSS pixels.
const MIN_WIDTH: u32 = 110;
const MAX_WIDTH: u32 = 260;

/// The cards in `children`, `initial_width` wide until the slider (named
/// `label`) moves.
#[component]
pub fn PosterGrid(initial_width: u32, label: String, children: Children) -> impl IntoView {
    let width = initial_width.clamp(MIN_WIDTH, MAX_WIDTH);
    view! {
        <label class="card-size">
            {label}
            <input type="range" min=MIN_WIDTH max=MAX_WIDTH step="10" value=width data-card-size=""/>
        </label>
        <div class="poster-grid" style=format!("--card:{width}px")>
            {children()}
        </div>
    }
}
