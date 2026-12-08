//! `web_router`: the web client under `/web/` (ADR 0032): its pages, the
//! WASM package, `robots.txt` and the icon, and jellyfin-web's own
//! addresses leading to our pages.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::HeaderValue;
use axum::http::header;
use axum::middleware;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use axum::routing;
use leptos::config::LeptosOptions;
use tower_http::services::ServeDir;

use crate::api_client::ApiClient;
use crate::base_path::BasePath;
use crate::caller::Caller;
use crate::home_page;
use crate::item_page;
use crate::library_page;
use crate::login_page;
use crate::page_error::NeedsSignIn;
use crate::web_state::WebState;

/// Where the web client lives below the base URL.
const ROOT: &str = "/web";
/// The WASM package's folder below the site folder and `ROOT`.
const PACKAGE_DIR: &str = "pkg";
/// The package's file names (`jf_web.js`, `jf_web_bg.wasm`).
const OUTPUT_NAME: &str = "jf_web";
/// jellyfin-web's `robots.txt`: no crawling.
const ROBOTS: &str = "User-agent: *\nDisallow: /\n";
const ICON: &str = include_str!("favicon.svg");

/// The pages, reading data through `api` (the API router alone), and the
/// files below `site_dir/pkg` (`cargo xtask web-build`).
pub fn web_router(api: Router, site_dir: &Path) -> Router {
    let options = LeptosOptions::builder()
        .output_name(OUTPUT_NAME)
        .site_root(site_dir.to_string_lossy().into_owned())
        .site_pkg_dir(PACKAGE_DIR)
        .build();
    let state = WebState {
        api: ApiClient::new(api),
        options: Arc::new(options),
    };
    Router::new()
        .route(&format!("{ROOT}/"), routing::get(home_page::show))
        .route(&format!("{ROOT}/index.html"), routing::get(to_home))
        .route(
            &format!("{ROOT}/library/{{id}}"),
            routing::get(library_page::show),
        )
        .route(
            &format!("{ROOT}/item/{{id}}"),
            routing::get(item_page::show),
        )
        .route(
            &format!("{ROOT}/login"),
            routing::get(login_page::show).post(login_page::submit),
        )
        .route(
            &format!("{ROOT}/logout"),
            routing::post(login_page::sign_out),
        )
        .route(
            &format!("{ROOT}/robots.txt"),
            routing::get(|| async { ROBOTS }),
        )
        .route(&format!("{ROOT}/favicon.svg"), routing::get(icon))
        .nest_service(
            &format!("{ROOT}/{PACKAGE_DIR}"),
            ServeDir::new(site_dir.join(PACKAGE_DIR)),
        )
        .layer(middleware::from_fn(sign_in_redirect))
        .with_state(state)
}

/// jellyfin-web's start page: ours (its `#/...` routes are read there).
async fn to_home(caller: Caller) -> Redirect {
    Redirect::to(&caller.base().web(""))
}

async fn icon() -> Response {
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("image/svg+xml"),
        ),
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400"),
        ),
    ];
    (headers, ICON).into_response()
}

/// Pages that need a signed-in user send the browser to the sign-in page.
async fn sign_in_redirect(request: Request, next: Next) -> Response {
    let base = request
        .extensions()
        .get::<BasePath>()
        .cloned()
        .unwrap_or_default();
    let response = next.run(request).await;
    if response.extensions().get::<NeedsSignIn>().is_some() {
        return Redirect::to(&base.web("login")).into_response();
    }
    response
}
