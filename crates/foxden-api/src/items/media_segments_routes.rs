//! `MediaSegmentsController`
//! (`Jellyfin.Api/Controllers/MediaSegmentsController.cs`): an item's
//! skippable segments. Jellyfin has none without a segment plugin; here
//! they come from chapter names (ADR 0031, extension `ChapterSegments`)
//! and from comparing a season's audio (`segment_detection`, extension
//! `AudioSegments`); chapter names win for a type both give.

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use foxden_core::ChapterSegment;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::SegmentKind;
use foxden_model::JfGuid;
use foxden_model::generated::enums::MediaSegmentType;
use foxden_model::generated::objects::MediaSegmentDto;
use foxden_model::generated::objects::MediaSegmentDtoQueryResult;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::item_list;
use crate::library::segment_detection::AUDIO_PROVIDER_NAME;
use crate::users::user_checks;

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
    for dto in segments(&state, &item).await? {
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

/// The item's segments by start: from chapter names, and from audio for
/// the types chapter names have not given.
async fn segments(state: &AppState, item: &Item) -> Result<Vec<MediaSegmentDto>, ApiError> {
    let chapters = chapter_segments(state, item).await?;
    let mut found: Vec<MediaSegmentDto> = Vec::new();
    for segment in &chapters {
        let id = segment_id(item.id, segment.kind, segment.start_ticks);
        found.push(segment_dto(item.id, id, *segment));
    }
    let audio_on = state.config.extensions().audio_segments
        && !provider_disabled(state, item.links.top_parent_id, AUDIO_PROVIDER_NAME).await?;
    if audio_on {
        for stored in state.database.media_segments().of_item(item.id).await? {
            let from_chapters = chapters.iter().any(|segment| segment.kind == stored.kind);
            if stored.provider_id == AUDIO_PROVIDER_NAME && !from_chapters {
                let segment = ChapterSegment {
                    kind: stored.kind,
                    start_ticks: stored.start_ticks,
                    end_ticks: stored.end_ticks,
                };
                found.push(segment_dto(item.id, stored.id, segment));
            }
        }
    }
    found.sort_by_key(|segment| segment.start_ticks);
    Ok(found)
}

/// Whether `library` lists the provider `name` in
/// `DisabledMediaSegmentProviders` (by the MD5 of the lower-cased name,
/// as Jellyfin's `GetProviderId`).
///
/// # Errors
/// The database fails.
pub(crate) async fn provider_disabled(
    state: &AppState,
    library: Option<ItemId>,
    name: &str,
) -> Result<bool, ApiError> {
    let Some(library_id) = library else {
        return Ok(false);
    };
    let Some(library) = state.database.libraries().get(library_id).await? else {
        return Ok(false);
    };
    let provider_id = foxden_core::md5_guid(&name.to_lowercase())
        .simple()
        .to_string();
    let disabled = &library.options.disabled_media_segment_providers;
    Ok(disabled
        .iter()
        .any(|id| id.eq_ignore_ascii_case(&provider_id)))
}

/// A segment's id, fixed by item, kind and start.
pub(crate) fn segment_id(item: ItemId, kind: SegmentKind, start_ticks: i64) -> Uuid {
    let key = format!("{}{}{start_ticks}", item.as_uuid().simple(), kind.as_str());
    foxden_core::md5_guid(&key)
}

/// The item's chapter segments, unless the extension is off or its
/// library disables the provider.
async fn chapter_segments(state: &AppState, item: &Item) -> Result<Vec<ChapterSegment>, ApiError> {
    if !state.config.extensions().chapter_segments
        || provider_disabled(state, item.links.top_parent_id, CHAPTER_PROVIDER_NAME).await?
    {
        return Ok(Vec::new());
    }
    let media = state.database.items().media_of(&[item.id]).await?;
    Ok(media
        .get(&item.id)
        .map(|media| foxden_core::chapter_segments(&media.chapters, item.run_time_ticks))
        .unwrap_or_default())
}

/// The API's view of `segment`.
fn segment_dto(item: ItemId, id: Uuid, segment: ChapterSegment) -> MediaSegmentDto {
    let kind = match segment.kind {
        SegmentKind::Intro => MediaSegmentType::Intro,
        SegmentKind::Outro => MediaSegmentType::Outro,
        SegmentKind::Recap => MediaSegmentType::Recap,
        SegmentKind::Preview => MediaSegmentType::Preview,
    };
    MediaSegmentDto {
        id: JfGuid::from(id),
        item_id: JfGuid::from(item.as_uuid()),
        r#type: kind,
        start_ticks: segment.start_ticks,
        end_ticks: segment.end_ticks,
    }
}
