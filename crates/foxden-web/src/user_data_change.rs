//! `UserDataChange`: the forms behind an item's played and favourite
//! buttons, and the selection's played marks (`MultiSelect`). They post
//! here without script (the page script sends them in place), the change
//! goes to the API as any client sends it, and the browser is sent back
//! to the page it came from.

use axum::Form;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use serde::Deserialize;

use foxden_model::generated::objects::UserDto;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_guard;
use crate::posted_form::PostedForm;
use crate::web_state::WebState;

/// One posted change.
#[derive(Debug, Deserialize)]
pub struct UserDataChange {
    /// The new state: played (or favourite) or not.
    value: bool,
    /// The page to return to (a path below `/web/`), else the item's.
    #[serde(default)]
    next: Option<String>,
}

/// What a change sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Played,
    Favorite,
    /// Left out of Continue Watching and Next Up (ADR 0026).
    Hidden,
}

impl Mark {
    /// The API path that sets (`POST`) or clears (`DELETE`) the mark
    /// for `user`.
    fn api_path(self, id: &str, user: &str) -> String {
        match self {
            Self::Played => format!("/UserPlayedItems/{id}"),
            Self::Favorite => format!("/UserFavoriteItems/{id}"),
            Self::Hidden => format!("/foxden/Users/{user}/Items/{id}/Hidden"),
        }
    }
}

/// `POST /web/item/{id}/played`.
pub async fn set_played(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &headers, &id, Mark::Played, change).await
}

/// `POST /web/item/{id}/hidden`.
pub async fn set_hidden(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &headers, &id, Mark::Hidden, change).await
}

/// `POST /web/item/{id}/favorite`.
pub async fn set_favorite(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &headers, &id, Mark::Favorite, change).await
}

/// The most items one selection marks.
const SELECTION_LIMIT: usize = 1000;

/// The selected items of a form or query (`id`, repeated): at most
/// `SELECTION_LIMIT`, each an item id; else none.
pub fn selected_ids(form: &PostedForm) -> Option<Vec<&str>> {
    let ids: Vec<&str> = form.values("id").collect();
    let valid = ids.len() <= SELECTION_LIMIT && ids.iter().all(|id| is_item_id(id));
    valid.then_some(ids)
}
/// How many of its calls run at once.
const SELECTION_CALLS_AT_ONCE: usize = 8;

/// `POST /web/items/played`: marks the selected items (`id`, repeated)
/// played or not (`value`), one call each as jellyfin-web's selection
/// does, then returns to `next`.
pub async fn set_played_many(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    use futures_util::StreamExt;

    if is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let played = match form.value("value") {
        Some("true") => true,
        Some("false") => false,
        _ => return Ok(StatusCode::BAD_REQUEST.into_response()),
    };
    let Some(ids) = selected_ids(&form) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let paths: Vec<String> = ids.iter().map(|id| Mark::Played.api_path(id, "")).collect();
    let api = &state.api;
    let caller = &caller;
    let calls = paths.into_iter().map(|path| async move {
        if played {
            api.post_empty(caller, &path).await
        } else {
            api.delete(caller, &path).await
        }
    });
    let mut results = futures_util::stream::iter(calls).buffer_unordered(SELECTION_CALLS_AT_ONCE);
    while let Some(result) = results.next().await {
        result?;
    }
    Ok(Redirect::to(&caller.base().return_to(form.value("next"))).into_response())
}

async fn apply(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    id: &str,
    mark: Mark,
    change: UserDataChange,
) -> Result<Response, PageError> {
    if is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !is_item_id(id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let user = if mark == Mark::Hidden {
        let user: UserDto = state.api.get(caller, "/Users/Me").await?;
        user.id.to_string()
    } else {
        String::new()
    };
    let path = mark.api_path(id, &user);
    if change.value {
        state.api.post_empty(caller, &path).await?;
    } else {
        state.api.delete(caller, &path).await?;
    }
    let item_page = format!("/web/item/{id}");
    let next = change.next.as_deref().unwrap_or(&item_page);
    Ok(Redirect::to(&caller.base().return_to(Some(next))).into_response())
}

/// Whether the browser says the form came from anywhere but the
/// client's own origin (`page_guard` refuses those already; handlers
/// check again before asking the API).
pub fn is_cross_site(headers: &HeaderMap) -> bool {
    !page_guard::is_own_origin(headers)
}

/// An item id as pages link it (hex digits, maybe with dashes).
pub fn is_item_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_use_the_stock_routes() {
        assert_eq!(Mark::Played.api_path("ab", ""), "/UserPlayedItems/ab");
        assert_eq!(Mark::Favorite.api_path("ab", ""), "/UserFavoriteItems/ab");
        assert_eq!(
            Mark::Hidden.api_path("ab", "u1"),
            "/foxden/Users/u1/Items/ab/Hidden",
            "ours (ADR 0026)"
        );
    }

    #[test]
    fn only_item_ids_are_accepted() {
        assert!(is_item_id("0f8c-AB"), "hex with dashes");
        assert!(!is_item_id(""), "empty");
        assert!(!is_item_id("../x"), "a path");
    }
}
