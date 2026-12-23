//! `TrickplayController`: a video's trickplay sets, as an HLS image
//! playlist (`TrickplayManager.GetHlsPlaylist`) and as tile sheets.

use std::path::Path;
use std::path::PathBuf;

use axum::extract::Path as RoutePath;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use axum::routing;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::TrickplayInfo;
use foxden_core::TrickplayLocation;
use foxden_core::mime_types;
use foxden_library::trickplay_placement;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::QueryParams;
use crate::http::file_response;
use crate::images::image_routes;
use crate::items::item_list;
use crate::items::items_request;
use crate::users::user_checks;

pub const TRICKPLAY_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/Trickplay/{width}/tiles.m3u8",
        endpoint: |filter| routing::on(filter, tiles_playlist),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Videos/{itemId}/Trickplay/{width}/{index}.jpg",
        endpoint: |filter| routing::on(filter, tile_sheet),
    },
];

/// `GET /Videos/{itemId}/Trickplay/{width}/tiles.m3u8`
/// (`GetTrickplayHlsPlaylist`): the set of `mediaSourceId`, else of the
/// item, if the user may see it (Jellyfin does not check: the playlist
/// carries the caller's token, but tells whether a hidden item exists).
async fn tiles_playlist(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    RoutePath((item_id, width)): RoutePath<(String, String)>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let item_id = user_checks::route_guid("itemId", &item_id)?;
    let width = image_routes::route_number::<i32>("width", &width)?;
    let source = items_request::optional_guid(&params, "mediaSourceId")?.unwrap_or(item_id);
    let source = item_list::visible_to_request(&state, &authorized.auth, ItemId::from_uuid(source))
        .await?
        .ok_or_else(not_found)?;
    let info = state.database.trickplay().get(source.id, width).await?;
    let token = authorized.auth.info.token.as_deref().unwrap_or_default();
    let Some(text) = info.and_then(|info| tiles_text(&info, token)) else {
        return Err(not_found());
    };
    let content_type = format!(
        "{}; charset=utf-8",
        mime_types::mime_type_or_octet_stream("playlist.m3u8")
    );
    file_response::content(text.into_bytes(), &content_type)
}

/// `GET /Videos/{itemId}/Trickplay/{width}/{index}.jpg`
/// (`GetTrickplayTileImage`): one tile sheet of an item the user may see.
async fn tile_sheet(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    RoutePath((item_id, width, sheet)): RoutePath<(String, String, String)>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let item_id = user_checks::route_guid("itemId", &item_id)?;
    let width = image_routes::route_number::<i32>("width", &width)?;
    // The segment is mounted whole (`{index.jpg}`).
    let Some(index) = sheet.strip_suffix(".jpg") else {
        return Err(not_found());
    };
    let index = image_routes::route_number::<i32>("index", index)?;
    let source = items_request::optional_guid(&params, "mediaSourceId")?.unwrap_or(item_id);
    let item = item_list::visible_to_request(&state, &authorized.auth, ItemId::from_uuid(source))
        .await?
        .ok_or_else(not_found)?;
    let Some(info) = state.database.trickplay().get(item.id, width).await? else {
        return Err(not_found());
    };
    let Some(path) = sheet_path(&state, &item, &info, index).await? else {
        return Err(not_found());
    };
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Err(not_found());
    }
    // `PhysicalFile`, with a bare `attachment` disposition.
    let mut response =
        file_response::physical_file(&method, &headers, &path, "image/jpeg", None).await?;
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment"),
    );
    Ok(response)
}

/// Where sheet `index` of `info` is: in the trickplay folder the item's
/// library uses (`SaveTrickplayWithMedia`); `None` for an item without a
/// path.
async fn sheet_path(
    state: &AppState,
    item: &Item,
    info: &TrickplayInfo,
    index: i32,
) -> Result<Option<PathBuf>, ApiError> {
    let Some(media) = item.path.as_deref() else {
        return Ok(None);
    };
    let location = match item.links.top_parent_id {
        Some(library) => state
            .database
            .libraries()
            .get(library)
            .await?
            .map_or(TrickplayLocation::DataFolder, |library| {
                trickplay_placement::location(&library.options)
            }),
        None => TrickplayLocation::DataFolder,
    };
    let folder =
        state
            .environment
            .paths
            .trickplay
            .found_folder(item.id, Path::new(media), location);
    Ok(Some(
        folder.join(info.folder_name()).join(format!("{index}.jpg")),
    ))
}

/// The playlist text, `None` for a set without thumbnails.
fn tiles_text(info: &TrickplayInfo, token: &str) -> Option<String> {
    use std::fmt::Write;

    if info.thumbnail_count <= 0 {
        return None;
    }
    let per_sheet = info.tiles_per_sheet();
    let sheets = info.sheet_count();
    let thumbnail_seconds = f64::from(info.interval) / 1000.0;
    let mut text = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:{sheets}\n#EXT-X-VERSION:7\n\
         #EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-IMAGES-ONLY\n"
    );
    let source_id = info.item_id.as_uuid().simple();
    for sheet in 0..sheets {
        // Every sheet but the last is full.
        let thumbnails = if sheet == sheets - 1 {
            info.thumbnail_count - sheet * per_sheet
        } else {
            per_sheet
        };
        let _ = write!(
            text,
            "#EXTINF:{},\n#EXT-X-TILES:RESOLUTION={}x{},LAYOUT={}x{},DURATION={}\n\
             {sheet}.jpg?MediaSourceId={source_id}&ApiKey={token}\n",
            decimal(thumbnail_seconds * f64::from(thumbnails)),
            info.width,
            info.height,
            info.tile_width,
            info.tile_height,
            decimal(thumbnail_seconds),
        );
    }
    text.push_str("#EXT-X-ENDLIST\n");
    Some(text)
}

/// .NET's `{0:0.###}`: at most three decimals, no trailing zeros.
fn decimal(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

fn not_found() -> ApiError {
    ApiError::Status(StatusCode::NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[test]
    fn the_playlist_is_jellyfins() {
        let info = TrickplayInfo {
            item_id: ItemId::from_uuid(Uuid::from_u128(0xab)),
            width: 320,
            height: 180,
            tile_width: 10,
            tile_height: 10,
            thumbnail_count: 105,
            interval: 2500,
            bandwidth: 1000,
        };
        let id = "000000000000000000000000000000ab";
        let expected = format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-VERSION:7\n#EXT-X-MEDIA-SEQUENCE:1\n\
             #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-IMAGES-ONLY\n\
             #EXTINF:250,\n#EXT-X-TILES:RESOLUTION=320x180,LAYOUT=10x10,DURATION=2.5\n\
             0.jpg?MediaSourceId={id}&ApiKey=t\n\
             #EXTINF:12.5,\n#EXT-X-TILES:RESOLUTION=320x180,LAYOUT=10x10,DURATION=2.5\n\
             1.jpg?MediaSourceId={id}&ApiKey=t\n#EXT-X-ENDLIST\n"
        );
        assert_eq!(tiles_text(&info, "t").as_deref(), Some(expected.as_str()));
        let empty = TrickplayInfo {
            thumbnail_count: 0,
            ..info
        };
        assert_eq!(tiles_text(&empty, "t"), None);
    }

    #[test]
    fn decimals_follow_dotnet() {
        assert_eq!(decimal(10.0), "10");
        assert_eq!(decimal(2.5), "2.5");
        assert_eq!(decimal(1.0 / 3.0), "0.333");
        assert_eq!(decimal(0.0), "0");
    }
}
