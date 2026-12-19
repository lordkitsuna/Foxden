//! The setup half of `LiveTvController` without Live TV (ADR 0030): no
//! tuner types or guide providers exist, so nothing can be added; what
//! deletes from the stored `livetv` configuration still does.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::ListingsProviderInfo;
use foxden_model::generated::objects::NameIdPair;
use foxden_model::generated::objects::SeriesTimerInfoDto;
use foxden_model::generated::objects::SetChannelMappingDto;
use foxden_model::generated::objects::TimerInfoDto;
use foxden_model::generated::objects::TunerHostInfo;
use serde_json::Value;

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
use crate::RequiresElevation;
use crate::config::named_configuration::NamedConfiguration;
use crate::items::live_tv_routes;

/// `DefaultLiveTvService`'s type name, whose MD5 starts its tuner ids.
const BUILT_IN_SERVICE_TYPE: &str = "Jellyfin.LiveTv.DefaultLiveTvService";

/// The Live TV setup routes.
pub const LIVE_TV_SETUP_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::POST, "/LiveTv/Timers", |filter| {
        routing::on(filter, create_timer)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/Timers/{timerId}", |filter| {
        routing::on(filter, update_timer)
    }),
    ApiRoute::new(Method::DELETE, "/LiveTv/Timers/{timerId}", |filter| {
        routing::on(filter, missing_managed)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/SeriesTimers", |filter| {
        routing::on(filter, create_series_timer)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/SeriesTimers/{timerId}", |filter| {
        routing::on(filter, update_series_timer)
    }),
    ApiRoute::new(Method::DELETE, "/LiveTv/SeriesTimers/{timerId}", |filter| {
        routing::on(filter, missing_managed)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/Tuners/{tunerId}/Reset", |filter| {
        routing::on(filter, reset_tuner)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Tuners/Discover", |filter| {
        routing::on(filter, discover_tuners)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/Tuners/Discvover", |filter| {
        routing::on(filter, discover_tuners)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/TunerHosts/Types", |filter| {
        routing::on(filter, tuner_host_types)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/TunerHosts", |filter| {
        routing::on(filter, add_tuner_host)
    }),
    ApiRoute::new(Method::DELETE, "/LiveTv/TunerHosts", |filter| {
        routing::on(filter, delete_tuner_host)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/ListingProviders/Default", |filter| {
        routing::on(filter, default_listing_provider)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/ListingProviders", |filter| {
        routing::on(filter, add_listing_provider)
    }),
    ApiRoute::new(Method::DELETE, "/LiveTv/ListingProviders", |filter| {
        routing::on(filter, delete_listing_provider)
    }),
    ApiRoute::new(Method::GET, "/LiveTv/ListingProviders/Lineups", |filter| {
        routing::on(filter, lineups)
    }),
    ApiRoute::new(
        Method::GET,
        "/LiveTv/ListingProviders/SchedulesDirect/Countries",
        |filter| routing::on(filter, schedules_direct_countries),
    ),
    ApiRoute::new(Method::GET, "/LiveTv/ChannelMappingOptions", |filter| {
        routing::on(filter, channel_mapping_options)
    }),
    ApiRoute::new(Method::POST, "/LiveTv/ChannelMappings", |filter| {
        routing::on(filter, set_channel_mapping)
    }),
];

fn not_found() -> ApiError {
    ApiError::Exception(StatusCode::NOT_FOUND)
}

/// `POST /LiveTv/Timers`: a timer needs a program, and there are none
/// (400).
async fn create_timer(
    _: Authorized<LiveTvManagement>,
    body: Result<JsonBody<TimerInfoDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("timerInfo"))?;
    Err(ApiError::Exception(StatusCode::BAD_REQUEST))
}

/// `POST /LiveTv/Timers/{timerId}`: no such timer (404).
async fn update_timer(
    _: Authorized<LiveTvManagement>,
    body: Result<JsonBody<TimerInfoDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("timerInfo"))?;
    Err(not_found())
}

/// `POST /LiveTv/SeriesTimers`: no program to record (400).
async fn create_series_timer(
    _: Authorized<LiveTvManagement>,
    body: Result<JsonBody<SeriesTimerInfoDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("seriesTimerInfo"))?;
    Err(ApiError::Exception(StatusCode::BAD_REQUEST))
}

/// `POST /LiveTv/SeriesTimers/{timerId}`: no such series timer (404).
async fn update_series_timer(
    _: Authorized<LiveTvManagement>,
    body: Result<JsonBody<SeriesTimerInfoDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("seriesTimerInfo"))?;
    Err(not_found())
}

/// `DELETE /LiveTv/Timers/{timerId}` and `/SeriesTimers/{timerId}`:
/// `ResourceNotFoundException` (404).
async fn missing_managed(_: Authorized<LiveTvManagement>) -> ApiError {
    not_found()
}

/// `POST /LiveTv/Tuners/{tunerId}/Reset`: the id must start with the MD5
/// of the built-in service's type (else `ArgumentException`, 400) and name
/// a tuner after `_` (else Jellyfin's index error, 500); the built-in
/// service's reset does nothing (204).
async fn reset_tuner(
    _: Authorized<RequiresElevation>,
    Path(tuner_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let service = foxden_core::md5_guid(BUILT_IN_SERVICE_TYPE)
        .simple()
        .to_string();
    let mut parts = tuner_id.splitn(2, '_');
    let prefix = parts.next().unwrap_or_default();
    if !prefix.eq_ignore_ascii_case(&service) {
        return Err(ApiError::Exception(StatusCode::BAD_REQUEST));
    }
    if parts.next().is_none() {
        return Err(ApiError::Internal("the tuner id names no tuner".to_owned()));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /LiveTv/Tuners/Discover` (and the misspelt `Discvover`): no tuner
/// types to discover with.
async fn discover_tuners(
    _: Authorized<RequiresElevation>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    query.optional_bool("newDevicesOnly")?;
    negotiation.json(&Vec::<TunerHostInfo>::new())
}

/// `GET /LiveTv/TunerHosts/Types`: none (Jellyfin lists HDHomeRun and M3U).
async fn tuner_host_types(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&Vec::<NameIdPair>::new())
}

/// `POST /LiveTv/TunerHosts`: no tuner type matches
/// (`ResourceNotFoundException`, 404).
async fn add_tuner_host(
    _: Authorized<RequiresElevation>,
    body: Result<JsonBody<TunerHostInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("tunerHostInfo"))?;
    Err(not_found())
}

/// `DELETE /LiveTv/TunerHosts?id=`: removed from the stored configuration.
async fn delete_tuner_host(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<StatusCode, ApiError> {
    remove_configured(&state, "TunerHosts", query.get("id"))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /LiveTv/ListingProviders/Default`: `new ListingsProviderInfo()`.
async fn default_listing_provider(
    _: Authorized<LiveTvAccess>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let strings = |values: &[&str]| Some(values.iter().map(|value| (*value).to_owned()).collect());
    negotiation.json(&ListingsProviderInfo {
        news_categories: strings(&["news", "journalism", "documentary", "current affairs"]),
        sports_categories: strings(&["sports", "basketball", "baseball", "football"]),
        kids_categories: strings(&["kids", "family", "children", "childrens", "disney"]),
        movie_categories: strings(&["movie"]),
        enabled_tuners: Some(Vec::new()),
        enable_all_tuners: true,
        channel_mappings: Some(Vec::new()),
        ..ListingsProviderInfo::default()
    })
}

/// `POST /LiveTv/ListingProviders`: no provider type matches (404).
async fn add_listing_provider(
    _: Authorized<RequiresElevation>,
    body: Result<JsonBody<ListingsProviderInfo>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("listingsProviderInfo"))?;
    Err(not_found())
}

/// `DELETE /LiveTv/ListingProviders?id=`: removed from the stored
/// configuration.
async fn delete_listing_provider(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<StatusCode, ApiError> {
    remove_configured(&state, "ListingProviders", query.get("id"))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /LiveTv/ListingProviders/Lineups`: no provider (404).
async fn lineups(_: Authorized<LiveTvAccess>) -> ApiError {
    not_found()
}

/// `GET /LiveTv/ListingProviders/SchedulesDirect/Countries`: Jellyfin
/// relays Schedules Direct's country list; this server makes no such call
/// (ADR 0030), 404.
async fn schedules_direct_countries(_: Authorized<RequiresElevation>) -> ApiError {
    ApiError::Status(StatusCode::NOT_FOUND)
}

/// `GET /LiveTv/ChannelMappingOptions?providerId=`: no provider has the id
/// (Jellyfin's `First()` fails with 500; 404 here).
async fn channel_mapping_options(_: Authorized<RequiresElevation>) -> ApiError {
    not_found()
}

/// `POST /LiveTv/ChannelMappings`: as above, 404.
async fn set_channel_mapping(
    _: Authorized<RequiresElevation>,
    body: Result<JsonBody<SetChannelMappingDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    body.map_err(|rejection| rejection.for_parameter("dto"))?;
    Err(not_found())
}

/// Removes the entries of the `livetv` list `field` whose `Id` equals `id`
/// ignoring case, both missing counting as equal (Jellyfin's delete of
/// tuners and listing providers).
fn remove_configured(state: &AppState, field: &str, id: Option<&str>) -> Result<(), ApiError> {
    let options = live_tv_routes::live_tv_options(state)?;
    let mut json =
        serde_json::to_value(&options).map_err(|error| ApiError::Internal(error.to_string()))?;
    if let Some(Value::Array(entries)) = json.get_mut(field) {
        entries.retain(|entry| {
            let entry_id = entry.get("Id").and_then(Value::as_str);
            let same = match (entry_id, id) {
                (Some(entry_id), Some(id)) => entry_id.eq_ignore_ascii_case(id),
                (None, None) => true,
                _ => false,
            };
            !same
        });
    }
    NamedConfiguration::LiveTv.save(state, json)
}
