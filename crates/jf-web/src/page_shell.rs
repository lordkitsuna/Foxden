//! `render`: a page as a complete HTML document: the head with the base
//! URL, the style sheet and, when the page has islands, Leptos's island
//! loader. Pages are per user: `Cache-Control: private, no-cache`.

use std::sync::Arc;

use axum::http::HeaderValue;
use axum::http::header;
use axum::response::Html;
use axum::response::IntoResponse;
use axum::response::Response;
use hydration_context::SsrSharedContext;
use leptos::config::LeptosOptions;
use leptos::prelude::*;

use crate::base_path::BasePath;

/// Whether a page loads the WASM package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hydration {
    /// Plain HTML: nothing to load.
    None,
    /// The page has islands.
    Islands,
}

/// What a page's head needs.
#[derive(Debug, Clone, Copy)]
pub struct Page<'a> {
    pub title: &'a str,
    pub base: &'a BasePath,
    pub options: &'a LeptosOptions,
    pub hydration: Hydration,
}

/// The style sheet, inlined (one request less on a slow link).
const STYLE: &str = include_str!("page_style.css");

/// The view `body` builds, in `page`'s document. Views are built inside
/// the rendering owner, whose islands context island children need.
pub fn render<V: IntoView + 'static>(page: Page<'_>, body: impl FnOnce() -> V) -> Response {
    let context = SsrSharedContext::new_islands();
    let owner = Owner::new_root(Some(Arc::new(context)));
    let html = owner.with(|| document(page, body()).to_html());
    let mut response = Html(format!("<!DOCTYPE html>{html}")).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response
}

fn document(page: Page<'_>, body: impl IntoView + 'static) -> impl IntoView {
    let scripts = (page.hydration == Hydration::Islands).then(|| {
        let root = page.base.web("");
        let root = root.trim_end_matches('/').to_owned();
        view! { <HydrationScripts options=page.options.clone() islands=true root=root/> }
    });
    let title = page.title.to_owned();
    view! {
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <base href=page.base.href()/>
                <title>{title}</title>
                <link rel="icon" type="image/svg+xml" href="web/favicon.svg"/>
                <style>{STYLE}</style>
                {scripts}
            </head>
            <body>{body}</body>
        </html>
    }
}
