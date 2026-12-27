//! `/foxden/SyncPlay/GuestLinks`: links into a SyncPlay group for people
//! without an account (P21.5, ADR 0066). A member with
//! `CreateAndJoinGroups` makes one for its group; whoever has the link
//! comes in under a name of their choosing and gets a guest token, which
//! the guest gate (`guest_gate`) lets reach only that group.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::SecondsFormat;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_core::PermissionKind;
use foxden_sync_play::GuestLink;
use foxden_sync_play::GuestLinkOptions;
use foxden_sync_play::GuestRefusal;
use foxden_sync_play::MAX_GUESTS_PER_LINK;
use foxden_sync_play::NewGuest;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::IgnoreParentalControl;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::sync_play::sync_play_access;
use crate::sync_play::sync_play_access::Need;

/// Guests a link lets in when the creator does not say.
const DEFAULT_MAX_GUESTS: u32 = 10;
/// How long a link lasts when the creator does not say, hours.
const DEFAULT_HOURS: u32 = 24;
/// The longest a link may last, hours.
const MAX_HOURS: u32 = 7 * 24;
/// The longest guest name, characters.
const MAX_NAME_CHARS: usize = 32;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const GUEST_LINK_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SyncPlay/GuestLinks",
        summary: "Makes a link into the caller's SyncPlay group for guests without an account \
                  (needs SyncPlay access to create groups). Guests act with the caller's access, \
                  limited to the group's queue.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<NewGuestLinkDto>)),
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<GuestLinkDto>),
            AnswerDoc::status(409, "The caller is in no group."),
        ],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/SyncPlay/GuestLinks",
        summary: "The caller's links into its SyncPlay group, oldest first (an administrator: \
                  all of the group's links). A link's code lets guests act with its creator's \
                  access, so other members do not see it.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The links.",
            foxden_openapi::schema::<Vec<GuestLinkDto>>,
        )],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/SyncPlay/GuestLinks/{code}",
        summary: "Ends a link (its creator or an administrator): its guests leave the group.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Ended."),
            AnswerDoc::status(404, "No such link."),
        ],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/SyncPlay/GuestLinks/{code}",
        summary: "What a guest sees before coming in: the group's name, whether guests control \
                  playback, whether the link is full.",
        access: Access::Anonymous,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<GuestLinkInfoDto>),
            AnswerDoc::status(404, "No such link, or it ended."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SyncPlay/GuestLinks/{code}/Guests",
        summary: "Comes in through a link under a name: a guest token for the group, valid until \
                  the guest leaves it or the link ends. The guest then opens a socket and joins \
                  the group (`/SyncPlay/Join`).",
        access: Access::Anonymous,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<NewGuestDto>)),
        answers: &[
            AnswerDoc::json(
                200,
                "The guest's access.",
                foxden_openapi::schema::<GuestAccessDto>,
            ),
            AnswerDoc::status(404, "No such link, or it ended."),
            AnswerDoc::status(409, "The link has its most guests."),
        ],
    },
];

/// The routes.
pub const GUEST_LINK_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SyncPlay/GuestLinks",
        endpoint: |filter| routing::on(filter, create),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/SyncPlay/GuestLinks",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/SyncPlay/GuestLinks/{code}",
        endpoint: |filter| routing::on(filter, revoke),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/SyncPlay/GuestLinks/{code}",
        endpoint: |filter| routing::on(filter, look),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SyncPlay/GuestLinks/{code}/Guests",
        endpoint: |filter| routing::on(filter, come_in),
    },
];

/// A new link's options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct NewGuestLinkDto {
    /// Guests may play, pause, seek and move through the queue (not add
    /// to it); otherwise they only watch.
    pub control: bool,
    /// The most guests at once (at most 50); 0 for 50. Default 10.
    pub max_guests: u32,
    /// The longest the link lasts, hours (1 to 168). Default 24. It also
    /// ends when everyone has left the group.
    pub hours: u32,
}

impl Default for NewGuestLinkDto {
    fn default() -> Self {
        Self {
            control: false,
            max_guests: DEFAULT_MAX_GUESTS,
            hours: DEFAULT_HOURS,
        }
    }
}

/// A link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct GuestLinkDto {
    /// The link's secret, the last part of the web client's guest page
    /// address.
    pub code: String,
    pub group_id: String,
    pub control: bool,
    /// The most guests at once; `null` for the most a link takes (50).
    pub max_guests: Option<u32>,
    /// When it ends at the latest (UTC).
    pub expires: String,
    /// The guests in now.
    pub guests: u32,
}

/// A link as a guest sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct GuestLinkInfoDto {
    pub group_name: String,
    pub control: bool,
    pub is_full: bool,
}

/// A guest coming in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct NewGuestDto {
    /// The name the group sees (1 to 32 characters), marked as a guest.
    pub name: String,
}

/// A guest's access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
pub struct GuestAccessDto {
    pub access_token: String,
    pub group_id: String,
    /// The guest's own device id, which its session uses.
    pub device_id: String,
}

/// `POST /foxden/SyncPlay/GuestLinks`.
async fn create(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    body: Result<JsonBody<NewGuestLinkDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Create).await?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    if !(1..=MAX_HOURS).contains(&request.hours) || request.max_guests > MAX_GUESTS_PER_LINK {
        return Err(ApiError::Bare(StatusCode::BAD_REQUEST));
    }
    let now = Utc::now();
    let session_id = caller.session_id();
    let Some(group_id) = state
        .sync_play
        .read(|groups| groups.group_of(&session_id).map(|group| group.info(now).id))
    else {
        return Err(ApiError::Bare(StatusCode::CONFLICT));
    };
    let link = GuestLink {
        code: new_secret(),
        group_id,
        creator_id: caller.user.id,
        options: GuestLinkOptions {
            control: request.control,
            max_guests: (request.max_guests > 0).then_some(request.max_guests),
            expires: now + TimeDelta::hours(i64::from(request.hours)),
        },
        created: now,
    };
    let dto = link_dto(&link, 0);
    let added = state
        .sync_play
        .change(&state, now, |groups, _, _| groups.add_guest_link(link));
    if !added {
        return Err(ApiError::Bare(StatusCode::CONFLICT));
    }
    Ok(Json(dto).into_response())
}

/// `GET /foxden/SyncPlay/GuestLinks`: the caller's own links (every link
/// for an administrator; none for a guest). A code acts with its
/// creator's access, so it is not shown to the group's other members.
async fn list(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    origin: ClientOrigin,
) -> Result<Response, ApiError> {
    let caller = sync_play_access::caller(&state, &authorized, &origin, Need::Member).await?;
    if caller.guest.is_some() {
        return Ok(Json(Vec::<GuestLinkDto>::new()).into_response());
    }
    let is_admin = caller.user.has_permission(PermissionKind::IsAdministrator);
    let session_id = caller.session_id();
    let now = Utc::now();
    let links = state.sync_play.read(|groups| {
        let Some(group) = groups.group_of(&session_id) else {
            return Vec::new();
        };
        let mut links = Vec::new();
        for listed in groups.guest_links(group.info(now).id) {
            if is_admin || listed.link.creator_id == caller.user.id {
                links.push(link_dto(&listed.link, listed.guests));
            }
        }
        links
    });
    Ok(Json(links).into_response())
}

/// `DELETE /foxden/SyncPlay/GuestLinks/{code}`.
async fn revoke(
    authorized: Authorized<IgnoreParentalControl>,
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Response, ApiError> {
    let info = &authorized.auth.info;
    let is_admin = info
        .user
        .as_ref()
        .is_some_and(|user| user.has_permission(PermissionKind::IsAdministrator))
        || info.is_api_key;
    let now = Utc::now();
    let creator = state
        .sync_play
        .read(|groups| groups.guest_link(&code, now).map(|link| link.creator_id));
    let Some(creator) = creator else {
        return Err(ApiError::Bare(StatusCode::NOT_FOUND));
    };
    if !is_admin && info.user_id != Some(creator) {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    state.sync_play.change(&state, now, |groups, now, out| {
        groups.revoke_guest_link(&code, now, out);
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /foxden/SyncPlay/GuestLinks/{code}` (anonymous).
async fn look(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Response, ApiError> {
    let now = Utc::now();
    let info = state.sync_play.read(|groups| {
        let link = groups.guest_link(&code, now)?;
        let group = groups.get(link.group_id)?;
        let guests = groups.guest_count(&code);
        // As `admit` counts: a link without a number has the ceiling.
        let is_full = u32::try_from(guests).unwrap_or(u32::MAX) >= link.options.most_guests();
        Some(GuestLinkInfoDto {
            group_name: group.info(now).name,
            control: link.options.control,
            is_full,
        })
    });
    match info {
        Some(info) => Ok(Json(info).into_response()),
        None => Err(ApiError::Bare(StatusCode::NOT_FOUND)),
    }
}

/// `POST /foxden/SyncPlay/GuestLinks/{code}/Guests` (anonymous).
async fn come_in(
    State(state): State<AppState>,
    Path(code): Path<String>,
    body: Result<JsonBody<NewGuestDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let name = request.name.trim();
    // Control characters (line breaks, direction overrides) would let a
    // name pose as something else in member lists and logs.
    let is_control = |character: char| {
        character.is_control()
            || ('\u{202A}'..='\u{202E}').contains(&character)
            || ('\u{2066}'..='\u{2069}').contains(&character)
    };
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || name.chars().any(is_control) {
        return Err(ApiError::Bare(StatusCode::BAD_REQUEST));
    }
    let guest = NewGuest {
        code,
        token: new_secret(),
        name: name.to_owned(),
        device_id: format!("guest-{}", new_secret()),
    };
    let admitted = state
        .sync_play
        .change(&state, Utc::now(), |groups, now, _| {
            groups.admit_guest(guest, now)
        });
    match admitted {
        Ok(pass) => Ok(Json(GuestAccessDto {
            access_token: pass.token,
            group_id: pass.group_id.as_uuid().simple().to_string(),
            device_id: pass.device_id,
        })
        .into_response()),
        Err(GuestRefusal::NoLink) => Err(ApiError::Bare(StatusCode::NOT_FOUND)),
        Err(GuestRefusal::Full) => Err(ApiError::Bare(StatusCode::CONFLICT)),
    }
}

fn link_dto(link: &GuestLink, guests: usize) -> GuestLinkDto {
    GuestLinkDto {
        code: link.code.clone(),
        group_id: link.group_id.as_uuid().simple().to_string(),
        control: link.options.control,
        max_guests: link.options.max_guests,
        expires: utc_text(link.options.expires),
        guests: u32::try_from(guests).unwrap_or(u32::MAX),
    }
}

fn utc_text(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// A random secret of 128 bits as 32 hexadecimal digits (the shape of
/// Jellyfin's access tokens).
fn new_secret() -> String {
    Uuid::new_v4().simple().to_string()
}
