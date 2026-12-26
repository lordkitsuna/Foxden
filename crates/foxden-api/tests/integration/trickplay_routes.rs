//! P19.1a: trickplay sets served as Jellyfin's `TrickplayController` and
//! `Trickplay` DTO field serve them.

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::TrickplayInfo;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

/// Heat's 320 set: 105 thumbnails, so two sheets; only `0.jpg` is on disk.
async fn heat_set(f: &Fixture) -> TrickplayInfo {
    let info = TrickplayInfo {
        item_id: f.heat.id,
        width: 320,
        height: 134,
        tile_width: 10,
        tile_height: 10,
        thumbnail_count: 105,
        interval: 10_000,
        bandwidth: 13_457,
    };
    f.database.trickplay().save(&info).await.expect("saves");
    let folder = foxden_core::trickplay_item_dir(&f.data_path.join("trickplay"), f.heat.id)
        .join(info.folder_name());
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("0.jpg"), b"sheet zero").expect("a sheet");
    info
}

#[foxden_test_database::test]
async fn the_tiles_playlist(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat_set(&f).await;
    let heat = f.heat.id.as_uuid().simple();
    let (status, body) = common::get(
        &f,
        "admin-token",
        &format!("/Videos/{heat}/Trickplay/320/tiles.m3u8"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let expected = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXT-X-VERSION:7\n#EXT-X-MEDIA-SEQUENCE:1\n\
         #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-IMAGES-ONLY\n\
         #EXTINF:1000,\n#EXT-X-TILES:RESOLUTION=320x134,LAYOUT=10x10,DURATION=10\n\
         0.jpg?MediaSourceId={heat}&ApiKey=admin-token\n\
         #EXTINF:50,\n#EXT-X-TILES:RESOLUTION=320x134,LAYOUT=10x10,DURATION=10\n\
         1.jpg?MediaSourceId={heat}&ApiKey=admin-token\n#EXT-X-ENDLIST\n"
    );
    assert_eq!(body, expected);
    let request = Request::builder()
        .uri(format!("/Videos/{heat}/Trickplay/320/tiles.m3u8"))
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/vnd.apple.mpegurl; charset=utf-8"
    );
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Videos/{heat}/Trickplay/640/tiles.m3u8"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no such width");
    let (status, _) = common::get(
        &f,
        "erin-token",
        &format!("/Videos/{heat}/Trickplay/320/tiles.m3u8"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "not in her libraries (stricter than Jellyfin)"
    );
}

#[foxden_test_database::test]
async fn tile_sheets(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat_set(&f).await;
    let heat = f.heat.id.as_uuid().simple();
    let request = Request::builder()
        .uri(format!("/Videos/{heat}/Trickplay/320/0.jpg"))
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(headers[header::CONTENT_DISPOSITION], "attachment");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    assert_eq!(&bytes[..], b"sheet zero");
    for uri in [
        format!("/Videos/{heat}/Trickplay/320/1.jpg"),
        format!("/Videos/{heat}/Trickplay/640/0.jpg"),
    ] {
        let (status, _) = common::get(&f, "admin-token", &uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
}

#[foxden_test_database::test]
async fn the_trickplay_field(pool: PgPool) {
    let f = common::fixture(pool).await;
    heat_set(&f).await;
    let admin = f.users[0].simple();
    let heat = f.heat.id.as_uuid().simple().to_string();
    let alien = f.alien.id.as_uuid().simple();
    let uri = format!("/Items?userId={admin}&ids={heat},{alien}&fields=Trickplay");
    let listed = common::list(&f, "admin-token", &uri).await;
    let field = |name: &str| -> Value {
        listed["Items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["Name"] == name)
            .expect("listed")["Trickplay"]
            .clone()
    };
    let mut expected = serde_json::Map::new();
    expected.insert(
        heat,
        json!({"320": {
            "Width": 320, "Height": 134, "TileWidth": 10, "TileHeight": 10,
            "ThumbnailCount": 105, "Interval": 10000, "Bandwidth": 13457
        }}),
    );
    assert_eq!(field("Heat"), Value::Object(expected));
    assert_eq!(field("Alien"), json!({}), "asked for, so present");
    let uri = format!("/Items?userId={admin}&ids={alien}");
    let listed = common::list(&f, "admin-token", &uri).await;
    assert!(
        listed["Items"][0].get("Trickplay").is_none(),
        "not asked for"
    );
}

/// The sheet `0.jpg` of Heat's 320 set as `app` serves it.
async fn sheet_zero(app: &axum::Router, f: &Fixture) -> (StatusCode, Vec<u8>) {
    let heat = f.heat.id.as_uuid().simple();
    let request = Request::builder()
        .uri(format!("/Videos/{heat}/Trickplay/320/0.jpg"))
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, bytes.to_vec())
}

#[foxden_test_database::test]
async fn sets_move_to_a_new_trickplay_folder(pool: PgPool) {
    use std::sync::Arc;

    use foxden_api::ServerEnvironment;
    use foxden_api::trickplay_storage;
    use foxden_core::TrickplayStore;
    use tokio_util::sync::CancellationToken;

    let f = common::fixture(pool).await;
    let info = heat_set(&f).await;
    let old = f.data_path.join("trickplay");
    let new = f.data_path.join("elsewhere").join("trickplay");
    let store = TrickplayStore::in_folder(&new).moving_from(&old);
    let paths = f.state.environment.paths.clone().with_trickplay(store);
    let mut state = f.state.clone();
    state.environment = Arc::new(ServerEnvironment::new(paths, CancellationToken::new()));
    let app = foxden_api::api_router(state.clone());

    assert_eq!(
        sheet_zero(&app, &f).await,
        (StatusCode::OK, b"sheet zero".to_vec()),
        "served from the old folder before the move"
    );
    trickplay_storage::move_sets(&state, &CancellationToken::new()).await;
    let moved = foxden_core::trickplay_item_dir(&new, f.heat.id)
        .join(info.folder_name())
        .join("0.jpg");
    assert!(moved.is_file(), "moved to the new folder");
    assert!(!old.exists(), "the emptied old folder is gone");
    assert_eq!(
        std::fs::read_to_string(f.data_path.join("trickplay-root")).expect("recorded"),
        format!("{}\n", new.display()),
        "the new folder is recorded"
    );
    assert_eq!(
        sheet_zero(&app, &f).await,
        (StatusCode::OK, b"sheet zero".to_vec()),
        "served from the new folder"
    );
}

/// A set only beside the media (one Jellyfin left, not yet copied in) is
/// served from there, read only (ADR 0070); the server's folder wins.
#[foxden_test_database::test]
async fn sheets_beside_the_media_are_read(pool: PgPool) {
    let f = common::fixture(pool).await;
    let info = heat_set(&f).await;
    let media = tempfile::tempdir().expect("a folder");
    let file = media.path().join("Heat (1995).mkv");
    std::fs::write(&file, b"x").expect("a file");
    let mut heat = f.heat.clone();
    heat.path = Some(file.to_string_lossy().into_owned());
    f.database.items().save(&heat).await.expect("saved");
    let beside = file.with_extension("trickplay").join(info.folder_name());
    std::fs::create_dir_all(&beside).expect("a folder");
    std::fs::write(beside.join("0.jpg"), b"beside zero").expect("a sheet");
    std::fs::write(beside.join("1.jpg"), b"beside one").expect("a sheet");
    assert_eq!(
        sheet_zero(&f.app, &f).await,
        (StatusCode::OK, b"sheet zero".to_vec()),
        "the server's sheet first"
    );
    let id = f.heat.id.as_uuid().simple();
    let (status, body) = common::get(
        &f,
        "admin-token",
        &format!("/Videos/{id}/Trickplay/320/1.jpg"),
    )
    .await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "beside one"),
        "a sheet only beside the media"
    );
    assert_eq!(
        std::fs::read(beside.join("1.jpg")).expect("still there"),
        b"beside one",
        "left as it is"
    );
}
