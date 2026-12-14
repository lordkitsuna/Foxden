//! `SelectionBar`: the "Select" button and the bar of a selection of
//! cards (`MultiSelect`): the count, "Select all", "Mark played", "Mark
//! unplayed", in a SyncPlay group "Play next" and "Add to play queue",
//! and a close button. The buttons post the selected ids in place (to
//! `/web/items/played`, or `/web/items/queue`), returning to `next`.
//! Hidden until the selection starts (without script there is none).

use leptos::prelude::*;

use crate::item_menu::InGroup;
use crate::multi_select::MultiSelect;
use crate::translations::Translations;

/// The selection's controls; the page returns to `next` after a mark.
#[component]
pub fn SelectionBar(next: String) -> impl IntoView {
    let text = expect_context::<Translations>();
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
            <MultiSelect/>
        </form>
    }
}
