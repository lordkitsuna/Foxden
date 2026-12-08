//! `MediaSegmentsController`
//! (`Jellyfin.Api/Controllers/MediaSegmentsController.cs`): an item's
//! skippable segments. Jellyfin has none without a segment plugin; here
//! they come from chapter names (ADR 0031, extension `ChapterSegments`).

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use jf_core::ChapterSegment;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::SegmentKind;
use jf_model::JfGuid;
use jf_model::generated::enums::MediaSegmentType;
use jf_model::generated::objects::MediaSegmentDto;
use jf_model::generated::objects::MediaSegmentDtoQueryResult;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::item_list;
use crate::user_checks;

/// The segment provider's name; its id (MD5 of the lower-cased name, as
/// Jellyfin's `GetProviderId`) can be listed in a library's
/// `DisabledMediaSegmentProviders`.
pub const CHAPTER_PROVIDER_NAME: &str = "Chapter Names";

/// The MediaSegments routes.
pub const MEDIA_SEGMENTS_ROUTES: &[ApiRoute] = &[ApiRoute::new(
    Method::GET,
    "/MediaSegments/{itemId}",
    |filter| routing::on(filter, item_segments),
)];

/// `GET /MediaSegments/{itemId}?includeSegmentTypes=`: the item's
/// segments in order (404 for an item the caller cannot see), only the
/// types asked for when any are (repeated or comma-separated).
async fn item_segments(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(item_id): Path<String>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let id = ItemId::from_uuid(user_checks::route_guid("itemId", &item_id)?);
    let Some(item) = item_list::visible_to_request(&state, &authorized.auth, id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let wanted: Option<Vec<MediaSegmentType>> = query.joined("includeSegmentTypes").map(|joined| {
        joined
            .split(',')
            .filter_map(|name| name.trim().parse::<MediaSegmentType>().ok())
            .collect()
    });
    let mut items = Vec::new();
    for segment in chapter_segments(&state, &item).await? {
        let dto = segment_dto(&item, segment);
        if wanted
            .as_ref()
            .is_none_or(|types| types.contains(&dto.r#type))
        {
            items.push(dto);
        }
    }
    negotiation.json(&MediaSegmentDtoQueryResult {
        total_record_count: i32::try_from(items.len()).unwrap_or(i32::MAX),
        start_index: 0,
        items,
    })
}

/// The item's chapter segments, unless the extension is off or its
/// library disables the provider.
async fn chapter_segments(state: &AppState, item: &Item) -> Result<Vec<ChapterSegment>, ApiError> {
    if !state.config.extensions().chapter_segments {
        return Ok(Vec::new());
    }
    if let Some(library_id) = item.links.top_parent_id
        && let Some(library) = state.database.libraries().get(library_id).await?
    {
        let provider_id = jf_core::md5_guid(&CHAPTER_PROVIDER_NAME.to_lowercase())
            .simple()
            .to_string();
        let disabled = &library.options.disabled_media_segment_providers;
        if disabled
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&provider_id))
        {
            return Ok(Vec::new());
        }
    }
    let media = state.database.items().media_of(&[item.id]).await?;
    Ok(media
        .get(&item.id)
        .map(|media| jf_core::chapter_segments(&media.chapters, item.run_time_ticks))
        .unwrap_or_default())
}

/// The API's view of `segment`; its id is fixed by item, kind and start.
fn segment_dto(item: &Item, segment: ChapterSegment) -> MediaSegmentDto {
    let kind = match segment.kind {
        SegmentKind::Intro => MediaSegmentType::Intro,
        SegmentKind::Outro => MediaSegmentType::Outro,
        SegmentKind::Recap => MediaSegmentType::Recap,
        SegmentKind::Preview => MediaSegmentType::Preview,
    };
    let key = format!(
        "{}{}{}",
        item.id.as_uuid().simple(),
        segment.kind.as_str(),
        segment.start_ticks
    );
    MediaSegmentDto {
        id: JfGuid::from(jf_core::md5_guid(&key)),
        item_id: JfGuid::from(item.id.as_uuid()),
        r#type: kind,
        start_ticks: segment.start_ticks,
        end_ticks: segment.end_ticks,
    }
}
