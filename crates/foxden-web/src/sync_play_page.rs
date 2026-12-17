//! The SyncPlay page (`/web/syncplay`, P21.3b): the groups the user may
//! join, one to create, and the browser's own group with Leave; and
//! "Watch together" on items. The forms only call the API as the
//! browser's session and set or clear the group cookie: the SyncPlay bar
//! (`SyncPlayBar`), on every page while the cookie names a group, joins
//! it over the WebSocket and follows it.

use axum::extract::Path;
use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::GroupStateType;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::GroupInfoDto;
use foxden_model::generated::objects::UserDto;
use leptos::prelude::*;
use serde::Deserialize;
use serde::Serialize;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller;
use crate::caller::Caller;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::sync_play_bar::SYNC_PLAY_COOKIE;
use crate::sync_play_room_page;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// The cookie lasts as long as a group can (a day; the bar clears it
/// sooner when the group ends).
const COOKIE_SECONDS: u32 = 86_400;

/// The most of an artist's songs a group listens to (as its page's "Play").
const ARTIST_SONGS: u32 = 300;

/// The most items one "add to play queue" takes (a selection's).
const QUEUE_ITEMS_LIMIT: usize = 200;

/// Why the page shows a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    /// SyncPlay is off for the user.
    NoAccess,
    /// The user may join but not create.
    CannotCreate,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct NewGroup {
    group_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct NewQueue {
    playing_queue: Vec<String>,
    playing_item_position: i32,
    start_position_ticks: i64,
}

/// A guest link of the browser's group (`/foxden/SyncPlay/GuestLinks`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct GuestLink {
    code: String,
    control: bool,
    expires: String,
    guests: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct NewGuestLink {
    control: bool,
    max_guests: u32,
    hours: u32,
}

/// `GET /web/syncplay[?problem=create]`.
pub async fn show(
    State(state): State<WebState>,
    caller: Caller,
    query: RawQuery,
) -> Result<Response, PageError> {
    let shell = ShellData::load(&state.api, &caller)
        .await?
        .in_section(Section::Other);
    let groups = match state
        .api
        .get::<Vec<GroupInfoDto>>(&caller, "/SyncPlay/List")
        .await
    {
        Ok(groups) => Ok(groups),
        Err(ApiFailure::Status(StatusCode::FORBIDDEN | StatusCode::NOT_FOUND)) => {
            Err(Problem::NoAccess)
        }
        Err(failure) => return Err(failure.into()),
    };
    let problem = match (&groups, query.0.as_deref()) {
        (Err(problem), _) => Some(*problem),
        (Ok(_), Some("problem=create")) => Some(Problem::CannotCreate),
        (Ok(_), _) => None,
    };
    let text = caller.translations();
    let current = caller.sync_play_group().map(str::to_owned);
    let links = match current {
        Some(_) => state
            .api
            .get::<Vec<GuestLink>>(&caller, "/foxden/SyncPlay/GuestLinks")
            .await
            .ok(),
        None => None,
    };
    let origin = origin(&caller);
    let default_name = text
        .get("SyncPlayGroupDefaultTitle")
        .replace("{0}", &shell.user_name);
    let title = text.get("ButtonSyncPlay");
    let spoilers = shell.spoilers;
    let display = shell.display;
    let has_bar = shell.sync_play.is_some();
    let body = move || {
        let message = problem.map(|problem| {
            let key = match problem {
                Problem::NoAccess => "MessageSyncPlayIsDisabled",
                Problem::CannotCreate => "MessageSyncPlayCreateGroupDenied",
            };
            view! { <p class="settings-hint">{text.get(key)}</p> }
        });
        let lists = groups.ok().map(|groups| {
            let links = links.clone().map(|links| {
                view! { <GuestLinks links=links origin=origin.clone() text=text back=None/> }
            });
            view! {
                <GroupList groups=groups current=current.clone() text=text/>
                {links}
                <h2 class="section-title">{text.get("LabelSyncPlayNewGroup")}</h2>
                <form class="settings-form" method="post" action="web/syncplay/new">
                    <label class="settings-field">
                        {text.get("LabelSyncPlayNewGroupDescription")}
                        <input class="text-field" type="text" name="name" value=default_name.clone() required=""/>
                    </label>
                    <button class="button" type="submit">{text.get("LabelSyncPlayNewGroup")}</button>
                </form>
            }
        });
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                {message}
                {lists}
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::needed_by(has_bar),
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// The groups, the browser's own first with Leave, the others with Join.
#[component]
fn GroupList(
    groups: Vec<GroupInfoDto>,
    current: Option<String>,
    text: Translations,
) -> impl IntoView {
    let is_current = |group: &GroupInfoDto| {
        current
            .as_deref()
            .is_some_and(|id| id.replace('-', "") == group.group_id.to_string().replace('-', ""))
    };
    let empty = groups
        .is_empty()
        .then(|| view! { <p class="muted">{text.get("LabelSyncPlayNoGroups")}</p> });
    let rows = groups
        .into_iter()
        .map(|group| {
            let action = if is_current(&group) {
                view! {
                    <form method="post" action="web/syncplay/leave">
                        <button class="button secondary" type="submit">{text.get("LabelSyncPlayLeaveGroup")}</button>
                    </form>
                }
                .into_any()
            } else {
                view! {
                    <form method="post" action="web/syncplay/join">
                        <input type="hidden" name="group" value=group.group_id.to_string()/>
                        <button class="button" type="submit">{text.get("FoxdenJoin")}</button>
                    </form>
                }
                .into_any()
            };
            view! {
                <li class="sync-play-group">
                    <strong>{group.group_name}</strong>
                    <span class="muted">{group.participants.join(", ")}</span>
                    {action}
                </li>
            }
        })
        .collect_view();
    view! {
        <h2 class="section-title">{text.get("HeaderSyncPlaySelectGroup")}</h2>
        {empty}
        <ul class="sync-play-groups">{rows}</ul>
    }
}

/// The browser's group's guest links, each with its address, and the
/// form making one. On the room page (`back`, its path below `web/`) the
/// forms replace only the links' part (`data-part`), leaving the player
/// be, and return there.
#[component]
pub fn GuestLinks(
    links: Vec<GuestLink>,
    origin: String,
    text: Translations,
    back: Option<String>,
) -> impl IntoView {
    let now = Utc::now();
    let part = back.as_ref().map(|_| sync_play_room_page::LINKS_PART);
    let in_place = back.is_none().then_some("");
    let back_field = move || {
        back.clone()
            .map(|back| view! { <input type="hidden" name="back" value=back/> })
    };
    let rows = links
        .into_iter()
        .map(|link| {
            let address = format!("{origin}guest/{}", link.code);
            let rights = if link.control {
                "FoxdenGuestLinkControlling"
            } else {
                "FoxdenGuestLinkWatchOnly"
            };
            let ends = link
                .expires
                .parse::<DateTime<Utc>>()
                .map(|expires| text.format("FoxdenGuestLinkEnds", &time_left(expires - now)))
                .unwrap_or_default();
            let revoke = format!("web/syncplay/links/{}/revoke", link.code);
            view! {
                <li class="sync-play-group">
                    <input class="text-field" type="text" readonly=true value=address.clone() aria-label=text.get("FoxdenGuestLinks")/>
                    <button class="button secondary" type="button" data-copy=address.clone() data-copied=text.get("Copied")>{text.get("Copy")}</button>
                    <a href=address>{text.get(rights)}</a>
                    <span class="muted">{text.format("FoxdenGuestLinkGuests", &link.guests.to_string())}" · "{ends}</span>
                    <form method="post" action=revoke data-in-place=in_place data-part=part>
                        {back_field()}
                        <button class="button secondary" type="submit">{text.get("FoxdenGuestLinkRevoke")}</button>
                    </form>
                </li>
            }
        })
        .collect_view();
    view! {
        <h2 class="section-title">{text.get("FoxdenGuestLinks")}</h2>
        <p class="settings-hint">{text.get("FoxdenGuestLinksHelp")}</p>
        <ul class="sync-play-groups">{rows}</ul>
        // Sent in place (the group's player and bar stay), and the new
        // link is copied (`data-copy-new`, navigation.js).
        <form class="settings-form" method="post" action="web/syncplay/links" data-in-place=in_place data-part=part data-copy-new="">
            {back_field()}
            <label class="settings-toggle">
                <input type="checkbox" name="control"/>
                {text.get("FoxdenGuestLinkControl")}
            </label>
            <label class="settings-field">
                {text.get("FoxdenGuestLinkMaxGuests")}
                <input class="text-field" type="number" name="max_guests" min="0" max="50" value="10" required=""/>
            </label>
            <label class="settings-field">
                {text.get("FoxdenGuestLinkHours")}
                <input class="text-field" type="number" name="hours" min="1" max="168" value="24" required=""/>
            </label>
            <button class="button" type="submit">{text.get("FoxdenGuestLinkCreate")}</button>
        </form>
    }
}

/// `span` as "3 h 05 min" (or "12 min").
fn time_left(span: TimeDelta) -> String {
    let minutes = span.num_minutes().max(0);
    if minutes < 60 {
        return format!("{minutes} min");
    }
    format!("{} h {:02} min", minutes / 60, minutes % 60)
}

/// The web client's address as the browser reached it (`…/web/`, the
/// host as a trusted proxy forwarded it), for links shared with others.
pub fn origin(caller: &Caller) -> String {
    let host = caller.host().unwrap_or("localhost");
    let scheme = if caller.is_https() { "https" } else { "http" };
    format!("{scheme}://{host}{}", caller.base().web(""))
}

/// `POST /web/syncplay/links` (`control`, `max_guests`, `hours`): a new
/// guest link to the browser's group.
pub async fn create_link(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let number = |name: &str| {
        form.value(name)
            .and_then(|value| value.trim().parse::<u32>().ok())
    };
    let (Some(max_guests), Some(hours)) = (number("max_guests"), number("hours")) else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    let request = NewGuestLink {
        control: form.has("control"),
        max_guests,
        hours,
    };
    let back = back_to(&caller, &form);
    match state
        .api
        .post_ignoring_answer(&caller, "/foxden/SyncPlay/GuestLinks", &request)
        .await
    {
        Ok(()) | Err(ApiFailure::Status(StatusCode::CONFLICT | StatusCode::BAD_REQUEST)) => {
            Ok(Redirect::to(&back).into_response())
        }
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => {
            Ok(Redirect::to(&caller.base().web("syncplay?problem=create")).into_response())
        }
        Err(failure) => Err(failure.into()),
    }
}

/// `POST /web/syncplay/links/{code}/revoke`: ends a guest link.
pub async fn revoke_link(
    State(state): State<WebState>,
    Path(code): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let back = back_to(&caller, &PostedForm::parse(&body));
    if code.len() != 32 || !code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    match state
        .api
        .delete(&caller, &format!("/foxden/SyncPlay/GuestLinks/{code}"))
        .await
    {
        Ok(()) | Err(ApiFailure::Status(StatusCode::NOT_FOUND | StatusCode::FORBIDDEN)) => {
            Ok(Redirect::to(&back).into_response())
        }
        Err(failure) => Err(failure.into()),
    }
}

/// Where a guest link form returns: the room it was sent from (`back`,
/// `syncplay/room/{id}`), else the SyncPlay page.
fn back_to(caller: &Caller, form: &PostedForm) -> String {
    let room = form.text("back").filter(|back| {
        back.strip_prefix("syncplay/room/")
            .is_some_and(user_data_change::is_item_id)
    });
    caller.base().web(room.as_deref().unwrap_or("syncplay"))
}

/// `POST /web/syncplay/new` (`name`): creates the group and joins it.
pub async fn create(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let Some(name) = PostedForm::parse(&body).text("name") else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };
    match new_group(&state.api, &caller, name).await {
        Ok(group_id) => Ok(in_group(&caller, &group_id, "syncplay")),
        Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => {
            Ok(Redirect::to(&caller.base().web("syncplay?problem=create")).into_response())
        }
        Err(failure) => Err(failure.into()),
    }
}

/// `POST /web/syncplay/join` (`group`): the bar joins it.
pub async fn join(caller: Caller, headers: HeaderMap, body: String) -> Response {
    if user_data_change::is_cross_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match PostedForm::parse(&body).text("group") {
        Some(group_id) if caller::is_group_id(&group_id) => {
            in_group(&caller, &group_id, "syncplay")
        }
        _ => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// `POST /web/syncplay/leave`.
pub async fn leave(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    match state.api.post_empty(&caller, "/SyncPlay/Leave").await {
        Ok(()) | Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => {}
        Err(failure) => return Err(failure.into()),
    }
    let mut response = Redirect::to(&caller.base().web("syncplay")).into_response();
    let forget = caller::cookie_text(&caller, SYNC_PLAY_COOKIE, "", 0);
    if let Ok(value) = HeaderValue::from_str(&forget) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    Ok(response)
}

/// `POST /web/item/{id}/together`: the item (a film, an episode, a
/// season's or series' episodes) as the queue of the browser's group, a
/// new one if it is in none; back to the item, whose page the bar opens
/// to play.
pub async fn watch_together(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    if !user_data_change::is_item_id(&id) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let item: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let queue = queue_of(&state.api, &caller, &item).await?;
    if queue.is_empty() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let group_id = match caller.sync_play_group() {
        Some(group_id) => group_id.to_owned(),
        None => {
            let user: UserDto = state.api.get(&caller, "/Users/Me").await?;
            let text = caller.translations();
            let name = text
                .get("SyncPlayGroupDefaultTitle")
                .replace("{0}", user.name.as_deref().unwrap_or_default());
            match new_group(&state.api, &caller, name).await {
                Ok(group_id) => group_id,
                Err(ApiFailure::Status(StatusCode::FORBIDDEN)) => {
                    return Ok(
                        Redirect::to(&caller.base().web("syncplay?problem=create")).into_response()
                    );
                }
                Err(failure) => return Err(failure.into()),
            }
        }
    };
    // A browser whose group ended meanwhile: joined again first.
    let join = serde_json::json!({ "GroupId": group_id });
    state
        .api
        .post_ignoring_answer(&caller, "/SyncPlay/Join", &join)
        .await?;
    let body = NewQueue {
        playing_queue: queue,
        playing_item_position: 0,
        start_position_ticks: 0,
    };
    state
        .api
        .post_ignoring_answer(&caller, "/SyncPlay/SetNewQueue", &body)
        .await?;
    let first = body
        .playing_queue
        .first()
        .map_or(id, |first| first.replace('-', ""));
    Ok(in_group(
        &caller,
        &group_id,
        &format!("syncplay/room/{first}"),
    ))
}

/// `POST /web/items/queue` (`id` repeated, `mode` `next` or `add`,
/// `next`): the items (series and seasons as their episodes) into the
/// browser's group's queue, after its playing entry or at the end; then
/// back to `next`. A group with nothing playing starts them instead, as
/// jellyfin-web plays what is queued when nothing plays.
pub async fn queue_items(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let form = PostedForm::parse(&body);
    let mode = match form.value("mode") {
        Some("next") => "QueueNext",
        Some("add") => "Queue",
        _ => return Ok(StatusCode::BAD_REQUEST.into_response()),
    };
    let ids: Vec<&str> = form.values("id").collect();
    if ids.is_empty()
        || ids.len() > QUEUE_ITEMS_LIMIT
        || !ids.iter().all(|id| user_data_change::is_item_id(id))
    {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let Some(group_id) = caller.sync_play_group().map(str::to_owned) else {
        return Ok(Redirect::to(&caller.base().web("syncplay")).into_response());
    };
    let mut queue = Vec::new();
    for id in ids {
        let item: BaseItemDto = state.api.get(&caller, &format!("/Items/{id}")).await?;
        queue.extend(queue_of(&state.api, &caller, &item).await?);
    }
    if queue.is_empty() {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let group: GroupInfoDto = state
        .api
        .get(&caller, &format!("/SyncPlay/{group_id}"))
        .await?;
    if group.state == GroupStateType::Idle {
        let body = NewQueue {
            playing_queue: queue,
            playing_item_position: 0,
            start_position_ticks: 0,
        };
        state
            .api
            .post_ignoring_answer(&caller, "/SyncPlay/SetNewQueue", &body)
            .await?;
    } else {
        let body = serde_json::json!({ "ItemIds": queue, "Mode": mode });
        state
            .api
            .post_ignoring_answer(&caller, "/SyncPlay/Queue", &body)
            .await?;
    }
    Ok(Redirect::to(&caller.base().return_to(form.value("next"))).into_response())
}

/// The items `item` stands for, in order: videos, or tracks (an album's,
/// an artist's songs by album, as its page's "Play").
async fn queue_of(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
) -> Result<Vec<String>, ApiFailure> {
    let path = match item.r#type {
        BaseItemKind::Series => format!("/Shows/{}/Episodes", item.id),
        BaseItemKind::Season => match item.series_id {
            Some(series_id) => format!("/Shows/{series_id}/Episodes?SeasonId={}", item.id),
            None => return Ok(Vec::new()),
        },
        BaseItemKind::MusicAlbum => format!(
            "/Items?ParentId={}&IncludeItemTypes=Audio&Recursive=true\
             &SortBy=ParentIndexNumber,IndexNumber,SortName",
            item.id
        ),
        BaseItemKind::MusicArtist => format!(
            "/Items?ArtistIds={}&IncludeItemTypes=Audio&Recursive=true\
             &SortBy=ProductionYear,Album,ParentIndexNumber,IndexNumber,SortName&Limit={ARTIST_SONGS}",
            item.id
        ),
        BaseItemKind::Audio => return Ok(vec![item.id.to_string()]),
        _ if item.media_type == MediaType::Video => return Ok(vec![item.id.to_string()]),
        _ => return Ok(Vec::new()),
    };
    let episodes: BaseItemDtoQueryResult = api.get(caller, &path).await?;
    let mut ids = Vec::new();
    for episode in episodes.items {
        ids.push(episode.id.to_string());
    }
    Ok(ids)
}

async fn new_group(api: &ApiClient, caller: &Caller, name: String) -> Result<String, ApiFailure> {
    let group: GroupInfoDto = api
        .post(caller, "/SyncPlay/New", &NewGroup { group_name: name })
        .await?;
    Ok(group.group_id.to_string())
}

/// To `page` (below `/web/`), the cookie naming `group_id` set.
fn in_group(caller: &Caller, group_id: &str, page: &str) -> Response {
    let mut response = Redirect::to(&caller.base().web(page)).into_response();
    let cookie = caller::cookie_text(caller, SYNC_PLAY_COOKIE, group_id, COOKIE_SECONDS);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}
