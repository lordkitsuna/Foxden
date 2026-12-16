//! `ItemMenu` and `ItemMenuButton`: the "⋯" menu of a card. One menu
//! serves every card of the page: a card's button names its item
//! (`data-menu-*`), and the page script (navigation.js) points the
//! menu's forms at it before the menu opens beside the button. It
//! offers, for videos (series and seasons as their episodes), "Play next"
//! and "Add to play queue" in the browser's SyncPlay group, or "Watch
//! together" outside one; and for any item the played and favourite
//! marks. The forms are sent in place, returning to the page. Without
//! script the buttons stay hidden (the item's page has the same
//! actions).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::translations::Translations;

/// The menu's element id.
const MENU_ID: &str = "item-menu";

/// Whether the browser is in a SyncPlay group (a page's context).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InGroup(pub bool);

impl InGroup {
    /// The page's, or not in a group when it gave none.
    #[must_use]
    pub fn current() -> Self {
        use_context::<Self>().unwrap_or_default()
    }
}

/// Whether the group can play `item`: a video, or a series or season
/// (their episodes).
#[must_use]
pub fn is_group_playable(item: &BaseItemDto) -> bool {
    (item.media_type == MediaType::Video && item.r#type != BaseItemKind::TvChannel)
        || matches!(item.r#type, BaseItemKind::Series | BaseItemKind::Season)
}

/// The shared menu, once per page.
#[component]
pub fn ItemMenu() -> impl IntoView {
    let text = expect_context::<Translations>();
    let group = if InGroup::current().0 {
        view! {
            <form method="post" action="web/items/queue" data-in-place="" data-menu-video="">
                <input type="hidden" name="id" data-menu-field="id"/>
                <input type="hidden" name="next" data-menu-field="next"/>
                <button class="menu-item" type="submit" name="mode" value="next">{text.get("PlayNext")}</button>
                <button class="menu-item" type="submit" name="mode" value="add">{text.get("AddToPlayQueue")}</button>
            </form>
        }
        .into_any()
    } else {
        view! {
            <form method="post" data-menu-action="web/item/{id}/together" data-menu-video="">
                <button class="menu-item" type="submit">{text.get("FoxdenWatchTogether")}</button>
            </form>
        }
        .into_any()
    };
    view! {
        <div class="menu card-menu" id=MENU_ID popover="auto">
            {group}
            <form method="post" data-menu-action="web/item/{id}/played" data-in-place="" data-menu-played="">
                <input type="hidden" name="value" data-menu-field="value"/>
                <input type="hidden" name="next" data-menu-field="next"/>
                <button class="menu-item" type="submit" data-label-on=text.get("MarkUnplayed") data-label-off=text.get("MarkPlayed")></button>
            </form>
            <form method="post" data-menu-action="web/item/{id}/favorite" data-in-place="" data-menu-favorite="">
                <input type="hidden" name="value" data-menu-field="value"/>
                <input type="hidden" name="next" data-menu-field="next"/>
                <button class="menu-item" type="submit" data-label-on=text.get("FoxdenRemoveFromFavorites") data-label-off=text.get("AddToFavorites")></button>
            </form>
        </div>
    }
}

/// A card's "⋯" button for `item`, opening the shared menu; nothing for
/// items without user data (no marks to set).
#[component]
pub fn ItemMenuButton(item: BaseItemDto) -> impl IntoView {
    let text = expect_context::<Translations>();
    let data = item.user_data.as_ref()?;
    let flag = |on: bool| if on { "true" } else { "false" };
    let played = flag(data.played);
    let favorite = flag(data.is_favorite);
    let video = is_group_playable(&item).then_some("");
    Some(view! {
        <button class="icon-button card-more" type="button" popovertarget=MENU_ID aria-label=text.get("ButtonMore")
            data-menu-id=item.id.to_string() data-menu-played=played data-menu-favorite=favorite data-menu-video=video>
            <Icon name=IconName::More/>
        </button>
    })
}
