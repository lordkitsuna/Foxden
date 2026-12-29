//! `web_router`: the web client under `/web/` (ADR 0032): its pages, the
//! WASM package (`WasmPackage`), `robots.txt` and the static assets, and
//! jellyfin-web's own addresses leading to our pages.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::extract::Request;
use axum::http::Method;
use axum::middleware;
use axum::middleware::Next;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use axum::routing;
use leptos::config::LeptosOptions;
use tower::Layer;
use tower_http::services::ServeDir;

use crate::about_page;
use crate::activity_page;
use crate::api_client::ApiClient;
use crate::api_keys_page;
use crate::asset;
use crate::backups_page;
use crate::base_path::BasePath;
use crate::branding_page;
use crate::caller::Caller;
use crate::collection_add_page;
use crate::dashboard_page;
use crate::devices_page;
use crate::display_settings_page;
use crate::equalizer_settings_page;
use crate::favorites_page;
use crate::forgot_password_page;
use crate::guest_page;
use crate::home_page;
use crate::home_settings_page;
use crate::image_editor_page;
use crate::item_delete_page;
use crate::item_download;
use crate::item_page;
use crate::item_refresh_page;
use crate::libraries_page;
use crate::library_manage_page;
use crate::library_page;
use crate::library_scan_settings;
use crate::list_entries;
use crate::login_page;
use crate::logs_page;
use crate::lyrics_editor_page;
use crate::media_info_page;
use crate::metadata_editor_page;
use crate::oidc_sign_in_page;
use crate::page_branding;
use crate::page_error::NeedsSignIn;
use crate::page_etag;
use crate::page_guard;
use crate::page_shell;
use crate::playlist_add_page;
use crate::plugin_page;
use crate::plugins_page;
use crate::profile_settings_page;
use crate::quick_connect_page;
use crate::quick_connect_settings_page;
use crate::search_page;
use crate::server_settings_page;
use crate::session_card;
use crate::sign_in_page;
use crate::sign_in_settings_page;
use crate::subscriptions_settings_page;
use crate::subtitle_editor_page;
use crate::sync_play_page;
use crate::sync_play_room_page;
use crate::tasks_page;
use crate::user_data_change;
use crate::user_edit_page;
use crate::user_settings_page;
use crate::users_page;
use crate::wasm_package;
use crate::wasm_package::PACKAGE_DIR;
use crate::wasm_package::WasmPackage;
use crate::web_state::WebState;
use crate::webhooks_page;
use crate::wizard_page;

/// Where the web client lives below the base URL.
const ROOT: &str = "/web";
/// The package's file names (`foxden_web.js`, `foxden_web_bg.wasm`; the lazy
/// islands' chunks and `__wasm_split.js` sit beside them).
const OUTPUT_NAME: &str = "foxden_web";
/// jellyfin-web's `robots.txt`: no crawling.
const ROBOTS: &str = "User-agent: *\nDisallow: /\n";

/// The pages, reading data through `api` (the API router alone), and the
/// files below `site_dir/pkg` (`cargo xtask web-build`), served below
/// `web/pkg/<version>/`.
pub fn web_router(api: Router, site_dir: &Path) -> Router {
    let package_dir = site_dir.join(PACKAGE_DIR);
    let package = WasmPackage::read(&package_dir);
    let options = LeptosOptions::builder()
        .output_name(OUTPUT_NAME)
        .site_root(site_dir.to_string_lossy().into_owned())
        .site_pkg_dir(package.served_dir())
        .build();
    let package_files = middleware::map_response(wasm_package::immutable).layer(
        ServeDir::new(package_dir)
            .precompressed_br()
            .precompressed_gzip(),
    );
    let package_path = format!("{ROOT}/{}", package.served_dir());
    let state = WebState {
        api: ApiClient::new(api),
        options: Arc::new(options),
        package_version: Arc::from(package.version()),
    };
    Router::new()
        .route(&format!("{ROOT}/"), routing::get(home_page::show))
        .route(&format!("{ROOT}/index.html"), routing::get(to_home))
        .route(
            &format!("{ROOT}/library/{{id}}"),
            routing::get(library_page::show),
        )
        .route(
            &format!("{ROOT}/library/{{id}}/filters"),
            routing::get(library_page::show_filter_values),
        )
        .route(
            &format!("{ROOT}/item/{{id}}"),
            routing::get(item_page::show),
        )
        .merge(user_data_routes())
        .merge(personal_routes())
        .merge(dashboard_routes())
        .merge(login_routes())
        .route(&format!("{ROOT}/wizard"), routing::get(wizard_page::start))
        .route(
            &format!("{ROOT}/wizard/{{step}}"),
            routing::get(wizard_page::show).post(wizard_page::save),
        )
        // Pages show the server's branding; the files below need none.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            page_branding::attach,
        ))
        .route(
            &format!("{ROOT}/robots.txt"),
            routing::get(|| async { ROBOTS }),
        )
        .route(
            &format!("{ROOT}/assets/{{file}}"),
            routing::get(asset::serve),
        )
        .route(
            &format!("{ROOT}/sw.js"),
            routing::get(asset::service_worker),
        )
        .nest_service(&package_path, package_files)
        .layer(middleware::from_fn(page_etag::page_etag))
        .layer(middleware::from_fn(guest_redirect))
        .layer(middleware::from_fn(sign_in_redirect))
        .layer(middleware::from_fn(page_guard::page_guard))
        .with_state(state)
}

/// Signing in (a password, OpenID Connect, Quick Connect) and out, and
/// guests' pages (P21.5).
fn login_routes() -> Router<WebState> {
    Router::new()
        .route(
            &format!("{ROOT}/login"),
            routing::get(login_page::show).post(login_page::submit),
        )
        .route(
            &format!("{ROOT}/login/oidc/callback"),
            routing::get(oidc_sign_in_page::callback),
        )
        .route(
            &format!("{ROOT}/login/oidc/{{providerId}}"),
            routing::post(oidc_sign_in_page::start),
        )
        .route(
            &format!("{ROOT}/login/forgot-password"),
            routing::get(forgot_password_page::show).post(forgot_password_page::submit),
        )
        .route(
            &format!("{ROOT}/login/forgot-password/pin"),
            routing::get(forgot_password_page::show_pin).post(forgot_password_page::submit_pin),
        )
        .route(
            &format!("{ROOT}/login/quick-connect"),
            routing::get(quick_connect_page::show),
        )
        .route(
            &format!("{ROOT}/logout"),
            routing::post(login_page::sign_out),
        )
        .route(
            &format!("{ROOT}/guest/watch"),
            routing::get(guest_page::watch),
        )
        .route(
            &format!("{ROOT}/guest/left"),
            routing::get(guest_page::left),
        )
        .route(
            &format!("{ROOT}/guest/leave"),
            routing::post(guest_page::leave),
        )
        .route(
            &format!("{ROOT}/guest/item/{{id}}"),
            routing::get(guest_page::item),
        )
        .route(
            &format!("{ROOT}/guest/{{code}}"),
            routing::get(guest_page::show).post(guest_page::come_in),
        )
}

/// Search, favourites and the user's settings.
fn personal_routes() -> Router<WebState> {
    Router::new()
        .route(&format!("{ROOT}/search"), routing::get(search_page::show))
        .route(
            &format!("{ROOT}/favorites"),
            routing::get(favorites_page::show),
        )
        .route(
            &format!("{ROOT}/settings/display"),
            routing::get(display_settings_page::show).post(display_settings_page::save),
        )
        .route(
            &format!("{ROOT}/settings/home"),
            routing::get(home_settings_page::show).post(home_settings_page::save),
        )
        .route(
            &format!("{ROOT}/settings/playback"),
            routing::get(user_settings_page::show_playback).post(user_settings_page::save_playback),
        )
        .route(
            &format!("{ROOT}/settings/playback/libraries"),
            routing::post(user_settings_page::save_playback_libraries),
        )
        .route(
            &format!("{ROOT}/settings/quick-connect"),
            routing::get(quick_connect_settings_page::show)
                .post(quick_connect_settings_page::approve),
        )
        .route(
            &format!("{ROOT}/settings/equalizer"),
            routing::get(equalizer_settings_page::show),
        )
        .route(
            &format!("{ROOT}/settings/equalizer/import"),
            routing::post(equalizer_settings_page::import).layer(DefaultBodyLimit::max(
                equalizer_settings_page::MAX_UPLOAD_BYTES,
            )),
        )
        .route(
            &format!("{ROOT}/settings/equalizer/{{id}}/delete"),
            routing::post(equalizer_settings_page::delete),
        )
        .route(
            &format!("{ROOT}/settings/subscriptions"),
            routing::get(subscriptions_settings_page::show).post(subscriptions_settings_page::link),
        )
        .route(
            &format!("{ROOT}/settings/subscriptions/unlink"),
            routing::post(subscriptions_settings_page::unlink),
        )
        .route(
            &format!("{ROOT}/settings/subscriptions/options"),
            routing::post(subscriptions_settings_page::save_options),
        )
        .route(
            &format!("{ROOT}/settings/profile"),
            routing::get(profile_settings_page::show),
        )
        .route(
            &format!("{ROOT}/settings/profile/password"),
            routing::post(profile_settings_page::save_password),
        )
        .route(
            &format!("{ROOT}/settings/profile/image"),
            routing::post(profile_settings_page::upload_image).layer(DefaultBodyLimit::max(
                profile_settings_page::MAX_UPLOAD_BYTES,
            )),
        )
        .route(
            &format!("{ROOT}/settings/profile/image/delete"),
            routing::post(profile_settings_page::delete_image),
        )
        .route(
            &format!("{ROOT}/settings/sign-in"),
            routing::get(sign_in_settings_page::show),
        )
        .route(
            &format!("{ROOT}/settings/sign-in/{{providerId}}/link"),
            routing::post(sign_in_settings_page::link),
        )
        .route(
            &format!("{ROOT}/settings/sign-in/{{providerId}}/unlink"),
            routing::post(sign_in_settings_page::unlink),
        )
        // These list the group's guest links.
        .route(
            &format!("{ROOT}/syncplay"),
            routing::get(sync_play_page::show)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        .route(
            &format!("{ROOT}/syncplay/room/{{id}}"),
            routing::get(sync_play_room_page::show)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        .route(
            &format!("{ROOT}/syncplay/new"),
            routing::post(sync_play_page::create),
        )
        .route(
            &format!("{ROOT}/syncplay/join"),
            routing::post(sync_play_page::join),
        )
        .route(
            &format!("{ROOT}/syncplay/leave"),
            routing::post(sync_play_page::leave),
        )
        .route(
            &format!("{ROOT}/syncplay/links"),
            routing::post(sync_play_page::create_link),
        )
        .route(
            &format!("{ROOT}/syncplay/links/{{code}}/revoke"),
            routing::post(sync_play_page::revoke_link),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/together"),
            routing::post(sync_play_page::watch_together),
        )
        .route(
            &format!("{ROOT}/settings/subtitles"),
            routing::get(user_settings_page::show_subtitles)
                .post(user_settings_page::save_subtitles),
        )
        .route(
            &format!("{ROOT}/settings/subtitles/libraries"),
            routing::post(user_settings_page::save_subtitle_libraries),
        )
}

/// The administrators' dashboard (P15.13), and the About page.
fn dashboard_routes() -> Router<WebState> {
    Router::new()
        .route(&format!("{ROOT}/about"), routing::get(about_page::show))
        .route(
            &format!("{ROOT}/dashboard"),
            routing::get(dashboard_page::show),
        )
        .route(
            &format!("{ROOT}/dashboard/settings"),
            routing::get(server_settings_page::show_general)
                .post(server_settings_page::save_general),
        )
        .route(
            &format!("{ROOT}/dashboard/playback/{{page}}"),
            routing::get(server_settings_page::show_playback)
                .post(server_settings_page::save_playback),
        )
        .route(
            &format!("{ROOT}/dashboard/branding"),
            routing::get(server_settings_page::show_branding)
                .post(server_settings_page::save_branding),
        )
        .route(
            &format!("{ROOT}/dashboard/branding/splashscreen"),
            routing::post(branding_page::upload_splashscreen)
                .layer(DefaultBodyLimit::max(image_editor_page::MAX_UPLOAD_BYTES)),
        )
        .route(
            &format!("{ROOT}/dashboard/branding/splashscreen/delete"),
            routing::post(branding_page::delete_splashscreen),
        )
        .route(
            &format!("{ROOT}/dashboard/subscriptions"),
            routing::get(server_settings_page::show_subscriptions)
                .post(server_settings_page::save_subscriptions),
        )
        .route(
            &format!("{ROOT}/dashboard/denkeeper"),
            routing::get(server_settings_page::show_denkeeper)
                .post(server_settings_page::save_denkeeper),
        )
        .route(
            &format!("{ROOT}/dashboard/networking"),
            routing::get(server_settings_page::show_networking)
                .post(server_settings_page::save_networking),
        )
        .merge(dashboard_user_routes())
        .merge(dashboard_library_routes())
        .merge(dashboard_task_routes())
        .merge(dashboard_system_routes())
        .merge(sign_in_routes())
        .route(
            &format!("{ROOT}/dashboard/sessions/{{id}}/playstate"),
            routing::post(session_card::play_state),
        )
        .route(
            &format!("{ROOT}/dashboard/sessions/{{id}}/message"),
            routing::post(session_card::message),
        )
        .route(
            &format!("{ROOT}/dashboard/scan"),
            routing::post(dashboard_page::scan),
        )
        .route(
            &format!("{ROOT}/dashboard/restart"),
            routing::post(dashboard_page::restart),
        )
        .route(
            &format!("{ROOT}/dashboard/shutdown"),
            routing::post(dashboard_page::shutdown),
        )
}

/// The dashboard's user pages (P15.13c, d).
fn dashboard_user_routes() -> Router<WebState> {
    Router::new()
        .route(
            &format!("{ROOT}/dashboard/users"),
            routing::get(users_page::show),
        )
        .route(
            &format!("{ROOT}/dashboard/users/add"),
            routing::get(users_page::show_add).post(users_page::add),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/delete"),
            routing::post(users_page::delete),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/image"),
            routing::post(user_edit_page::upload_image)
                .layer(DefaultBodyLimit::max(image_editor_page::MAX_UPLOAD_BYTES)),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/image/delete"),
            routing::post(user_edit_page::delete_image),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/parental/schedule"),
            routing::post(user_edit_page::add_schedule),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/parental/schedule/remove"),
            routing::post(user_edit_page::remove_schedule),
        )
        .route(
            &format!("{ROOT}/dashboard/users/{{id}}/{{tab}}"),
            routing::get(user_edit_page::show).post(user_edit_page::save),
        )
}

/// The dashboard's scheduled tasks and activity log (P15.13h).
fn dashboard_task_routes() -> Router<WebState> {
    Router::new()
        .route(
            &format!("{ROOT}/dashboard/tasks"),
            routing::get(tasks_page::show),
        )
        .route(
            &format!("{ROOT}/dashboard/tasks/{{id}}"),
            routing::get(tasks_page::show_task),
        )
        .route(
            &format!("{ROOT}/dashboard/tasks/{{id}}/start"),
            routing::post(tasks_page::start),
        )
        .route(
            &format!("{ROOT}/dashboard/tasks/{{id}}/stop"),
            routing::post(tasks_page::stop),
        )
        .route(
            &format!("{ROOT}/dashboard/tasks/{{id}}/triggers"),
            routing::post(tasks_page::update_triggers),
        )
        .route(
            &format!("{ROOT}/dashboard/activity"),
            routing::get(activity_page::show),
        )
}

/// The dashboard's sign-in providers (P19.3e).
fn sign_in_routes() -> Router<WebState> {
    let page = |path: &str| format!("{ROOT}/dashboard/signin{path}");
    Router::new()
        .route(&page(""), routing::get(sign_in_page::show))
        .route(
            &page("/new/{kind}"),
            routing::get(sign_in_page::show_new).post(sign_in_page::post_new),
        )
        .route(
            &page("/{id}"),
            routing::get(sign_in_page::show_provider).post(sign_in_page::post_provider),
        )
        .route(&page("/{id}/{action}"), routing::post(sign_in_page::act))
        .layer(middleware::map_response(page_shell::not_stored))
}

/// The dashboard's logs, devices and API keys (P15.13i).
fn dashboard_system_routes() -> Router<WebState> {
    let page = |path: &str| format!("{ROOT}/dashboard{path}");
    Router::new()
        .route(
            &page("/logs"),
            routing::get(logs_page::show).post(logs_page::save),
        )
        .route(&page("/logs/{name}"), routing::get(logs_page::show_file))
        .route(&page("/devices"), routing::get(devices_page::show))
        .route(
            &page("/devices/rename"),
            routing::post(devices_page::rename),
        )
        .route(
            &page("/devices/delete"),
            routing::post(devices_page::delete),
        )
        .route(
            &page("/devices/delete-all"),
            routing::post(devices_page::delete_all),
        )
        .route(
            &page("/keys"),
            routing::get(api_keys_page::show)
                .post(api_keys_page::create)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        .route(
            &page("/keys/{key}/revoke"),
            routing::post(api_keys_page::revoke)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        // A new webhook's secret is shown once.
        .route(
            &page("/webhooks"),
            routing::get(webhooks_page::show)
                .post(webhooks_page::post)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        .route(
            &page("/webhooks/{id}/{action}"),
            routing::post(webhooks_page::act)
                .layer(middleware::map_response(page_shell::not_stored)),
        )
        .route(&page("/plugins"), routing::get(plugins_page::show))
        .route(
            &page("/plugins/{id}"),
            routing::get(plugin_page::show).post(plugin_page::save),
        )
        .route(
            &page("/plugins/{id}/{action}"),
            routing::post(plugins_page::act),
        )
        .route(
            &page("/backups"),
            routing::get(backups_page::show).post(backups_page::create),
        )
        .route(
            &page("/backups/restore"),
            routing::post(backups_page::restore),
        )
}

/// The dashboard's library pages (P15.13e).
fn dashboard_library_routes() -> Router<WebState> {
    let page = |path: &str| format!("{ROOT}/dashboard/libraries{path}");
    Router::new()
        .route(&page(""), routing::get(libraries_page::show))
        .route(
            &page("/add"),
            routing::get(libraries_page::show_add).post(libraries_page::add),
        )
        .route(&page("/scan"), routing::post(libraries_page::scan))
        .route(&page("/rename"), routing::post(libraries_page::rename))
        .route(&page("/remove"), routing::post(libraries_page::remove))
        .route(&page("/manage"), routing::get(library_manage_page::show))
        .route(
            &page("/folder/add"),
            routing::post(library_manage_page::add_folder),
        )
        .route(
            &page("/folder/remove"),
            routing::post(library_manage_page::remove_folder),
        )
        .route(
            &page("/options"),
            routing::post(library_manage_page::save_options),
        )
        .route(
            &page("/metadata"),
            routing::get(server_settings_page::show_metadata)
                .post(server_settings_page::save_metadata),
        )
        .route(
            &page("/display"),
            routing::get(server_settings_page::show_library_display)
                .post(server_settings_page::save_library_display),
        )
        .route(
            &page("/display/scan"),
            routing::post(library_scan_settings::save),
        )
}

/// The forms changing an item's marks (`user_data_change`).
fn user_data_routes() -> Router<WebState> {
    Router::new()
        .route(
            &format!("{ROOT}/item/{{id}}/played"),
            routing::post(user_data_change::set_played),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/favorite"),
            routing::post(user_data_change::set_favorite),
        )
        .route(
            &format!("{ROOT}/items/played"),
            routing::post(user_data_change::set_played_many),
        )
        .route(
            &format!("{ROOT}/items/queue"),
            routing::post(sync_play_page::queue_items),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/hidden"),
            routing::post(user_data_change::set_hidden),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/tracked"),
            routing::post(user_data_change::set_tracked),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/images"),
            routing::get(image_editor_page::show)
                .post(image_editor_page::upload)
                .layer(DefaultBodyLimit::max(image_editor_page::MAX_UPLOAD_BYTES)),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/subtitles"),
            routing::get(subtitle_editor_page::show)
                .post(subtitle_editor_page::upload)
                .layer(DefaultBodyLimit::max(
                    subtitle_editor_page::MAX_UPLOAD_BYTES,
                )),
        )
        .route(
            &format!("{ROOT}/list/{{id}}/move"),
            routing::post(list_entries::move_entry),
        )
        .route(
            &format!("{ROOT}/list/{{id}}/remove"),
            routing::post(list_entries::remove_entry),
        )
        .route(
            &format!("{ROOT}/add/playlist"),
            routing::get(playlist_add_page::show).post(playlist_add_page::save),
        )
        .route(
            &format!("{ROOT}/add/collection"),
            routing::get(collection_add_page::show).post(collection_add_page::save),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/lyrics"),
            routing::get(lyrics_editor_page::show)
                .post(lyrics_editor_page::upload)
                .layer(DefaultBodyLimit::max(lyrics_editor_page::MAX_UPLOAD_BYTES)),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/lyrics/delete"),
            routing::post(lyrics_editor_page::delete),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/lyrics/download"),
            routing::post(lyrics_editor_page::download),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/subtitles/delete"),
            routing::post(subtitle_editor_page::delete),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/images/delete"),
            routing::post(image_editor_page::delete),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/images/move"),
            routing::post(image_editor_page::move_backdrop),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/edit"),
            routing::get(metadata_editor_page::show).post(metadata_editor_page::save),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/mediainfo"),
            routing::get(media_info_page::show),
        )
        .route(
            &format!("{ROOT}/item/{{id}}/download"),
            routing::get(item_download::download),
        )
        .route(
            &format!("{ROOT}/delete"),
            routing::get(item_delete_page::show).post(item_delete_page::delete),
        )
        .route(
            &format!("{ROOT}/refresh"),
            routing::get(item_refresh_page::show).post(item_refresh_page::refresh),
        )
}

/// jellyfin-web's start page: ours (its `#/...` routes are read there).
async fn to_home(caller: Caller) -> Redirect {
    Redirect::to(&caller.base().web(""))
}

/// Pages that need a signed-in user send the browser to the sign-in
/// page, which returns to them afterwards (`?next=`, GET pages only).
/// A guest (P21.5) reaches only its own pages, the files, and signing in:
/// any other page leads back to its group's page.
async fn guest_redirect(caller: Caller, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let open = [
        "/guest/",
        "/assets/",
        "/pkg/",
        "/login",
        "/logout",
        "/sw.js",
        "/robots.txt",
    ];
    let allowed = path
        .strip_prefix(ROOT)
        .is_some_and(|rest| open.iter().any(|prefix| rest.starts_with(prefix)));
    if !caller.is_guest() || allowed {
        return next.run(request).await;
    }
    Redirect::to(&caller.base().web("guest/watch")).into_response()
}

async fn sign_in_redirect(request: Request, next: Next) -> Response {
    let base = request
        .extensions()
        .get::<BasePath>()
        .cloned()
        .unwrap_or_default();
    let return_to = (request.method() == Method::GET)
        .then(|| request.uri().path_and_query().map(ToString::to_string))
        .flatten()
        .filter(|path| path != &format!("{ROOT}/"));
    let response = next.run(request).await;
    if response.extensions().get::<NeedsSignIn>().is_none() {
        return response;
    }
    let mut login = base.web("login");
    if let Some(path) = return_to {
        let encoded: String = form_urlencoded::byte_serialize(path.as_bytes()).collect();
        login.push_str(&format!("?next={encoded}"));
    }
    Redirect::to(&login).into_response()
}
