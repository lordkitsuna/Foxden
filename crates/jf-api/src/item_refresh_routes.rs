//! `ItemRefreshController`: `POST /Items/{itemId}/Refresh` queues a
//! metadata refresh of the item and everything under it, run by the next
//! library scan (P13.1a), and answers at once.

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_core::ItemId;
use jf_core::RefreshOptions;
use jf_library::build::RefreshScope;
use jf_model::generated::enums;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::item_list;
use crate::user_checks;

/// The item refresh routes.
pub const ITEM_REFRESH_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/Items/{itemId}/Refresh",
    endpoint: |filter| routing::on(filter, refresh_item),
}];

/// `POST /Items/{itemId}/Refresh` (`RefreshItem`). `regenerateTrickplay`
/// is bound (an invalid value is a 400) but unused: there is no
/// trickplay yet.
async fn refresh_item(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    params: QueryParams,
    RoutePath(raw_id): RoutePath<String>,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &raw_id)?);
    let options = refresh_options(&params)?;
    let _: Option<bool> = params.optional_bool("regenerateTrickplay")?;
    let Some(item) = item_list::visible_to_request(&state, &authorized.auth, id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    state.scans.request_refresh(RefreshScope {
        root: item.id,
        options,
    });
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The modes and replace flags of a refresh request (`None` and `false`
/// when absent).
///
/// # Errors
/// A value that does not bind (a 400).
fn refresh_options(params: &QueryParams) -> Result<RefreshOptions, ApiError> {
    let mode = |name| -> Result<jf_core::MetadataRefreshMode, ApiError> {
        let wire: Option<enums::MetadataRefreshMode> = params.optional(name)?;
        Ok(wire.map_or(jf_core::MetadataRefreshMode::None, core_mode))
    };
    Ok(RefreshOptions {
        metadata: mode("metadataRefreshMode")?,
        images: mode("imageRefreshMode")?,
        replace_all_metadata: params.optional_bool("replaceAllMetadata")?.unwrap_or(false),
        replace_all_images: params.optional_bool("replaceAllImages")?.unwrap_or(false),
    })
}

fn core_mode(mode: enums::MetadataRefreshMode) -> jf_core::MetadataRefreshMode {
    match mode {
        enums::MetadataRefreshMode::None => jf_core::MetadataRefreshMode::None,
        enums::MetadataRefreshMode::ValidationOnly => jf_core::MetadataRefreshMode::ValidationOnly,
        enums::MetadataRefreshMode::Default => jf_core::MetadataRefreshMode::Default,
        enums::MetadataRefreshMode::FullRefresh => jf_core::MetadataRefreshMode::FullRefresh,
    }
}
