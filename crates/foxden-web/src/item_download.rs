//! `GET /web/item/{id}/download`: an item's file, as jellyfin-web's
//! "Download" fetches it (`GET /Items/{id}/Download?api_key=...`). The
//! pages link here, so the user's token stays out of them and out of
//! every URL: the API is called in process with the session's token and
//! its answer (the file, its name, ranges) goes to the browser as it is.
//! The API checks `CanDownload` and names the file.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::Response;

use crate::api_client::ApiFailure;
use crate::base_path::BasePath;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::user_data_change;
use crate::web_state::WebState;

/// `GET /web/item/{id}/download`: the API's answer, whatever it is (the
/// file, a part of it, 304, the refusal of a user who may not download),
/// but the sign-in page when the session has ended.
pub async fn download(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    if caller.token().is_none() {
        return Err(PageError(ApiFailure::Unauthorized));
    }
    let path = format!("/Items/{id}/Download");
    Ok(state.api.get_streamed(&caller, &path, &headers).await?)
}

/// The API's download address of item `id` for `token` (jellyfin-web's
/// `getItemDownloadUrl`), below the server's base URL: the menu's "Copy
/// stream URL" gives it to the user.
#[must_use]
pub fn download_url(base: &BasePath, id: &str, token: &str) -> String {
    let token: String = form_urlencoded::byte_serialize(token.as_bytes()).collect();
    format!("{}/Items/{id}/Download?api_key={token}", base.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_urls_carry_the_token() {
        let base = BasePath("/jf".to_owned());
        assert_eq!(
            download_url(&base, "ab12", "t0k+n"),
            "/jf/Items/ab12/Download?api_key=t0k%2Bn"
        );
    }
}
