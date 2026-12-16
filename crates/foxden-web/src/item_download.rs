//! `GET /web/item/{id}/download`: an item's file, as jellyfin-web's
//! "Download" fetches it (`GET /Items/{id}/Download?api_key=...`). The
//! pages link here, so the user's token stays out of them; the browser
//! is sent on to the API, which checks `CanDownload` and names the file.

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;

use crate::api_client::ApiFailure;
use crate::base_path::BasePath;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::user_data_change;

/// `GET /web/item/{id}/download`.
pub async fn redirect(Path(id): Path<String>, caller: Caller) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let Some(token) = caller.token() else {
        return Err(PageError(ApiFailure::Unauthorized));
    };
    Ok(Redirect::to(&download_url(caller.base(), &id, token)).into_response())
}

/// The API's download address of item `id` for `token` (jellyfin-web's
/// `getItemDownloadUrl`), below the server's base URL.
#[must_use]
pub fn download_url(base: &BasePath, id: &str, token: &str) -> String {
    let token: String = form_urlencoded::byte_serialize(token.as_bytes()).collect();
    format!("{}/Items/{id}/Download?api_key={token}", base.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_go_to_the_api_with_the_token() {
        let base = BasePath("/jf".to_owned());
        assert_eq!(
            download_url(&base, "ab12", "t0k+n"),
            "/jf/Items/ab12/Download?api_key=t0k%2Bn"
        );
    }
}
