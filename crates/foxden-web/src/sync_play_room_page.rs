//! The SyncPlay room (`/web/syncplay/room/{id}`): where a group member
//! watches the group's video entries. The player stays in the page at
//! a theatre size instead of filling the window; beside it the group
//! (members, guest links, leave), under it the group's queue. The bar
//! opens an entry's room as the group moves on; a browser in no group
//! goes to the item's page.

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::GroupInfoDto;
use leptos::prelude::*;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::asset;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::playback_target;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::sync_play_page;
use crate::sync_play_page::GuestLink;
use crate::sync_play_page::GuestLinks;
use crate::sync_play_room::RoomLabels;
use crate::sync_play_room::RoomTarget;
use crate::sync_play_room::SyncPlayRoom;
use crate::translations::Translations;
use crate::user_data_change;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;

/// The element the side bar's forms replace (`data-part`).
pub const LINKS_PART: &str = "room-links";

/// `GET /web/syncplay/room/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !user_data_change::is_item_id(&id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let item_page = caller.base().web(&format!("item/{id}"));
    let (Some(group_id), Some(token)) = (caller.sync_play_group(), caller.token()) else {
        return Ok(Redirect::to(&item_page).into_response());
    };
    // The calls that need nothing from each other run together: the
    // shell with the item, then the player's target (it takes the
    // shell's settings) with the groups and the guest links.
    let item_path = format!("/Items/{id}");
    let (shell, item) = futures_util::join!(
        ShellData::load(&state.api, &caller),
        state.api.get::<BaseItemDto>(&caller, &item_path),
    );
    let shell = shell?.in_section(Section::Other);
    let item = item?;
    if item.media_type != MediaType::Video {
        return Ok(Redirect::to(&item_page).into_response());
    }
    let (target, groups, links) = futures_util::join!(
        playback_target::load(
            &state.api,
            &caller,
            &item,
            token,
            shell.user_id.clone(),
            None,
            shell.settings.clone(),
        ),
        state
            .api
            .get::<Vec<GroupInfoDto>>(&caller, "/SyncPlay/List"),
        state
            .api
            .get::<Vec<GuestLink>>(&caller, "/foxden/SyncPlay/GuestLinks"),
    );
    let (target, groups, links) = (target?, groups?, links.ok());
    let group_id = group_id.replace('-', "");
    let group = groups
        .into_iter()
        .find(|group| group.group_id.to_string().replace('-', "") == group_id);
    let Some(group) = group else {
        // The group ended: the bar finds out and leaves.
        return Ok(Redirect::to(&item_page).into_response());
    };
    let text = caller.translations();
    let room = RoomTarget {
        api: BrowserApi::new(caller.authorization()),
        user_id: shell.user_id.clone(),
        group_name: group.group_name.clone(),
        editable: true,
        leave_action: "web/syncplay/leave".to_owned(),
        members: group.participants,
        icons: asset::ICONS.href(),
        labels: room_labels(text),
    };
    let origin = sync_play_page::origin(&caller);
    let back = format!("syncplay/room/{id}");
    let title = item.name.clone().unwrap_or_default();
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let links = links.clone().map(|links| {
            view! { <GuestLinks links=links origin=origin.clone() text=text back=Some(back.clone())/> }
        });
        view! {
            <AppShell shell=shell>
                <div class="room">
                    <div class="player-wrap" id="player"><VideoPlayer target=target/></div>
                    <SyncPlayRoom target=room>
                        <div id=LINKS_PART>{links}</div>
                    </SyncPlayRoom>
                </div>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::needed_by(true),
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The room's words in `text`'s language.
pub fn room_labels(text: Translations) -> RoomLabels {
    let label = |key: &'static str| text.get(key).to_owned();
    RoomLabels {
        title: label("ButtonSyncPlay"),
        leave: label("LabelSyncPlayLeaveGroup"),
        members: label("FoxdenSyncPlayWatching"),
        queue: label("FoxdenSyncPlayQueue"),
        empty: label("FoxdenSyncPlayQueueEmpty"),
        play: label("Play"),
        remove: label("ButtonRemove"),
        up: label("Up"),
        down: label("Down"),
        shuffle: label("Shuffle"),
        repeat: label("Repeat"),
        repeat_all: label("RepeatAll"),
        repeat_one: label("RepeatOne"),
        minutes: label("FoxdenMinutes"),
    }
}
