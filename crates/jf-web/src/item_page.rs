//! An item's page: poster, facts and overview; videos get the player
//! island, folders lead to their contents.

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
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_header::PageHeader;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::video_player::PlaybackTarget;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;

const TICKS_PER_MINUTE: i64 = 600_000_000;
const POSTER_WIDTH: u32 = 400;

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
            <PageHeader/>
            <main class="details">
                <ItemFacts item=item/>
                {target.map(|target| view! { <VideoPlayer target=target/> })}
            </main>
        }
    };
    let page = Page {
        title: &title,
        base: caller.base(),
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
        authorization,
        start_ticks: item
            .user_data
            .as_ref()
            .map_or(0, |data| data.playback_position_ticks),
        item_id: id,
    }
}

/// Poster, name, year, run time, rating, genres and overview.
#[component]
fn ItemFacts(item: BaseItemDto) -> impl IntoView {
    let id = item.id.to_string();
    let poster = item
        .image_tags
        .as_ref()
        .and_then(|tags| tags.get("Primary"))
        .map(|tag| {
            format!("Items/{id}/Images/Primary?fillWidth={POSTER_WIDTH}&quality=90&tag={tag}")
        });
    let mut facts: Vec<String> = Vec::new();
    facts.extend(item.production_year.map(|year| year.to_string()));
    facts.extend(
        item.run_time_ticks
            .map(|ticks| format!("{} min", (ticks + TICKS_PER_MINUTE - 1) / TICKS_PER_MINUTE)),
    );
    facts.extend(item.official_rating.clone());
    let genres = item.genres.clone().unwrap_or_default().join(", ");
    view! {
        <div class="facts">
            {poster.map(|src| view! { <img class="poster" src=src alt=""/> })}
            <div>
                <h1>{item.name.clone().unwrap_or_default()}</h1>
                <p class="muted">{facts.join(" · ")}</p>
                <p class="muted">{genres}</p>
                <p>{item.overview.unwrap_or_default()}</p>
            </div>
        </div>
    }
}
