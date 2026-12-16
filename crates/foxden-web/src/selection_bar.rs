//! `SelectionBar`: the "Select" button and the bar of a selection of
//! cards (`MultiSelect`): the count, "Select all", "Mark played", "Mark
//! unplayed", in a SyncPlay group "Play next" and "Add to play queue",
//! as jellyfin-web's selection menu "Add to collection", "Add to
//! playlist", "Delete" and "Refresh metadata" where the user may, and a
//! close button. The marks and queue buttons post the selected ids in
//! place (to `/web/items/played`, or `/web/items/queue`), returning to
//! `next`; the others open their pages with them (`/web/add/...`,
//! `/web/delete`, `/web/refresh`). Hidden until the selection starts
//! (without script there is none).

use leptos::prelude::*;

use crate::item_menu::InGroup;
use crate::item_menu::MenuRights;
use crate::multi_select::MultiSelect;
use crate::translations::Translations;

/// The selection's controls; the page returns to `next` after a mark.
#[component]
pub fn SelectionBar(next: String) -> impl IntoView {
    let text = expect_context::<Translations>();
    let rights = MenuRights::current();
    // Opens a page for the selected items (the ids join the form).
    let page = |action: &'static str, label: &'static str| {
        view! { <button class="button secondary" type="submit" formmethod="get" formaction=action>{label}</button> }
    };
    view! {
        <button class="button secondary select-start" type="button" data-select-start="">
            {text.get("Select")}
        </button>
        <form class="selection-bar" method="post" action="web/items/played" data-in-place="" hidden>
            <input type="hidden" name="next" value=next/>
            <button class="icon-button" type="button" data-select-close="" aria-label=text.get("ButtonClose")>
                "✕"
            </button>
            <span class="selection-count" aria-live="polite">"0"</span>
            <button class="button secondary" type="button" data-select-all="">{text.get("SelectAll")}</button>
            <button class="button" type="submit" name="value" value="true">{text.get("MarkPlayed")}</button>
            <button class="button" type="submit" name="value" value="false">{text.get("MarkUnplayed")}</button>
            {InGroup::current().0.then(|| view! {
                <button class="button" type="submit" formaction="web/items/queue" name="mode" value="next">{text.get("PlayNext")}</button>
                <button class="button" type="submit" formaction="web/items/queue" name="mode" value="add">{text.get("AddToPlayQueue")}</button>
            })}
            {rights.collections.then(|| page("web/add/collection", text.get("AddToCollection")))}
            {page("web/add/playlist", text.get("AddToPlaylist"))}
            {rights.delete.then(|| page("web/delete", text.get("Delete")))}
            {rights.refresh.then(|| page("web/refresh", text.get("RefreshMetadata")))}
            <MultiSelect/>
        </form>
    }
}
