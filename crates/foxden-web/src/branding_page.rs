//! The dashboard's branding page (`/web/dashboard/branding`, P23.8k), as
//! jellyfin-web's: the login disclaimer, the custom CSS and the splash
//! screen switch are a plain settings form (`server_settings_page`, the
//! `branding` named configuration); below it, the splash screen image:
//! shown while enabled, a custom one uploaded or deleted
//! (`/Branding/Splashscreen`).

use axum::extract::Multipart;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// Where the page is, below `/web/`.
pub const PAGE: &str = "dashboard/branding";

/// The splash screen's part of the page, from the branding `config`.
pub fn splash_section(config: &Value, text: Translations) -> impl IntoView + use<> {
    let enabled = config["SplashscreenEnabled"].as_bool() == Some(true);
    let custom = config["SplashscreenLocation"]
        .as_str()
        .is_some_and(|location| !location.trim().is_empty());
    // Only an enabled one is served to the browser's image request.
    let preview = enabled.then(|| {
        view! { <img class="splash-preview" src="Branding/Splashscreen?format=Jpg" alt="" loading="lazy"/> }
    });
    let delete = custom.then(|| {
        view! {
            <form method="post" action=format!("web/{PAGE}/splashscreen/delete")>
                <button class="button secondary" type="submit">{text.get("DeleteCustomImage")}</button>
            </form>
        }
    });
    view! {
        <section class="settings-form">
            <h2>{text.get("EnableSplashScreen")}</h2>
            {preview}
            <p class="settings-hint">{text.get("CustomSplashScreenSize")}</p>
            <form class="settings-form" method="post" action=format!("web/{PAGE}/splashscreen") enctype="multipart/form-data">
                <input type="file" name="file" accept="image/*" required=""/>
                <button class="button" type="submit">{text.get("UploadCustomImage")}</button>
            </form>
            {delete}
        </section>
    }
}

/// `POST /web/dashboard/branding/splashscreen`: a custom splash screen.
pub async fn upload_splashscreen(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let mut file = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            let content_type = field.content_type().unwrap_or_default().to_owned();
            if let Ok(bytes) = field.bytes().await {
                file = Some((content_type, bytes));
            }
        }
    }
    if let Some((content_type, bytes)) = file.filter(|(_, bytes)| !bytes.is_empty()) {
        let encoded = {
            use base64::Engine;

            base64::engine::general_purpose::STANDARD.encode(&bytes)
        };
        let result = state
            .api
            .post_text(&caller, "/Branding/Splashscreen", &content_type, encoded)
            .await;
        accept_refusal(result)?;
    }
    Ok(back(&caller))
}

/// `POST /web/dashboard/branding/splashscreen/delete`.
pub async fn delete_splashscreen(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, &caller).await?;
    let result = state.api.delete(&caller, "/Branding/Splashscreen").await;
    accept_refusal(result)?;
    Ok(back(&caller))
}

/// A refused image (not an image, say) leaves the page as it was; other
/// failures are the page's.
fn accept_refusal(result: Result<(), ApiFailure>) -> Result<(), PageError> {
    match result {
        Ok(()) | Err(ApiFailure::Status(StatusCode::BAD_REQUEST)) => Ok(()),
        Err(failure) => Err(PageError(failure)),
    }
}

fn back(caller: &Caller) -> Response {
    Redirect::to(&caller.base().web(PAGE)).into_response()
}
