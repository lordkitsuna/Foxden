//! `ItemActions`: the buttons under an item's name: play (or resume),
//! watch together (in a SyncPlay group, with a menu queueing it there),
//! played and favourite. The marks are small POST forms
//! (`user_data_change`), so they work without script; the page script
//! sends them in place (`data-in-place`).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use leptos::prelude::*;

use crate::icon::Icon;
use crate::icon::IconName;
use crate::item_menu::InGroup;
use crate::track_list::QueueMenu;
use crate::translations::Translations;

/// What the buttons show for one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionState {
    id: String,
    /// Whether the page has a player to start, and from where.
    play: Option<PlayStart>,
    /// The played mark, where the item can carry one.
    played: Option<bool>,
    /// The favourite mark, where the item can carry one.
    favorite: Option<bool>,
    /// The music player's entries for "Play" (JSON, ADR 0035).
    music_queue: Option<String>,
    /// "Watch together" (SyncPlay) is offered: a video, season or series.
    together: bool,
    /// "Listen together" is offered: music the page plays.
    listen: bool,
    /// "Edit metadata" is offered (administrators).
    edit: bool,
}

/// Where the play button starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayStart {
    Beginning,
    Resume,
}

impl ActionState {
    /// The buttons for `item`, whose page has a player when `has_player`
    /// (jellyfin-web's `canMarkPlayed` and `canRate` decide the marks).
    pub fn from_item(item: &BaseItemDto, has_player: bool) -> Self {
        let data = item.user_data.as_ref();
        let play = has_player.then(|| {
            if data.is_some_and(|data| data.playback_position_ticks > 0) {
                PlayStart::Resume
            } else {
                PlayStart::Beginning
            }
        });
        Self {
            id: item.id.to_string(),
            play,
            played: data
                .filter(|_| can_mark_played(item))
                .map(|data| data.played),
            favorite: data.map(|data| data.is_favorite),
            music_queue: None,
            listen: false,
            edit: false,
            together: (has_player && item.media_type == MediaType::Video)
                || matches!(item.r#type, BaseItemKind::Series | BaseItemKind::Season),
        }
    }

    /// The same, offering the metadata editor.
    #[must_use]
    pub fn with_editor(mut self) -> Self {
        self.edit = true;
        self
    }

    /// The same, playing `queue` (JSON entries) in the music player.
    #[must_use]
    pub fn with_music_queue(mut self, queue: String) -> Self {
        self.music_queue = Some(queue);
        self.listen = true;
        self
    }
}

/// jellyfin-web's `itemHelper.canMarkPlayed`.
fn can_mark_played(item: &BaseItemDto) -> bool {
    let playable = match item.media_type {
        MediaType::Video => item.r#type != BaseItemKind::TvChannel,
        MediaType::Audio => item.r#type == BaseItemKind::AudioBook,
        _ => false,
    };
    item.r#type != BaseItemKind::Program
        && (playable
            || matches!(
                item.r#type,
                BaseItemKind::Series | BaseItemKind::Season | BaseItemKind::BoxSet
            )
            || item.media_type == MediaType::Book)
}

/// The action row.
#[component]
pub fn ItemActions(state: ActionState) -> impl IntoView {
    let text = expect_context::<Translations>();
    let play = state.play.map(|start| {
        let label = match start {
            PlayStart::Beginning => text.get("Play"),
            PlayStart::Resume => text.get("ButtonResume"),
        };
        let href = format!("web/item/{}#player", state.id);
        // jellyfin-web's "replay" button beside "resume".
        let over = (start == PlayStart::Resume).then(|| {
            view! {
                <a class="button secondary play-over" href=href.clone() data-play-over="">
                    {text.get("PlayFromBeginning")}
                </a>
            }
        });
        view! {
            <a class="button play" href=href.clone() data-play="">
                <Icon name=IconName::Play/>
                {label}
            </a>
            {over}
        }
    });
    // Play comes first on every page; the queue menu follows the
    // group's button.
    let music_play = state.music_queue.clone().map(|queue| {
        view! {
            <button class="button play" type="button" data-music-play=queue>
                <Icon name=IconName::Play/>
                {text.get("Play")}
            </button>
        }
    });
    let music_menu = state.music_queue.map(|queue| {
        view! { <QueueMenu id="item-queue-menu".to_owned() index=None queue=Some(queue)/> }
    });
    let played = state.played.map(|played| {
        let title = if played {
            text.get("Played")
        } else {
            text.get("MarkPlayed")
        };
        view! {
            <MarkForm action=format!("web/item/{}/played", state.id) on=played title=title icon=IconName::Check/>
        }
    });
    let favorite = state.favorite.map(|favorite| {
        let title = if favorite {
            text.get("Favorite")
        } else {
            text.get("AddToFavorites")
        };
        view! {
            <MarkForm action=format!("web/item/{}/favorite", state.id) on=favorite title=title icon=IconName::Heart/>
        }
    });
    let together = (state.together || state.listen).then(|| {
        let label = if state.listen {
            text.get("FoxdenListenTogether")
        } else {
            text.get("FoxdenWatchTogether")
        };
        view! {
            <form method="post" action=format!("web/item/{}/together", state.id)>
                <button class="button secondary" type="submit">
                    <Icon name=IconName::Group/>
                    {label}
                </button>
            </form>
        }
    });
    // In a group, a video can also join its queue (the menu works
    // without script: the item is known here).
    let group_queue = (state.together && InGroup::current().0).then(|| {
        let next = format!("/web/item/{}", state.id);
        view! {
            <button class="round-button" type="button" popovertarget="item-queue-menu" title=text.get("ButtonMore") aria-label=text.get("ButtonMore")>
                <Icon name=IconName::More/>
            </button>
            <div class="menu card-menu" id="item-queue-menu" popover="auto">
                <form method="post" action="web/items/queue" data-in-place="">
                    <input type="hidden" name="id" value=state.id.clone()/>
                    <input type="hidden" name="next" value=next/>
                    <button class="menu-item" type="submit" name="mode" value="next">{text.get("PlayNext")}</button>
                    <button class="menu-item" type="submit" name="mode" value="add">{text.get("AddToPlayQueue")}</button>
                </form>
            </div>
        }
    });
    let editor = state.edit.then(|| {
        let title = text.get("EditMetadata");
        view! {
            <a class="round-button" href=format!("web/item/{}/edit", state.id) title=title aria-label=title>
                <Icon name=IconName::Edit/>
            </a>
        }
    });
    view! { <div class="actions">{play} {music_play} {together} {group_queue} {music_menu} {played} {favorite} {editor}</div> }
}

/// A round toggle that posts the opposite of `on` to `action`, then
/// returns to `next` (a path below `/web/`; else the item's page).
#[component]
pub fn MarkForm(
    action: String,
    on: bool,
    title: &'static str,
    icon: IconName,
    #[prop(optional_no_strip)] next: Option<String>,
) -> impl IntoView {
    let pressed = if on { "true" } else { "false" };
    let value = if on { "false" } else { "true" };
    view! {
        <form method="post" action=action data-in-place="">
            <input type="hidden" name="value" value=value/>
            {next.map(|next| view! { <input type="hidden" name="next" value=next/> })}
            <button class="round-button" type="submit" title=title aria-label=title aria-pressed=pressed>
                <Icon name=icon/>
            </button>
        </form>
    }
}
