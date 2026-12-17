//! "Delete" (`/web/delete?id=...&next=...`), as jellyfin-web's
//! `deleteHelper` and the selection's delete: a page asking to confirm
//! where jellyfin-web opens a dialog, listing the items the user may
//! delete (`CanDelete`) and leaving out the rest. Deleting removes each
//! item (`DELETE /Items/{id}`, its files included), then returns to
//! `next`, or to the first item's parent when `next` is a deleted
//! item's page.

use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The page below `/web/`.
const PAGE: &str = "delete";

/// What the page asks to confirm.
struct Confirmation {
    /// The items the user may delete.
    items: Vec<BaseItemDto>,
    /// How many of the chosen items they may not.
    skipped: usize,
    /// Where deleting returns to (a path below `/web/`).
    after: String,
    /// Where cancelling returns to.
    cancel: String,
    failed: bool,
}

/// `GET /web/delete?id=...&next=...`.
pub async fn show(
    State(state): State<WebState>,
    RawQuery(query): RawQuery,
    caller: Caller,
) -> Result<Response, PageError> {
    let form = PostedForm::parse(query.as_deref().unwrap_or_default());
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let path = format!(
        "/Items?Ids={}&Fields=CanDelete,RecursiveItemCount,ParentId&EnableImages=false&EnableUserData=false",
        ids.join(",")
    );
    let found: BaseItemDtoQueryResult = state.api.get(&caller, &path).await?;
    let chosen = found.items.len();
    let items: Vec<BaseItemDto> = found
        .items
        .into_iter()
        .filter(|item| item.can_delete == Some(true))
        .collect();
    let Some(first) = items.first() else {
        return Ok(StatusCode::FORBIDDEN.into_response());
    };
    let next = form.value("next");
    let first_page = format!("/web/item/{}", first.id);
    let confirmation = Confirmation {
        after: return_path(next, &items),
        cancel: caller.base().return_to(Some(next.unwrap_or(&first_page))),
        skipped: chosen - items.len(),
        failed: form.has("failed"),
        items,
    };
    let text = caller.translations();
    let title = heading(&confirmation.items, text);
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                {confirm_form(confirmation, text)}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// Where deleting `items` returns to: `next`, unless it is (below) one of
/// their pages; then the first one's season, series or parent; else home.
fn return_path(next: Option<&str>, items: &[BaseItemDto]) -> String {
    let deleted_page = |path: &str| {
        items.iter().any(|item| {
            let page = format!("/web/item/{}", item.id);
            path == page
                || path.starts_with(&format!("{page}/"))
                || path.starts_with(&format!("{page}?"))
        })
    };
    if let Some(next) = next.filter(|next| !deleted_page(next)) {
        return next.to_owned();
    }
    let parent = items
        .first()
        .and_then(|item| item.season_id.or(item.series_id).or(item.parent_id));
    parent.map_or_else(
        || "/web/".to_owned(),
        |parent| format!("/web/item/{parent}"),
    )
}

/// jellyfin-web's dialog title: a series, one item or several.
fn heading(items: &[BaseItemDto], text: Translations) -> &'static str {
    match items {
        [item] if item.r#type == BaseItemKind::Series => text.get("HeaderDeleteSeries"),
        [_] => text.get("HeaderDeleteItem"),
        _ => text.get("HeaderDeleteItems"),
    }
}

/// The warning, the items' names and the form.
fn confirm_form(confirmation: Confirmation, text: Translations) -> impl IntoView + use<> {
    let Confirmation {
        items,
        skipped,
        after,
        cancel,
        failed,
    } = confirmation;
    let (warning, button) = match items.as_slice() {
        [item] if item.r#type == BaseItemKind::Series => {
            let episodes = item.recursive_item_count.unwrap_or_default().to_string();
            (
                text.format("ConfirmDeleteSeries", &episodes),
                text.format("DeleteEntireSeries", &episodes),
            )
        }
        [_] => (
            text.get("ConfirmDeleteItem").to_owned(),
            text.get("Delete").to_owned(),
        ),
        _ => (
            text.get("ConfirmDeleteItems").to_owned(),
            text.get("Delete").to_owned(),
        ),
    };
    let failed = failed.then(
        || view! { <p class="settings-hint" role="alert">{text.get("ErrorDeletingItem")}</p> },
    );
    let skipped = (skipped > 0).then(|| {
        view! { <p class="settings-hint">{text.format("FoxdenDeleteSkipped", &skipped.to_string())}</p> }
    });
    let names = items
        .iter()
        .map(|item| view! { <li>{item.name.clone().unwrap_or_default()}</li> })
        .collect_view();
    let hidden = items
        .iter()
        .map(|item| view! { <input type="hidden" name="id" value=item.id.to_string()/> })
        .collect_view();
    view! {
        <form class="settings-form" method="post" action="web/delete">
            {failed}
            <p>{warning}</p>
            <ul>{names}</ul>
            {skipped}
            {hidden}
            <input type="hidden" name="next" value=after/>
            <div class="actions">
                <button class="button danger" type="submit">{button}</button>
                <a class="button secondary" href=cancel>{text.get("ButtonCancel")}</a>
            </div>
        </form>
    }
}

/// `POST /web/delete`: deletes the items one at a time, as jellyfin-web
/// does, then returns to `next`; the page again, saying so, when one
/// cannot be deleted.
pub async fn delete(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let Some(ids) = user_data_change::selected_ids(&form).filter(|ids| !ids.is_empty()) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let next = form.value("next");
    for id in &ids {
        match state.api.delete(&caller, &format!("/Items/{id}")).await {
            Ok(()) => {}
            // A refusal is a 401 ("Unauthorized access"): not a lost
            // sign-in, so the page says it failed.
            Err(ApiFailure::Status(_) | ApiFailure::Unauthorized) => {
                return Ok(again(&caller, &ids, next));
            }
            Err(failure) => return Err(PageError(failure)),
        }
    }
    Ok(Redirect::to(&caller.base().return_to(next)).into_response())
}

/// The page again for `ids`, saying deleting failed (those already
/// deleted drop out of it).
fn again(caller: &Caller, ids: &[&str], next: Option<&str>) -> Response {
    let mut query = form_urlencoded::Serializer::new(String::new());
    for id in ids {
        query.append_pair("id", id);
    }
    if let Some(next) = next {
        query.append_pair("next", next);
    }
    query.append_pair("failed", "1");
    Redirect::to(&caller.base().web(&format!("{PAGE}?{}", query.finish()))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: &str, season: &str) -> BaseItemDto {
        serde_json::from_value(serde_json::json!({
            "Id": id, "Type": "Episode", "SeasonId": season, "ParentId": season,
        }))
        .expect("an item")
    }

    #[test]
    fn deleting_returns_to_next_unless_it_is_gone() {
        let a = "0123456789abcdef0123456789abcdef";
        let season = "fedcba9876543210fedcba9876543210";
        let items = [episode(a, season)];
        assert_eq!(
            return_path(Some("/web/library/x"), &items),
            "/web/library/x"
        );
        let season_page = format!("/web/item/{season}");
        for gone in [
            format!("/web/item/{a}"),
            format!("/web/item/{a}/edit"),
            format!("/web/item/{a}?x=1"),
        ] {
            assert_eq!(return_path(Some(&gone), &items), season_page, "{gone}");
        }
        assert_eq!(return_path(None, &items), season_page);
        assert_eq!(return_path(None, &[]), "/web/");
    }
}
