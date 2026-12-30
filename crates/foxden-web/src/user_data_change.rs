//! `UserDataChange`: the forms behind an item's played and favourite
//! buttons, and the selection's played marks (`MultiSelect`). They post
//! here without script (the page script sends them in place), the change
//! goes to the API as any client sends it, and the browser is sent back
//! to the page it came from.

use axum::Form;
use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use serde::Deserialize;

use foxden_model::generated::objects::UserDto;

use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::page_error::PageError;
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
    /// ADR 0083: the item's channel in the home Next Up.
    Tracked,
}

impl Mark {
    /// The API path that sets (`POST`) or clears (`DELETE`) the mark
    /// for `user`.
    fn api_path(self, id: &str, user: &str) -> String {
        match self {
            Self::Played => format!("/UserPlayedItems/{id}"),
            Self::Favorite => format!("/UserFavoriteItems/{id}"),
            Self::Hidden => format!("/foxden/Users/{user}/Items/{id}/Hidden"),
            Self::Tracked => format!("/foxden/Users/{user}/Items/{id}/Tracked"),
        }
    }
}

/// `POST /web/item/{id}/played`.
pub async fn set_played(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &id, Mark::Played, change).await
}

/// `POST /web/item/{id}/hidden`: the "Stop tracking" of a home card.
/// For a channel the user tracks (ADR 0083) that clears the tracking
/// instead, so the channel stays in its own library's Next Up; the card
/// cannot tell a channel from a series.
pub async fn set_hidden(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    if change.value && is_item_id(&id) && tracked_channel(&state, &caller, &id).await {
        let change = UserDataChange {
            value: false,
            next: change.next,
        };
        return apply(&state, &caller, &id, Mark::Tracked, change).await;
    }
    apply(&state, &caller, &id, Mark::Hidden, change).await
}

/// An item's channel tracking, as the API answers it (ADR 0083).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tracking {
    trackable: bool,
    tracked: bool,
}

/// Whether item `id` is a channel the caller tracks; `false` when the
/// API does not say (the item is then hidden, as before ADR 0083).
async fn tracked_channel(state: &WebState, caller: &Caller, id: &str) -> bool {
    let Ok(user) = state.api.get::<UserDto>(caller, "/Users/Me").await else {
        return false;
    };
    let path = Mark::Tracked.api_path(id, &user.id.to_string());
    match state.api.get::<Tracking>(caller, &path).await {
        Ok(tracking) => tracking.trackable && tracking.tracked,
        Err(_) => false,
    }
}

/// `POST /web/item/{id}/tracked`.
pub async fn set_tracked(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &id, Mark::Tracked, change).await
}

/// `POST /web/item/{id}/favorite`.
pub async fn set_favorite(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    Form(change): Form<UserDataChange>,
) -> Result<Response, PageError> {
    apply(&state, &caller, &id, Mark::Favorite, change).await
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
    body: String,
) -> Result<Response, PageError> {
    use futures_util::StreamExt;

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
    id: &str,
    mark: Mark,
    change: UserDataChange,
) -> Result<Response, PageError> {
    if !is_item_id(id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let user = if matches!(mark, Mark::Hidden | Mark::Tracked) {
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
        assert_eq!(
            Mark::Tracked.api_path("ab", "u1"),
            "/foxden/Users/u1/Items/ab/Tracked",
            "ours (ADR 0083)"
        );
    }

    #[test]
    fn only_item_ids_are_accepted() {
        assert!(is_item_id("0f8c-AB"), "hex with dashes");
        assert!(!is_item_id(""), "empty");
        assert!(!is_item_id("../x"), "a path");
    }
}
