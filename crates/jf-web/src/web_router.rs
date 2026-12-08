//! `web_router`: the web client's pages and its WASM package, under
//! `BASE_PATH` during the prototype (ADR 0032).

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::response::Redirect;
use axum::routing;
use leptos::config::LeptosOptions;
use tower_http::services::ServeDir;

use crate::api_client::ApiClient;
use crate::home_page;
use crate::item_page;
use crate::library_page;
use crate::login_page;
use crate::web_state::WebState;

/// Where the web client lives.
pub const BASE_PATH: &str = "/rs/web";
/// The WASM package's folder name below the site folder and `BASE_PATH`.
const PACKAGE_DIR: &str = "pkg";
/// The package's file names (`jf_web.js`, `jf_web_bg.wasm`).
const OUTPUT_NAME: &str = "jf_web";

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
    let base = BASE_PATH;
    Router::new()
        .route(
            base,
            routing::get(|| async { Redirect::permanent(&format!("{BASE_PATH}/")) }),
        )
        .route(&format!("{base}/"), routing::get(home_page::show))
        .route(
            &format!("{base}/library/{{id}}"),
            routing::get(library_page::show),
        )
        .route(
            &format!("{base}/item/{{id}}"),
            routing::get(item_page::show),
        )
        .route(
            &format!("{base}/login"),
            routing::get(login_page::show).post(login_page::submit),
        )
        .route(
            &format!("{base}/logout"),
            routing::post(login_page::sign_out),
        )
        .nest_service(
            &format!("{base}/{PACKAGE_DIR}"),
            ServeDir::new(site_dir.join(PACKAGE_DIR)),
        )
        .with_state(state)
}
