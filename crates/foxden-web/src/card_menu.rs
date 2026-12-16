//! `CardMenu`: the "⋯" menu of a Continue Watching or Next Up card:
//! "Mark played", and "Stop tracking this series" (an episode's series)
//! or "Remove from Continue Watching" (anything else), the user's
//! "stop tracking" mark of ADR 0026, undone by playing it again. Plain
//! forms posted in place, so the home page comes back with Next Up
//! already on the following episode.

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::translations::Translations;

/// The menu of `item`'s card; the forms return to `next`.
#[component]
pub fn CardMenu(item: BaseItemDto, next: &'static str) -> impl IntoView {
    let text = expect_context::<Translations>();
    let id = format!("card-menu-{}", item.id);
    let (hidden_id, hide_label) = match item.series_id {
        Some(series) if item.r#type == BaseItemKind::Episode => {
            (series.to_string(), text.get("FoxdenStopTrackingSeries"))
        }
        _ => (
            item.id.to_string(),
            text.get("FoxdenRemoveFromContinueWatching"),
        ),
    };
    view! {
        <button class="icon-button card-more" type="button" popovertarget=id.clone() aria-label=text.get("ButtonMore")>
            <Icon name=IconName::More/>
        </button>
        <div class="menu card-menu" id=id popover="auto">
            <form method="post" action=format!("web/item/{}/played", item.id) data-in-place="">
                <input type="hidden" name="value" value="true"/>
                <input type="hidden" name="next" value=next/>
                <button class="menu-item" type="submit">{text.get("MarkPlayed")}</button>
            </form>
            <form method="post" action=format!("web/item/{hidden_id}/hidden") data-in-place="">
                <input type="hidden" name="value" value="true"/>
                <input type="hidden" name="next" value=next/>
                <button class="menu-item" type="submit">{hide_label}</button>
            </form>
        </div>
    }
}
