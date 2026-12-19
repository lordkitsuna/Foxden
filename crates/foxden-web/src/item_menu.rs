//! `ItemMenu` and `ItemMenuButton`: the "⋯" menu of a card. One menu
//! serves every card of the page: a card's button names its item and
//! what it offers (`data-menu-*`), and the page script (navigation.js)
//! points the menu's forms and links at it, and hides the entries it
//! lacks (`data-menu-need`), before the menu opens beside the button. It
//! offers, for videos (series and seasons as their episodes), "Play next"
//! and "Add to play queue" in the browser's SyncPlay group, or "Watch
//! together" outside one; for any item the played and favourite marks
//! (sent in place, returning to the page); and as jellyfin-web's card
//! menu, add to a collection or playlist, download, delete and refresh
//! metadata (the pages of the item page's menu, `MoreMenu`). Without
//! script the buttons stay hidden (the item's page has the same
//! actions).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::item_more_menu;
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

/// What the user may do beyond their own marks (from the shell; the
/// page's context, for the selection bar).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MenuRights {
    /// Add to collections (`EnableCollectionManagement`).
    pub collections: bool,
    /// Delete somewhere (the cards ask each item's `CanDelete`).
    pub delete: bool,
    /// Refresh metadata (administrators).
    pub refresh: bool,
}

impl MenuRights {
    /// The page's, or none when it gave none.
    #[must_use]
    pub fn current() -> Self {
        use_context::<Self>().unwrap_or_default()
    }
}

/// The shared menu, once per page.
#[component]
pub fn ItemMenu(rights: MenuRights) -> impl IntoView {
    let text = expect_context::<Translations>();
    let group = if InGroup::current().0 {
        view! {
            <form method="post" action="web/items/queue" data-in-place="" data-menu-need="video">
                <input type="hidden" name="id" data-menu-field="id"/>
                <input type="hidden" name="next" data-menu-field="next"/>
                <button class="menu-item" type="submit" name="mode" value="next">{text.get("PlayNext")}</button>
                <button class="menu-item" type="submit" name="mode" value="add">{text.get("AddToPlayQueue")}</button>
            </form>
        }
        .into_any()
    } else {
        view! {
            <form method="post" data-menu-action="web/item/{id}/together" data-menu-need="video" data-reload="">
                <button class="menu-item" type="submit">{text.get("FoxdenWatchTogether")}</button>
            </form>
        }
        .into_any()
    };
    // The pages of the item page's menu, opened for the card's item.
    let page = |action: &'static str, need: &'static str, label: &'static str| {
        view! {
            <form method="get" action=action data-menu-need=need>
                <input type="hidden" name="id" data-menu-field="id"/>
                <input type="hidden" name="next" data-menu-field="next"/>
                <button class="menu-item" type="submit">{label}</button>
            </form>
        }
    };
    let collection = rights.collections.then(|| {
        page(
            "web/add/collection",
            "collection",
            text.get("AddToCollection"),
        )
    });
    let refresh = rights
        .refresh
        .then(|| page("web/refresh", "refresh", text.get("RefreshMetadata")));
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
            {collection}
            {page("web/add/playlist", "playlist", text.get("AddToPlaylist"))}
            <a class="menu-item" data-menu-href="web/item/{id}/download" download="" data-menu-need="download">{text.get("Download")}</a>
            {page("web/delete", "delete", text.get("Delete"))}
            {refresh}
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
    let offers = |yes: bool| yes.then_some("");
    let video = offers(is_group_playable(&item));
    let collection = offers(item_more_menu::supports_collections(&item));
    let playlist = offers(item_more_menu::supports_playlists(&item));
    let download = offers(item.can_download == Some(true));
    let delete = offers(item.can_delete == Some(true));
    let refresh = offers(!item_more_menu::is_live(&item));
    Some(view! {
        <button class="icon-button card-more" type="button" popovertarget=MENU_ID aria-label=text.get("ButtonMore")
            data-menu-id=item.id.to_string() data-menu-played=played data-menu-favorite=favorite data-menu-video=video
            data-menu-collection=collection data-menu-playlist=playlist data-menu-download=download
            data-menu-delete=delete data-menu-refresh=refresh>
            <Icon name=IconName::More/>
        </button>
    })
}
