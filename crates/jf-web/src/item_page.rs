//! An item's page: the hero (backdrop, poster, facts, overview); videos
//! get the player island, folders lead to their contents.

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::enums::MediaType;
use jf_model::generated::objects::BaseItemDto;
use leptos::prelude::*;
use uuid::Uuid;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::browser_api::BrowserApi;
use crate::caller::Caller;
use crate::item_hero::ItemHero;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::video_player::PlaybackTarget;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;

/// `GET /web/item/{id}`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let shell = ShellData::load(&state.api, &caller).await?;
    let shell = shell.in_section(Section::Other);
    let item: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    if item.is_folder == Some(true) {
        return Ok(Redirect::to(&caller.base().web(&format!("library/{id}"))).into_response());
    }
    let target = (item.media_type == MediaType::Video)
        .then(|| {
            caller
                .token()
                .map(|token| playback_target(&item, token, caller.authorization()))
        })
        .flatten();
    let hydration = if target.is_some() {
        Hydration::Islands
    } else {
        Hydration::None
    };
    let title = item.name.clone().unwrap_or_default();
    let body = move || {
        view! {
            <AppShell shell=shell>
                <ItemHero item=item/>
                {target.map(|target| view! { <div class="player-wrap"><VideoPlayer target=target/></div> })}
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration,
    };
    Ok(page_shell::render(page, body))
}

/// What the player island needs for `item`.
fn playback_target(item: &BaseItemDto, token: &str, authorization: String) -> PlaybackTarget {
    let id = item.id.to_string();
    PlaybackTarget {
        stream_url: format!("Videos/{id}/stream?static=true&mediaSourceId={id}&api_key={token}"),
        play_session_id: Uuid::new_v4().simple().to_string(),
        api: BrowserApi::new(authorization),
        start_ticks: item
            .user_data
            .as_ref()
            .map_or(0, |data| data.playback_position_ticks),
        item_id: id,
    }
}
