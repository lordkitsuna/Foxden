//! The WASM entry: Leptos's island loader calls `hydrate`, then each
//! island's own export.

/// Prepares the islands' reactive runtime.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_islands();
}
