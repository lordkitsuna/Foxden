//! `DevicesController` (`Jellyfin.Api/Controllers/DevicesController.cs`,
//! `RequiresElevation`): device sessions and their options.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_db::DeviceListing;
use foxden_model::JfGuid;
use foxden_model::generated::objects::DeviceInfoDto;
use foxden_model::generated::objects::DeviceInfoDtoQueryResult;
use foxden_model::generated::objects::DeviceOptionsDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::sessions::session_events;
use crate::sessions::session_registry;
use crate::users::user_checks;

/// The Devices routes.
pub const DEVICE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Devices",
        endpoint: |filter| routing::on(filter, devices),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Devices",
        endpoint: |filter| routing::on(filter, delete_device),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Devices/Info",
        endpoint: |filter| routing::on(filter, device_info),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Devices/Options",
        endpoint: |filter| routing::on(filter, device_options),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Devices/Options",
        endpoint: |filter| routing::on(filter, update_device_options),
    },
];

/// `ToDeviceInfo` + `ToDeviceInfoDto`: `Capabilities` is always a new
/// `ClientCapabilities` (Jellyfin never copies the reported ones), but
/// `IconUrl` comes from them; `AccessToken` is never set.
fn to_device_info(state: &AppState, device: DeviceListing) -> DeviceInfoDto {
    let icon_url = state.sessions.icon_url(&device.device_id);
    DeviceInfoDto {
        app_name: Some(device.app_name),
        app_version: Some(device.app_version),
        capabilities: session_registry::default_capabilities(),
        custom_name: device.custom_name,
        date_last_activity: Some(device.date_last_activity.into()),
        icon_url,
        id: Some(device.device_id),
        last_user_id: Some(JfGuid::from(device.user_id)),
        last_user_name: Some(device.user_name),
        name: Some(device.device_name),
        ..DeviceInfoDto::default()
    }
}

/// `GET /Devices?userId=`: every device session, or (for a user) those the
/// user may use (`CanAccessDevice`); an unknown user is 404.
async fn devices(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    auth: RequestAuth,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let named = query.optional::<JfGuid>("userId")?.map(JfGuid::into_uuid);
    let caller = auth
        .principal()
        .map_or_else(Uuid::nil, user_checks::principal_user_id);
    let user_id = named.filter(|id| !id.is_nil()).unwrap_or(caller);
    let mut listing = state.database.devices().list().await?;
    if !user_id.is_nil() {
        let Some(user) = user_checks::find_user(&state, user_id).await? else {
            return Err(ApiError::Exception(StatusCode::NOT_FOUND));
        };
        listing.retain(|device| user_checks::can_access_device(&state, &user, &device.device_id));
    }
    let items: Vec<DeviceInfoDto> = listing
        .into_iter()
        .map(|device| to_device_info(&state, device))
        .collect();
    negotiation.json(&DeviceInfoDtoQueryResult {
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        items,
        start_index: 0,
    })
}

/// `GET /Devices/Info?id=`: the device's most recently active session.
async fn device_info(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let id = query.required("id")?;
    let Some(device) = state.database.devices().newest(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    negotiation.json(&to_device_info(&state, device))
}

/// `GET /Devices/Options?id=`: 404 when none were stored.
async fn device_options(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let id = query.required("id")?;
    let Some(options) = state.database.devices().options(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    negotiation.json(&DeviceOptionsDto {
        custom_name: options.custom_name,
        device_id: Some(options.device_id),
        id: options.id,
    })
}

/// `POST /Devices/Options?id=` (body `deviceOptions`): stores `CustomName`
/// (null clears it) and updates the device's live sessions.
async fn update_device_options(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
    body: Result<JsonBody<DeviceOptionsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = query.required("id")?.to_owned();
    let JsonBody(options) = body.map_err(|rejection| rejection.for_parameter("deviceOptions"))?;
    let custom_name = options.custom_name.as_deref();
    state
        .database
        .devices()
        .set_custom_name(&id, custom_name)
        .await?;
    state.sessions.apply_custom_name(&id, custom_name);
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Devices?id=`: logs out every session of the device (404 when it
/// has none).
async fn delete_device(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let id = query.required("id")?;
    if state.database.devices().delete_device(id).await? == 0 {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    session_events::end_device_sessions(&state, id);
    Ok(StatusCode::NO_CONTENT.into_response())
}
