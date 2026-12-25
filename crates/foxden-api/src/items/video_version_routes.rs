//! The version endpoints of `VideosController`
//! (`Jellyfin.Api/Controllers/VideosController.cs`) as ADR 0080 answers
//! them: a video's versions come from its files' names, which the *arr
//! manager owns, so there are no additional parts (no multi-part files,
//! ADR 0003), no linked sources to remove and nothing to merge.

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_model::JfGuid;
use foxden_model::generated::objects::BaseItemDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::UserItemTarget;
use crate::playback::media_info_routes;
use crate::users::user_checks;

/// The video version routes.
pub const VIDEO_VERSION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/AdditionalParts",
        endpoint: |filter| routing::on(filter, additional_parts),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Videos/{itemId}/AlternateSources",
        endpoint: |filter| routing::on(filter, delete_alternate_sources),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Videos/MergeVersions",
        endpoint: |filter| routing::on(filter, merge_versions),
    },
];

/// `GET /Videos/{itemId}/AdditionalParts` (`GetAdditionalPart`): always
/// empty, for any item the user can see (multi-part files are separate
/// items). The empty id is Jellyfin's root folder, which has none either.
async fn additional_parts(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    target: UserItemTarget,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let item_id = target.item_id.filter(|id| !id.is_nil());
    if item_id.is_some() {
        media_info_routes::user_and_item(&state, &authorized.auth.info, target.user_id, item_id)
            .await?;
    }
    negotiation.json(&BaseItemDtoQueryResult::default())
}

/// `DELETE /Videos/{itemId}/AlternateSources` (`DeleteAlternateSources`):
/// it unlinks merged versions, which never exist here, and leaves the
/// versions found by file name, as Jellyfin's does; so nothing changes
/// (204). Anything but a video the caller can see is a 404.
async fn delete_alternate_sources(
    authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    target: UserItemTarget,
) -> Result<Response, ApiError> {
    let (_, item) =
        media_info_routes::user_and_item(&state, &authorized.auth.info, None, target.item_id)
            .await?;
    if !item.kind.is_video() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /Videos/MergeVersions?ids=` (`MergeVersions`): refused, nothing
/// is merged; versions are files named for them beside the main file.
/// `ids` is still required, as in Jellyfin.
async fn merge_versions(
    _: Authorized<RequiresElevation>,
    params: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    if params.comma_list::<JfGuid>("ids").is_empty() {
        return Err(ApiError::Validation(vec![(
            "ids".to_owned(),
            vec!["The ids field is required.".to_owned()],
        )]));
    }
    let text = "Merging versions is not supported: name a version's file as the main file \
                with \" - name\" at the end, beside it, and rescan.";
    user_checks::status_text(&negotiation, StatusCode::BAD_REQUEST, text)
}
