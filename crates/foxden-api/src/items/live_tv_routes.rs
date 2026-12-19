//! `LiveTvController` (`Jellyfin.Api/Controllers/LiveTvController.cs`)
//! without Live TV (ADR 0030): every route answers as a Jellyfin server
//! with only its built-in service, no tuners and no guide does, so clients
//! see an empty Live TV and hide it. The setup routes are in
//! `live_tv_setup_routes`.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::enums::DayOfWeek;
use foxden_model::generated::enums::DayPattern;
use foxden_model::generated::enums::KeepUntil;
use foxden_model::generated::enums::LiveTvServiceStatus;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::GetProgramsDto;
use foxden_model::generated::objects::GuideInfo;
use foxden_model::generated::objects::LiveTvInfo;
use foxden_model::generated::objects::LiveTvServiceInfo;
use foxden_model::generated::objects::SeriesTimerInfoDto;
use foxden_model::generated::objects::SeriesTimerInfoDtoQueryResult;
use foxden_model::generated::objects::TimerInfoDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::LiveTvAccess;
use crate::LiveTvManagement;
use crate::Negotiation;
use crate::QueryParams;
use crate::config::config_defaults;
use crate::config::named_configuration::NamedConfiguration;
use crate::playback::stream_request;
use crate::users::user_checks;

/// The name of Jellyfin's built-in Live TV service (`DefaultLiveTvService`).
pub const BUILT_IN_SERVICE: &str = "Emby";
/// `GuideManager`: the guide spans `GuideDays` (1 to 14), 7 by default.
const MAX_GUIDE_DAYS: i32 = 14;
const DEFAULT_GUIDE_DAYS: i32 = 7;

/// The Live TV routes that read.
pub const LIVE_TV_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::GET, "/LiveTv/Info", |filter| {
        routing::on(filter, info)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Channels", |filter| {
        routing::on(filter, empty_items_from_start)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Channels/{channelId}", |filter| {
        routing::on(filter, missing_channel)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Recordings", |filter| {
        routing::on(filter, empty_items_from_start)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Recordings/Series", |filter| {
        routing::on(filter, empty_items)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Recordings/Groups", |filter| {
        routing::on(filter, empty_items)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Recordings/Folders", |filter| {
        routing::on(filter, empty_items)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Recordings/{recordingId}", |filter| {
        routing::on(filter, missing_recording)
    }),
    ApiRoute::new(
        Method::DELETE,
        "/LiveTv/Recordings/{recordingId}",
        |filter| routing::on(filter, delete_recording),
    ),
    ApiRoute::new(
        Method::GET,
        "/LiveTv/Recordings/Groups/{groupId}",
        |filter| routing::on(filter, missing_group),
    ),
    ApiRoute::new(Method::GET, "/LiveTv/Timers", |filter| {
        routing::on(filter, empty_timers)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Timers/Defaults", |filter| {
        routing::on(filter, timer_defaults)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Timers/{timerId}", |filter| {
        routing::on(filter, missing_timer)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/SeriesTimers", |filter| {
        routing::on(filter, empty_series_timers)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/SeriesTimers/{timerId}", |filter| {
        routing::on(filter, missing_series_timer)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Programs", |filter| {
        routing::on(filter, empty_items_from_start)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/Programs", |filter| {
        routing::on(filter, programs)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Programs/Recommended", |filter| {
        routing::on(filter, empty_items_from_start)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Programs/{programId}", |filter| {
        routing::on(filter, missing_program)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/GuideInfo", |filter| {
        routing::on(filter, guide_info)
    }),
    ApiRoute::new(
        Method::GET,
        "/LiveTv/LiveRecordings/{recordingId}/stream",
        |filter| routing::on(filter, live_recording_file),
    ),
    ApiRoute::new(
        Method::GET,
        "/LiveTv/LiveStreamFiles/{streamId}/stream.{container}",
        |filter| routing::on(filter, live_stream_file),
    ),
];

/// `GET /LiveTv/Info`: the built-in service alone makes Live TV "enabled",
/// but no user has it (`EnabledUsers` needs a tuner).
async fn info(_: Authorized<LiveTvAccess>, negotiation: Negotiation) -> Result<Response, ApiError> {
    negotiation.json(&LiveTvInfo {
        enabled_users: Vec::new(),
        is_enabled: true,
        services: vec![LiveTvServiceInfo {
            name: Some(BUILT_IN_SERVICE.to_owned()),
            status: LiveTvServiceStatus::Ok,
            tuners: Some(Vec::new()),
            ..LiveTvServiceInfo::default()
        }],
    })
}

/// An empty item list starting at `startIndex` (0 when absent).
pub(crate) fn empty_item_page(
    query: &QueryParams,
    negotiation: &Negotiation,
) -> Result<Response, ApiError> {
    let start_index: Option<i32> = query.optional("startIndex")?;
    negotiation.json(&BaseItemDtoQueryResult {
        items: Vec::new(),
        start_index: start_index.unwrap_or(0),
        total_record_count: 0,
    })
}

/// Channels, recordings, programs and recommended programs: none.
async fn empty_items_from_start(
    _: Authorized<LiveTvAccess>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    empty_item_page(&query, &negotiation)
}

/// The obsolete series and groups lists, and the recording folders (none
/// configured, no channel plugins): `new QueryResult<BaseItemDto>()`.
async fn empty_items(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&BaseItemDtoQueryResult::default())
}

/// `POST /LiveTv/Programs` (`GetProgramsDto`): none.
async fn programs(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
    body: Result<JsonBody<GetProgramsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("body"))?;
    negotiation.json(&BaseItemDtoQueryResult {
        items: Vec::new(),
        start_index: body.start_index.unwrap_or(0),
        total_record_count: 0,
    })
}

/// `GET /LiveTv/Channels/{channelId}` and `/Recordings/{recordingId}`:
/// there are none (Jellyfin looks the id up as any library item; ADR 0030).
async fn missing_channel(
    _: Authorized<LiveTvAccess>,
    Path(channel_id): Path<String>,
) -> Result<Response, ApiError> {
    user_checks::route_guid("channelId", &channel_id)?;
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}

async fn missing_recording(
    _: Authorized<LiveTvAccess>,
    Path(recording_id): Path<String>,
) -> Result<Response, ApiError> {
    user_checks::route_guid("recordingId", &recording_id)?;
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `DELETE /LiveTv/Recordings/{recordingId}`: 404. Jellyfin deletes any
/// library item by this id; with no recordings there is nothing to delete
/// here (ADR 0030).
async fn delete_recording(
    _: Authorized<LiveTvManagement>,
    Path(recording_id): Path<String>,
) -> Result<Response, ApiError> {
    user_checks::route_guid("recordingId", &recording_id)?;
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /LiveTv/Recordings/Groups/{groupId}` (obsolete): always 404.
async fn missing_group(
    _: Authorized<LiveTvAccess>,
    Path(group_id): Path<String>,
) -> Result<Response, ApiError> {
    user_checks::route_guid("groupId", &group_id)?;
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}

/// `GET /LiveTv/Timers`: none (`QueryResult(items)`).
async fn empty_timers(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&TimerInfoDtoQueryResult::default())
}

/// `GET /LiveTv/SeriesTimers`: none.
async fn empty_series_timers(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&SeriesTimerInfoDtoQueryResult::default())
}

/// `GET /LiveTv/Timers/{timerId}`: no timer, so the null result (204).
async fn missing_timer(_: Authorized<LiveTvAccess>) -> StatusCode {
    StatusCode::NO_CONTENT
}

/// `GET /LiveTv/SeriesTimers/{timerId}`: 404.
async fn missing_series_timer(_: Authorized<LiveTvAccess>) -> ApiError {
    ApiError::Status(StatusCode::NOT_FOUND)
}

/// `GET /LiveTv/Programs/{programId}`: there are no programs; Jellyfin's
/// DTO service rejects the missing item (`ArgumentNullException`, 400).
async fn missing_program(_: Authorized<LiveTvAccess>) -> ApiError {
    ApiError::Exception(StatusCode::BAD_REQUEST)
}

/// `GET /LiveTv/Timers/Defaults?programId=`: the built-in service's
/// defaults for a new series timer; with a program id, 400 (there is no
/// such program, as for `/Programs/{programId}`).
async fn timer_defaults(
    _: Authorized<LiveTvAccess>,
    State(state): State<AppState>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    if query.get("programId").is_some_and(|id| !id.is_empty()) {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    let options = live_tv_options(&state)?;
    let days = vec![
        DayOfWeek::Sunday,
        DayOfWeek::Monday,
        DayOfWeek::Tuesday,
        DayOfWeek::Wednesday,
        DayOfWeek::Thursday,
        DayOfWeek::Friday,
        DayOfWeek::Saturday,
    ];
    let id = foxden_core::md5_guid(&format!("{}4", BUILT_IN_SERVICE.to_lowercase()));
    negotiation.json(&SeriesTimerInfoDto {
        id: Some(id.simple().to_string()),
        pre_padding_seconds: options.pre_padding_seconds.max(0),
        post_padding_seconds: options.post_padding_seconds.max(0),
        record_any_channel: false,
        record_any_time: true,
        record_new_only: true,
        skip_episodes_in_library: true,
        keep_until: KeepUntil::UntilDeleted,
        days: Some(days),
        day_pattern: Some(DayPattern::Daily),
        service_name: Some(BUILT_IN_SERVICE.to_owned()),
        server_id: Some(state.identity.id.clone()),
        ..SeriesTimerInfoDto::default()
    })
}

/// `GET /LiveTv/GuideInfo`: now to now plus `GuideDays`.
async fn guide_info(
    _: Authorized<LiveTvAccess>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let days = live_tv_options(&state)?
        .guide_days
        .map_or(DEFAULT_GUIDE_DAYS, |days| days.clamp(1, MAX_GUIDE_DAYS));
    let start = Utc::now();
    negotiation.json(&GuideInfo {
        start_date: start.into(),
        end_date: (start + TimeDelta::days(i64::from(days))).into(),
    })
}

/// `GET /LiveTv/LiveRecordings/{recordingId}/stream` (anonymous): no
/// recording is in progress, 404.
async fn live_recording_file() -> ApiError {
    ApiError::Status(StatusCode::NOT_FOUND)
}

/// `GET /LiveTv/LiveStreamFiles/{streamId}/stream.{container}`
/// (anonymous): the container must be valid (400); no live stream, 404.
async fn live_stream_file(
    Path((_, container)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    stream_request::check_container("container", Some(&container))?;
    Err(ApiError::Status(StatusCode::NOT_FOUND))
}

/// The stored `livetv` configuration.
pub(crate) fn live_tv_options(
    state: &AppState,
) -> Result<foxden_model::generated::objects::LiveTvOptions, ApiError> {
    state
        .config
        .named(
            NamedConfiguration::LiveTv.key(),
            &config_defaults::live_tv_options(),
        )
        .map_err(|error| ApiError::Internal(error.to_string()))
}
