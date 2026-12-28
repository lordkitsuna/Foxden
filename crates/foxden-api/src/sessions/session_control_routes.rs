//! The `SessionController` routes that act on a session rather than list
//! or set it up: "now viewing" (`ReportViewing`) and remote control
//! commands (`remote_control`). Each finds the caller's session first
//! (`GetSession`), then the target (404), which the caller must be allowed
//! to control (`remote_control::check_control`, 403).

use std::collections::BTreeMap;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::GeneralCommandType;
use foxden_model::generated::enums::PlayCommand;
use foxden_model::generated::enums::PlaystateCommand;
use foxden_model::generated::objects::GeneralCommand;
use foxden_model::generated::objects::MessageCommand;
use foxden_model::generated::objects::PlayRequest;
use foxden_model::generated::objects::PlaystateRequest;
use foxden_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::QueryParams;
use crate::images::image_routes;
use crate::items::item_list;
use crate::sessions::play_command;
use crate::sessions::remote_control;
use crate::sessions::session_activity;
use crate::sessions::session_playback;
use crate::sessions::session_registry;
use crate::users::user_checks;

/// The session control routes.
pub const SESSION_CONTROL_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/Viewing",
        endpoint: |filter| routing::on(filter, report_viewing),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Playing",
        endpoint: |filter| routing::on(filter, play),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Playing/{command}",
        endpoint: |filter| routing::on(filter, send_playstate_command),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/System/{command}",
        endpoint: |filter| routing::on(filter, send_named_command),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Command/{command}",
        endpoint: |filter| routing::on(filter, send_named_command),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Command",
        endpoint: |filter| routing::on(filter, send_full_command),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Message",
        endpoint: |filter| routing::on(filter, send_message_command),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Sessions/{sessionId}/Viewing",
        endpoint: |filter| routing::on(filter, display_content),
    },
];

/// The caller's session (`RequestHelpers.GetSession`), without its
/// capabilities and queue.
async fn caller_session(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    origin: &ClientOrigin,
) -> Result<SessionInfoDto, ApiError> {
    let info = &authorized.auth.info;
    let session = session_activity::current_session(state, info, origin.remote_ip).await?;
    Ok(session.into_info())
}

/// The target session, which the caller must be allowed to control.
async fn check_target(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    session_id: &str,
) -> Result<(), ApiError> {
    let target = remote_control::target(state, session_id)?;
    remote_control::check_control(state, &authorized.auth.info, &target).await
}

/// `POST /Sessions/{sessionId}/Playing?playCommand=&itemIds=
/// &startPositionTicks=&mediaSourceId=&audioStreamIndex=
/// &subtitleStreamIndex=&startIndex=` (`Play`): `playCommand` is required
/// (400); malformed ids in `itemIds` drop out.
async fn play(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path(session_id): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let play_command: PlayCommand =
        image_routes::route_number("playCommand", params.required("playCommand")?)?;
    let request = PlayRequest {
        item_ids: Some(params.comma_list("itemIds")),
        start_position_ticks: params.optional("startPositionTicks")?,
        play_command,
        media_source_id: params.get("mediaSourceId").map(str::to_owned),
        audio_stream_index: params.optional("audioStreamIndex")?,
        subtitle_stream_index: params.optional("subtitleStreamIndex")?,
        start_index: params.optional("startIndex")?,
        ..PlayRequest::default()
    };
    let caller = caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    Box::pin(play_command::send_play(
        &state,
        Some(&caller),
        &session_id,
        request,
    ))
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/{sessionId}/Playing/{command}?seekPositionTicks=
/// &controllingUserId=` (`SendPlaystateCommand`).
async fn send_playstate_command(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path((session_id, command)): Path<(String, String)>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let command: PlaystateCommand = image_routes::route_number("command", &command)?;
    let request = PlaystateRequest {
        command,
        controlling_user_id: params.get("controllingUserId").map(str::to_owned),
        seek_position_ticks: params.optional("seekPositionTicks")?,
    };
    let caller = caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    remote_control::send_playstate(&state, Some(&caller), &session_id, request)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/{sessionId}/Command/{command}` (`SendGeneralCommand`)
/// and `/System/{command}` (`SendSystemCommand`): the command, from the
/// caller's user.
async fn send_named_command(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path((session_id, command)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let name: GeneralCommandType = image_routes::route_number("command", &command)?;
    let caller = caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    let command = GeneralCommand {
        name,
        controlling_user_id: caller.user_id,
        ..GeneralCommand::default()
    };
    remote_control::send_general(&state, &session_id, command)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/{sessionId}/Command` (`SendFullGeneralCommand`): the
/// body's command, from the caller's user.
async fn send_full_command(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path(session_id): Path<String>,
    body: Result<JsonBody<GeneralCommand>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(mut command) = body.map_err(|rejection| rejection.for_parameter("command"))?;
    let caller = caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    command.controlling_user_id = caller.user_id;
    remote_control::send_general(&state, &session_id, command)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/{sessionId}/Viewing?itemType=&itemId=&itemName=`
/// (`DisplayContent`, `SendBrowseCommand`): a `DisplayContent` general
/// command with the three as arguments, from the caller's user. All three
/// are required (400) and `itemType` must be a `BaseItemKind`.
async fn display_content(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path(session_id): Path<String>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    query.required("itemType")?;
    let item_id = query.required("itemId")?.to_owned();
    let item_name = query.required("itemName")?.to_owned();
    let item_type: BaseItemKind = query
        .optional("itemType")?
        .expect("itemType is present: required above");
    let caller = caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    let mut arguments = BTreeMap::new();
    arguments.insert("ItemId".to_owned(), Some(item_id));
    arguments.insert("ItemName".to_owned(), Some(item_name));
    arguments.insert("ItemType".to_owned(), Some(item_type.as_str().to_owned()));
    let command = GeneralCommand {
        name: GeneralCommandType::DisplayContent,
        controlling_user_id: caller.user_id,
        arguments,
    };
    remote_control::send_general(&state, &session_id, command)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/{sessionId}/Message` (`SendMessageCommand`): `Text` is
/// required (400); a blank `Header` becomes "Message from Server".
async fn send_message_command(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    Path(session_id): Path<String>,
    body: Result<JsonBody<MessageCommand>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(mut message) = body.map_err(|rejection| rejection.for_parameter("command"))?;
    if message.text.is_empty() {
        return Err(ApiError::Validation(vec![(
            "Text".to_owned(),
            vec!["The Text field is required.".to_owned()],
        )]));
    }
    if message
        .header
        .as_deref()
        .is_none_or(|header| header.trim().is_empty())
    {
        message.header = Some("Message from Server".to_owned());
    }
    caller_session(&state, &authorized, &origin).await?;
    check_target(&state, &authorized, &session_id).await?;
    remote_control::send_message(&state, &session_id, message)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Sessions/Viewing?sessionId=&itemId=` (`ReportViewing`): the
/// session (the caller's when none is named) shows the item as
/// `NowViewingItem`. `itemId` is required (400); one that is no id or
/// names no item the caller may see is 400 (Jellyfin: 500 for a
/// malformed id); an unknown session is 404. Stricter than Jellyfin: only
/// administrators may name a session the caller is not in (403).
async fn report_viewing(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    origin: ClientOrigin,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let item_id = params.required("itemId")?;
    let principal = &authorized.auth.info;
    let session_id = match params.get("sessionId").filter(|id| !id.is_empty()) {
        Some(id) => {
            let target = remote_control::target(&state, id)?;
            let caller = JfGuid::from(user_checks::principal_user_id(principal));
            if !user_checks::is_admin(principal)
                && (caller.is_nil() || !session_registry::contains_user(target.info(), caller))
            {
                return Err(ApiError::Exception(StatusCode::FORBIDDEN));
            }
            id.to_owned()
        }
        None => caller_session(&state, &authorized, &origin)
            .await?
            .id
            .unwrap_or_default(),
    };
    let id = Uuid::parse_str(item_id).map_err(|_| ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let id = ItemId::from_uuid(id);
    let user = match principal.user_id {
        Some(user_id) => user_checks::find_user(&state, user_id).await?,
        None => None,
    };
    let item = match &user {
        Some(user) => item_list::visible_item(&state, user, id).await?,
        None if principal.is_api_key => item_list::item(&state, id).await?,
        None => None,
    }
    .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
    let viewing = session_playback::item_info(&state, &item, None).await?;
    state
        .sessions
        .update(&session_id, |session| {
            session.now_viewing_item = Some(viewing)
        })
        .map_err(|_| ApiError::Exception(StatusCode::NOT_FOUND))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
