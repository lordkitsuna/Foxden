//! A guest's pages (P21.5, ADR 0066): the link's page, where someone
//! without an account comes in under a name; the group's page, where the
//! SyncPlay bar follows the group (tracks play in the music bar); an
//! item's player page, which the bar opens for each video; and leaving.
//! The guest's token reaches only its group's queue, so these pages ask
//! the API for nothing else.

use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::GroupInfoDto;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiFailure;
use crate::app_shell::GuestShell;
use crate::asset;
use crate::browser_api::BrowserApi;
use crate::caller;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::playback_target;
use crate::posted_form::PostedForm;
use crate::shell_data::ShellData;
use crate::spoiler_protection::SpoilerProtection;
use crate::sync_play_bar::SYNC_PLAY_COOKIE;
use crate::sync_play_room::RoomTarget;
use crate::sync_play_room::SyncPlayRoom;
use crate::sync_play_room_page;
use crate::user_data_change;
use crate::video_player::VideoPlayer;
use crate::web_state::WebState;

/// The guest's cookies last as long as a link can.
const COOKIE_SECONDS: u32 = 7 * 86_400;

/// A link as a guest sees it (`GET /foxden/SyncPlay/GuestLinks/{code}`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LinkInfo {
    group_name: String,
    control: bool,
    is_full: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct NewGuest {
    name: String,
}

/// A guest's access (`POST /foxden/SyncPlay/GuestLinks/{code}/Guests`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GuestAccess {
    access_token: String,
    group_id: String,
    device_id: String,
}

/// What the link's page says above or instead of its form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkState {
    Open,
    Full,
    Ended,
}

/// `GET /web/guest/{code}`.
pub async fn show(
    State(state): State<WebState>,
    Path(code): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    link_page(&state, &caller, &code).await
}

/// `POST /web/guest/{code}` (`name`): comes in, and on to the group.
pub async fn come_in(
    State(state): State<WebState>,
    Path(code): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    if !is_code(&code) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let Some(name) = PostedForm::parse(&body).text("name") else {
        return link_page(&state, &caller, &code).await;
    };
    let path = format!("/foxden/SyncPlay/GuestLinks/{code}/Guests");
    let anonymous = caller.without_token();
    let access: GuestAccess = match state.api.post(&anonymous, &path, &NewGuest { name }).await {
        Ok(access) => access,
        Err(ApiFailure::Status(
            StatusCode::NOT_FOUND | StatusCode::CONFLICT | StatusCode::BAD_REQUEST,
        )) => return link_page(&state, &caller, &code).await,
        Err(failure) => return Err(failure.into()),
    };
    // The guest's cookies replace a signed-in browser's: its session ends
    // too, rather than staying signed in with nothing left to use it.
    if caller.token().is_some()
        && let Err(failure) = state.api.post_empty(&caller, "/Sessions/Logout").await
    {
        tracing::debug!("Signing out before joining as a guest: {failure}");
    }
    let mut response = Redirect::to(&caller.base().web("guest/watch")).into_response();
    let cookies = [
        caller::cookie_header(
            &caller,
            caller::TOKEN_COOKIE,
            &access.access_token,
            COOKIE_SECONDS,
        ),
        caller::cookie_header(
            &caller,
            caller::DEVICE_COOKIE,
            &access.device_id,
            COOKIE_SECONDS,
        ),
        caller::cookie_header(&caller, caller::GUEST_COOKIE, "1", COOKIE_SECONDS),
    ];
    for value in cookies {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    let group = caller::cookie_text(&caller, SYNC_PLAY_COOKIE, &access.group_id, COOKIE_SECONDS);
    if let Ok(value) = HeaderValue::from_str(&group) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    Ok(response)
}

/// The link's page: the group's name, what guests may do, and the name
/// form; or why it cannot be used.
async fn link_page(state: &WebState, caller: &Caller, code: &str) -> Result<Response, PageError> {
    let found = if is_code(code) {
        let path = format!("/foxden/SyncPlay/GuestLinks/{code}");
        match state
            .api
            .get::<LinkInfo>(&caller.without_token(), &path)
            .await
        {
            Ok(info) => Some(info),
            Err(ApiFailure::Status(StatusCode::NOT_FOUND)) => None,
            Err(failure) => return Err(failure.into()),
        }
    } else {
        None
    };
    let link_state = match &found {
        Some(info) if info.is_full => LinkState::Full,
        Some(_) => LinkState::Open,
        None => LinkState::Ended,
    };
    let text = caller.translations();
    let title = found.as_ref().map_or_else(
        || text.get("FoxdenGuestLinkEnded").to_owned(),
        |info| text.format("FoxdenGuestInvite", &info.group_name),
    );
    let control = found.as_ref().is_some_and(|info| info.control);
    let action = format!("web/guest/{code}");
    let heading = title.clone();
    let body = move || {
        let content = match link_state {
            LinkState::Open => {
                let rights = if control {
                    "FoxdenGuestControls"
                } else {
                    "FoxdenGuestWatchAlong"
                };
                view! {
                    <p class="muted">{text.get(rights)}</p>
                    <form method="post" action=action.clone() data-reload="">
                        <label class="field">
                            {text.get("LabelName")}
                            <input name="name" maxlength="32" autocomplete="nickname" required=true autofocus=true/>
                        </label>
                        <button class="button" type="submit">{text.get("FoxdenJoin")}</button>
                    </form>
                }
                .into_any()
            }
            LinkState::Full => {
                view! { <p class="error">{text.get("FoxdenGuestLinkFull")}</p> }.into_any()
            }
            LinkState::Ended => ().into_any(),
        };
        view! { <BarePage heading=heading.clone()>{content}</BarePage> }
    };
    let page = Page {
        title: &title,
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    Ok(page_shell::render(page, body))
}

/// `GET /web/guest/watch`: the group's page, while the bar waits for
/// something to play.
pub async fn watch(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    let Some(group_id) = guest_group(&caller) else {
        return Ok(to_farewell(&caller));
    };
    let group = match state
        .api
        .get::<GroupInfoDto>(&caller, &format!("/SyncPlay/{group_id}"))
        .await
    {
        Ok(group) => group,
        Err(ApiFailure::Unauthorized | ApiFailure::Status(StatusCode::NOT_FOUND)) => {
            return Ok(to_farewell(&caller));
        }
        Err(failure) => return Err(failure.into()),
    };
    let text = caller.translations();
    let shell = ShellData::guest(&caller);
    let title = group.group_name.clone();
    let body = move || {
        view! {
            <GuestShell shell=shell>
                <h1 class="page-title">{group.group_name}</h1>
                <p class="muted">{text.get("FoxdenGuestWaiting")}</p>
            </GuestShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    Ok(page_shell::render(page, body))
}

/// `GET /web/guest/item/{id}`: a video of the queue in the group's room
/// (its player following the group, the members, the queue to read);
/// tracks play in the music bar instead.
pub async fn item(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    let (Some(group_id), Some(token)) = (guest_group(&caller), caller.token()) else {
        return Ok(to_farewell(&caller));
    };
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let item: BaseItemDto = match state.api.get(&caller, &format!("/Items/{id}")).await {
        Ok(item) => item,
        // No longer in the queue, or the link ended.
        Err(ApiFailure::Unauthorized | ApiFailure::Status(StatusCode::FORBIDDEN)) => {
            return Ok(Redirect::to(&caller.base().web("guest/watch")).into_response());
        }
        Err(failure) => return Err(failure.into()),
    };
    if item.media_type != MediaType::Video {
        return Ok(Redirect::to(&caller.base().web("guest/watch")).into_response());
    }
    let target = playback_target::load_guest(&state.api, &caller, &item, token).await?;
    let group = match state
        .api
        .get::<GroupInfoDto>(&caller, &format!("/SyncPlay/{group_id}"))
        .await
    {
        Ok(group) => group,
        Err(ApiFailure::Unauthorized | ApiFailure::Status(StatusCode::NOT_FOUND)) => {
            return Ok(to_farewell(&caller));
        }
        Err(failure) => return Err(failure.into()),
    };
    let room = RoomTarget {
        api: BrowserApi::new(caller.authorization()),
        user_id: String::new(),
        group_name: group.group_name,
        editable: false,
        leave_action: "web/guest/leave".to_owned(),
        members: group.participants,
        icons: asset::ICONS.href(),
        labels: sync_play_room_page::room_labels(caller.translations()),
    };
    let shell = ShellData::guest(&caller);
    let title = target.title.clone();
    let body = move || {
        view! {
            <GuestShell shell=shell>
                <div class="room">
                    <div class="player-wrap" id="player"><VideoPlayer target=target/></div>
                    // A guest has no links to share.
                    <SyncPlayRoom target=room>""</SyncPlayRoom>
                </div>
            </GuestShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::Islands,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    Ok(page_shell::render(page, body))
}

/// `POST /web/guest/leave`: leaves the group (the pass ends with it).
pub async fn leave(State(state): State<WebState>, caller: Caller) -> Result<Response, PageError> {
    if caller.is_guest() {
        match state.api.post_empty(&caller, "/SyncPlay/Leave").await {
            Ok(()) | Err(ApiFailure::Unauthorized | ApiFailure::Status(StatusCode::FORBIDDEN)) => {}
            Err(failure) => return Err(failure.into()),
        }
    }
    Ok(to_farewell(&caller))
}

/// `GET /web/guest/left`: the farewell; the guest's cookies go.
pub async fn left(State(state): State<WebState>, caller: Caller) -> Response {
    let text = caller.translations();
    let heading = text.get("FoxdenGuestLeft").to_owned();
    let body = move || view! { <BarePage heading=heading.clone()/> };
    let page = Page {
        title: text.get("FoxdenGuestLeft"),
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers: SpoilerProtection::default(),
        display: DisplayChoices::default(),
    };
    let mut response = page_shell::render(page, body);
    if caller.is_guest() {
        forget_guest(&caller, &mut response);
    }
    response
}

/// To the farewell, the guest's cookies gone.
fn to_farewell(caller: &Caller) -> Response {
    let mut response = Redirect::to(&caller.base().web("guest/left")).into_response();
    if caller.is_guest() {
        forget_guest(caller, &mut response);
    }
    response
}

/// Clears the guest's token, mark and group.
fn forget_guest(caller: &Caller, response: &mut Response) {
    for name in [caller::TOKEN_COOKIE, caller::GUEST_COOKIE] {
        response.headers_mut().append(
            header::SET_COOKIE,
            caller::cookie_header(caller, name, "", 0),
        );
    }
    let group = caller::cookie_text(caller, SYNC_PLAY_COOKIE, "", 0);
    if let Ok(value) = HeaderValue::from_str(&group) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}

/// The group of a guest browser.
fn guest_group(caller: &Caller) -> Option<&str> {
    caller
        .is_guest()
        .then(|| caller.sync_play_group())
        .flatten()
}

/// Whether `code` looks like a link's code (32 hexadecimal digits).
fn is_code(code: &str) -> bool {
    code.len() == 32 && code.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A page without the app's frame, as the sign-in page.
#[component]
fn BarePage(heading: String, #[prop(optional)] children: Option<Children>) -> impl IntoView {
    view! {
        <div class="login-page">
            <div class="login">
                <span class="brand">
                    <img src=asset::LOGO.href() alt=""/>
                    <span>"Foxden"</span>
                </span>
                <h1>{heading}</h1>
                {children.map(|children| children())}
            </div>
        </div>
    }
}
