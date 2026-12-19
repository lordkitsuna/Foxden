//! `ChannelsController` (`Jellyfin.Api/Controllers/ChannelsController.cs`)
//! without plugins (ADR 0030): channels come only from plugins, so there
//! are none.

use axum::extract::Path;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_model::generated::objects::ChannelFeatures;

use crate::ApiError;
use crate::ApiRoute;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::live_tv_routes;
use crate::users::user_checks;

/// The Channels routes.
pub const CHANNELS_ROUTES: &[ApiRoute] = &[
    ApiRoute::new(Method::GET, "/Channels", |filter| {
        routing::on(filter, empty_items)
    }),
    ApiRoute::new(Method::GET, "/Channels/Features", |filter| {
        routing::on(filter, all_features)
    }),
    ApiRoute::new(Method::GET, "/Channels/Items/Latest", |filter| {
        routing::on(filter, empty_items)
    }),
    ApiRoute::new(Method::GET, "/Channels/{channelId}/Features", |filter| {
        routing::on(filter, missing_channel)
    }),
    ApiRoute::new(Method::GET, "/Channels/{channelId}/Items", |filter| {
        routing::on(filter, missing_channel)
    }),
];

/// `GET /Channels` and `/Channels/Items/Latest`: none, from `startIndex`.
async fn empty_items(
    _: Authorized<DefaultPolicy>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    live_tv_routes::empty_item_page(&query, &negotiation)
}

/// `GET /Channels/Features`: none.
async fn all_features(
    _: Authorized<DefaultPolicy>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&Vec::<ChannelFeatures>::new())
}

/// `GET /Channels/{channelId}/Features` and `/Items`: no channel has the
/// id, and Jellyfin's provider lookup rejects the missing channel
/// (`ArgumentNullException`, 400).
async fn missing_channel(_: Authorized<DefaultPolicy>, Path(channel_id): Path<String>) -> ApiError {
    match user_checks::route_guid("channelId", &channel_id) {
        Ok(_) => ApiError::Exception(StatusCode::BAD_REQUEST),
        Err(error) => error,
    }
}
