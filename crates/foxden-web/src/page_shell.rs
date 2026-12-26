//! `render`: a page as a complete HTML document: the head with the base
//! URL, the theme (a cached asset) and, when the page has islands,
//! Leptos's island loader. Pages are per user: `Cache-Control: private, no-cache`.
//! Inline scripts and styles carry the page's nonce, which its
//! Content-Security-Policy names (`PageNonce`).

use std::sync::Arc;

use axum::http::HeaderValue;
use axum::http::header;
use axum::response::Html;
use axum::response::IntoResponse;
use axum::response::Response;
use hydration_context::SsrSharedContext;
use leptos::config::LeptosOptions;
use leptos::prelude::*;

use crate::asset;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::item_menu::InGroup;
use crate::page_nonce::PageNonce;
use crate::spoiler_protection::SpoilerProtection;

/// Whether a page loads the WASM package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hydration {
    /// Plain HTML: nothing to load.
    None,
    /// The page has islands.
    Islands,
}

impl Hydration {
    /// `Islands` when a page `has_islands`, else `None`.
    pub fn needed_by(has_islands: bool) -> Self {
        if has_islands {
            Self::Islands
        } else {
            Self::None
        }
    }
}

/// What a page's head needs.
#[derive(Debug, Clone, Copy)]
pub struct Page<'a> {
    pub title: &'a str,
    pub caller: &'a Caller,
    pub options: &'a LeptosOptions,
    pub hydration: Hydration,
    /// The user's spoiler protection, provided to the components.
    pub spoilers: SpoilerProtection,
    /// The user's display settings, provided to the components.
    pub display: DisplayChoices,
}

/// The view `body` builds, in `page`'s document. Views are built inside
/// the rendering owner, whose islands context island children need.
pub fn render<V: IntoView + 'static>(page: Page<'_>, body: impl FnOnce() -> V) -> Response {
    let context = SsrSharedContext::new_islands();
    let owner = Owner::new_root(Some(Arc::new(context)));
    let html = owner.with(|| {
        provide_context(page.caller.translations());
        provide_context(page.spoilers);
        provide_context(page.display);
        provide_context(InGroup(page.caller.sync_play_group().is_some()));
        provide_context(PageNonce::placeholder());
        document(page, body()).to_html()
    });
    let (nonce, html) = PageNonce::seal(&html);
    let mut response = Html(format!("<!DOCTYPE html>{html}")).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    if let Ok(policy) = HeaderValue::from_str(&nonce.policy()) {
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    response
}

/// Middleware for pages that show secrets (API keys, a webhook's new
/// secret, guest links, sign-in providers' settings): kept in no cache,
/// the service worker's included (`private, no-store`, not `no-cache`).
pub async fn not_stored(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

/// The theme: linked once the browser has it cached (its cookie says
/// which version), else inlined, so the first paint waits for no second
/// request; navigation.js then fetches it and sets the cookie
/// (`data-theme`). A prefetch link setting the cookie through its
/// response hung some Firefox pages' loads, and missed the cookie when
/// the service worker answered from its cache.
fn theme(caller: &Caller) -> impl IntoView + use<> {
    if caller.has_cached_theme(&asset::THEME.version()) {
        view! { <link rel="stylesheet" href=asset::THEME.href()/> }.into_any()
    } else {
        view! {
            <style nonce=use_nonce() data-theme=asset::THEME.href()>{asset::THEME.body()}</style>
        }
        .into_any()
    }
}

fn document(page: Page<'_>, body: impl IntoView + 'static) -> impl IntoView {
    // A browser with a music queue gets the music player on every page.
    let islands = page.hydration == Hydration::Islands
        || page.caller.has_music_queue()
        || page.caller.sync_play_group().is_some();
    let root = page.caller.base().web("");
    let root = root.trim_end_matches('/').to_owned();
    // The package's loader and module, for navigation.js to load when a
    // page it swaps in has islands and this one had none (the file names
    // Leptos's loader uses: `_bg` is wasm-bindgen's).
    let package = format!(
        "{root}/{}/{}",
        page.options.site_pkg_dir, page.options.output_name
    );
    let package_js = format!("{package}.js");
    let package_wasm = format!("{package}_bg.wasm");
    let scripts = islands.then(|| {
        view! { <HydrationScripts options=page.options.clone() islands=true root=root/> }
    });
    let title = page.title.to_owned();
    let language = page.caller.translations();
    // A signed-in page keeps the server's WebSocket open (navigation.js),
    // as jellyfin-web does: the session stays online while the tab is.
    let socket = page.caller.token().map(|token| {
        format!(
            "socket?api_key={token}&deviceId={}",
            page.caller.device_id()
        )
    });
    // A user's browser (not a guest's) can be controlled from other
    // clients (P23.7a): navigation.js reports its capabilities.
    let remote = (page.caller.token().is_some() && !page.caller.is_guest()).then_some("");
    let branding_css = page
        .caller
        .branding()
        .map(|branding| branding.css().to_owned())
        .unwrap_or_default();
    view! {
        <html lang=language.code() dir=language.direction()>
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <base href=page.caller.base().href()/>
                <title>{title}</title>
                <link rel="icon" type="image/svg+xml" href=asset::LOGO.href()/>
                {theme(page.caller)}
                // The server's custom CSS, always there (empty without
                // any) so that navigation.js can swap its text in.
                <style nonce=use_nonce() data-branding="">{branding_css}</style>
                // The nonce lets the navigation script start the island
                // loader of a page it swaps in.
                <script type="module" src=asset::NAVIGATION.href() nonce=use_nonce()></script>
                // For the Jellyfin Android app (assets/main.bundle.js).
                <script src=asset::APP_BRIDGE.href() nonce=use_nonce() defer=true></script>
                {scripts}
            </head>
            <body data-socket=socket data-remote=remote data-package-js=package_js data-package-wasm=package_wasm>
                {body}
            </body>
        </html>
    }
}
