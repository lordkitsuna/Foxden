//! `render`: a page as a complete HTML document: the head with the style
//! sheet and, when the page has islands, Leptos's island loader.

use std::sync::Arc;

use axum::response::Html;
use hydration_context::SsrSharedContext;
use leptos::config::LeptosOptions;
use leptos::prelude::*;

use crate::web_router::BASE_PATH;

/// Whether a page loads the WASM package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hydration {
    /// Plain HTML: nothing to load.
    None,
    /// The page has islands.
    Islands,
}

/// The style sheet, inlined (one request less on a slow link).
const STYLE: &str = include_str!("page_style.css");

/// The view `body` builds, in a document titled `title`. Views are built
/// inside the rendering owner, whose islands context island children
/// need.
pub fn render<V: IntoView + 'static>(
    title: &str,
    options: &LeptosOptions,
    hydration: Hydration,
    body: impl FnOnce() -> V,
) -> Html<String> {
    let context = SsrSharedContext::new_islands();
    let owner = Owner::new_root(Some(Arc::new(context)));
    let html = owner.with(|| document(title, options, hydration, body()).to_html());
    Html(format!("<!DOCTYPE html>{html}"))
}

fn document(
    title: &str,
    options: &LeptosOptions,
    hydration: Hydration,
    body: impl IntoView + 'static,
) -> impl IntoView {
    let scripts = (hydration == Hydration::Islands).then(|| {
        view! { <HydrationScripts options=options.clone() islands=true root=BASE_PATH/> }
    });
    let title = title.to_owned();
    view! {
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <title>{title}</title>
                <style>{STYLE}</style>
                {scripts}
            </head>
            <body>{body}</body>
        </html>
    }
}
