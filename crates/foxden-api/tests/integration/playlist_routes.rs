//! `PlaylistsController` without item lists, through the API router.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

/// An album with two songs in a music library.
struct Music {
    album: Item,
    songs: [Item; 2],
}

async fn with_music(f: &Fixture) -> Music {
    let library = common::add_library(f, "Music", LibraryType::Music).await;
    let album = common::item(
        ItemKind::MusicAlbum,
        "/music/Album",
        "Album",
        Some(&library),
    );
    common::save_under(f, &album, &library).await;
    let mut songs = Vec::new();
    for number in 1..=2 {
        let path = format!("/music/Album/{number}.flac");
        let mut song = common::item(
            ItemKind::Audio,
            &path,
            &format!("Song {number}"),
            Some(&album),
        );
        song.is_folder = false;
        song.media_type = Some(MediaType::Audio);
        common::save_under(f, &song, &album).await;
        songs.push(song);
    }
    Music {
        album,
        songs: songs.try_into().expect("two songs"),
    }
}

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

fn user(f: &Fixture, index: usize) -> String {
    f.users[index].simple().to_string()
}

/// A JSON 200 response.
async fn json_ok(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

/// Creates a playlist; its id.
async fn create(f: &Fixture, token: &str, body: &Value) -> String {
    let (status, text) = common::post(f, token, "/Playlists", body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let result: Value = serde_json::from_str(&text).expect("JSON");
    result["Id"].as_str().expect("an id").to_owned()
}

async fn stored(f: &Fixture, id: &str) -> Item {
    let uuid = id.parse().expect("a GUID");
    f.database
        .items()
        .get(ItemId::from_uuid(uuid))
        .await
        .expect("reads")
        .expect("stored")
}

fn status(result: &(StatusCode, String)) -> StatusCode {
    result.0
}

#[foxden_test_database::test]
async fn create_and_read(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let body = json!({"Name": "Mix", "Ids": [id(&music.songs[1]), id(&music.album)]});
    let mix = create(&f, "admin-token", &body).await;
    let playlist = stored(&f, &mix).await;
    assert_eq!(playlist.kind, ItemKind::Playlist);
    assert_eq!(
        playlist.media_type,
        Some(MediaType::Audio),
        "from the first song"
    );
    assert!(
        playlist
            .path
            .as_deref()
            .is_some_and(|path| path.ends_with("data/playlists/Mix"))
    );
    assert!(playlist.dates.date_last_media_added.is_some());
    let folder = stored(
        &f,
        &playlist
            .links
            .parent_id
            .expect("a parent")
            .as_uuid()
            .simple()
            .to_string(),
    )
    .await;
    assert_eq!(
        (folder.kind, folder.names.name.as_str()),
        (ItemKind::PlaylistsFolder, "Playlists")
    );
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{mix}")).await;
    let expected = json!({
        "OpenAccess": false,
        "Shares": [],
        "ItemIds": [id(&music.songs[1]), id(&music.songs[0])]
    });
    assert_eq!(dto, expected, "the album's songs, without the repeat");
    let mut photo = common::item(
        ItemKind::Photo,
        "/movies/still.jpg",
        "Still",
        Some(&f.movies),
    );
    photo.is_folder = false;
    common::save_under(&f, &photo, &f.movies).await;
    let body = json!({"Name": "Odd", "Ids": [id(&photo), id(&music.songs[0])]});
    let odd = create(&f, "admin-token", &body).await;
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{odd}")).await;
    assert_eq!(
        dto["ItemIds"],
        json!([id(&music.songs[0])]),
        "photos can't be in playlists"
    );
    f.database
        .items()
        .delete(music.songs[0].id)
        .await
        .expect("deletes");
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{odd}")).await;
    assert_eq!(dto["ItemIds"], json!([]), "only items that exist");
    let again = create(&f, "admin-token", &json!({"Name": "Mix"})).await;
    assert_ne!(again, mix, "a second Mix");
    assert!(
        stored(&f, &again)
            .await
            .path
            .is_some_and(|path| path.ends_with("Mix1"))
    );
    let uri = format!("/Playlists?name=Films&ids={}&mediaType=Video", id(&f.heat));
    let (status, text) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let films: Value = serde_json::from_str(&text).expect("JSON");
    let films = films["Id"].as_str().expect("an id");
    assert_eq!(stored(&f, films).await.media_type, Some(MediaType::Video));
}

#[foxden_test_database::test]
async fn creation_checks(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let empty = create(&f, "admin-token", &json!({"Name": "Empty"})).await;
    assert_eq!(
        stored(&f, &empty).await.media_type,
        Some(MediaType::Audio),
        "the default"
    );
    let album = create(
        &f,
        "admin-token",
        &json!({"Name": "A", "Ids": [id(&music.album)]}),
    )
    .await;
    assert_eq!(stored(&f, &album).await.media_type, Some(MediaType::Audio));
    let unknown = json!({"Name": "X", "Ids": ["00000000000000000000000000000001"]});
    assert_eq!(
        status(&common::post(&f, "admin-token", "/Playlists", &unknown).await),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(&common::post(&f, "admin-token", "/Playlists", &json!({})).await),
        StatusCode::BAD_REQUEST
    );
    let for_admin = json!({"Name": "Y", "UserId": user(&f, 0)});
    assert_eq!(
        status(&common::post(&f, "erin-token", "/Playlists", &for_admin).await),
        StatusCode::FORBIDDEN
    );
    let kids = create(
        &f,
        "erin-token",
        &json!({"Name": "Kids", "Ids": [id(&f.heat), id(&f.bluey)]}),
    )
    .await;
    let dto = json_ok(&f, "erin-token", &format!("/Playlists/{kids}")).await;
    assert_eq!(
        dto["ItemIds"],
        json!([id(&f.bluey)]),
        "only items erin may see"
    );
    // A name of dots stays inside the playlists folder (deleting the
    // playlist removes its folder).
    let dots = create(&f, "erin-token", &json!({"Name": ".."})).await;
    let item = stored(&f, &dots).await;
    let path = std::path::PathBuf::from(item.path.as_deref().expect("a path"));
    assert_eq!(item.names.name, "..", "the name is kept");
    assert!(
        path.components()
            .all(|component| component != std::path::Component::ParentDir),
        "{path:?}"
    );
}

/// An id given again adds nothing more (an album repeated is expanded
/// once), and more than 10 000 ids are refused before a playlist is
/// made or emptied.
#[foxden_test_database::test]
async fn repeated_and_too_many_ids(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let mut ids = vec![id(&music.album); 500];
    ids.push(id(&music.songs[1]));
    let mix = create(&f, "admin-token", &json!({"Name": "Mix", "Ids": ids})).await;
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{mix}")).await;
    assert_eq!(
        dto["ItemIds"],
        json!([id(&music.songs[0]), id(&music.songs[1])]),
        "the album's songs once"
    );
    let playlists = ItemQuery {
        include_kinds: vec![ItemKind::Playlist],
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let before = f
        .database
        .items()
        .query_ids(&playlists)
        .await
        .expect("reads")
        .len();
    let many: Vec<String> = (1..=10_001_u32).map(|n| format!("{n:032x}")).collect();
    let body = json!({"Name": "Many", "Ids": many, "MediaType": "Audio"});
    assert_eq!(
        status(&common::post(&f, "admin-token", "/Playlists", &body).await),
        StatusCode::BAD_REQUEST
    );
    let after = f
        .database
        .items()
        .query_ids(&playlists)
        .await
        .expect("reads")
        .len();
    assert_eq!(before, after, "no playlist made");
    let update = json!({"Ids": many});
    assert_eq!(
        status(&common::post(&f, "admin-token", &format!("/Playlists/{mix}"), &update).await),
        StatusCode::BAD_REQUEST
    );
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{mix}")).await;
    assert_eq!(dto["ItemIds"].as_array().map(Vec::len), Some(2), "kept");
}

#[foxden_test_database::test]
async fn sharing(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mix = create(&f, "admin-token", &json!({"Name": "Mix"})).await;
    let erin = user(&f, 1);
    let (code, body) = common::get(&f, "erin-token", &format!("/Playlists/{mix}")).await;
    assert_eq!(
        (code, body.as_str()),
        (StatusCode::NOT_FOUND, "\"Playlist not found\"")
    );
    let share = format!("/Playlists/{mix}/Users/{erin}");
    let (code, text) = common::post(&f, "admin-token", &share, &json!({"CanEdit": false})).await;
    assert_eq!(
        code,
        StatusCode::NO_CONTENT,
        "sharing with a user who can't see it yet: {text}"
    );
    json_ok(&f, "erin-token", &format!("/Playlists/{mix}")).await;
    let (code, _) = common::post(&f, "admin-token", &share, &json!({"CanEdit": true})).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "shared again");
    let users = json_ok(&f, "admin-token", &format!("/Playlists/{mix}/Users")).await;
    assert_eq!(
        users,
        json!([{"UserId": erin, "CanEdit": true}]),
        "replaced"
    );
    let (code, _) = common::post(&f, "admin-token", &share, &json!({})).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "no CanEdit: false");
    let users = json_ok(&f, "admin-token", &format!("/Playlists/{mix}/Users")).await;
    assert_eq!(users, json!([{"UserId": erin, "CanEdit": false}]));
    let forbidden = common::get(&f, "erin-token", &format!("/Playlists/{mix}/Users")).await;
    assert_eq!(forbidden.0, StatusCode::FORBIDDEN, "the owner only");
    let own = json_ok(&f, "erin-token", &share).await;
    assert_eq!(own, json!({"UserId": erin, "CanEdit": false}));
    let about_admin = format!("/Playlists/{mix}/Users/{}", user(&f, 0));
    assert_eq!(
        common::get(&f, "erin-token", &about_admin).await.0,
        StatusCode::FORBIDDEN
    );
    let owner_view = json_ok(&f, "admin-token", &share).await;
    assert_eq!(
        owner_view,
        json!({"UserId": user(&f, 0), "CanEdit": true}),
        "Jellyfin's owner answer"
    );
    let rename = json!({"Name": "Renamed"});
    assert_eq!(
        status(&common::post(&f, "erin-token", &format!("/Playlists/{mix}"), &rename).await),
        StatusCode::FORBIDDEN
    );
    let (code, _) = common::send(&f, Method::DELETE, "erin-token", &share, None).await;
    assert_eq!(code, StatusCode::FORBIDDEN, "erin may not edit");
    let (code, _) = common::send(&f, Method::DELETE, "admin-token", &share, None).await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    assert_eq!(
        common::get(&f, "erin-token", &format!("/Playlists/{mix}"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (code, body) = common::send(&f, Method::DELETE, "admin-token", &share, None).await;
    assert_eq!(
        (code, body.as_str()),
        (StatusCode::NOT_FOUND, "\"User permissions not found\"")
    );
}

#[foxden_test_database::test]
async fn updates(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = with_music(&f).await;
    let mix = create(
        &f,
        "admin-token",
        &json!({"Name": "Mix", "Ids": [id(&music.album)]}),
    )
    .await;
    let erin = user(&f, 1);
    let update = json!({
        "Name": "Renamed",
        "Ids": [id(&music.songs[1])],
        "IsPublic": true,
        "Users": [{"UserId": erin, "CanEdit": true}, {"UserId": "00000000000000000000000000000009", "CanEdit": true}]
    });
    let (code, text) = common::post(&f, "admin-token", &format!("/Playlists/{mix}"), &update).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "{text}");
    let renamed = stored(&f, &mix).await;
    assert_eq!(renamed.names.name, "Renamed");
    assert_eq!(renamed.names.sort_name, "renamed", "sorts by the new name");
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{mix}")).await;
    let expected = json!({
        "OpenAccess": true,
        "Shares": [{"UserId": erin, "CanEdit": true}],
        "ItemIds": [id(&music.songs[1])]
    });
    assert_eq!(dto, expected, "items replaced; unknown users dropped");
    let dto = json_ok(&f, "erin-token", &format!("/Playlists/{mix}")).await;
    assert_eq!(
        dto["ItemIds"],
        json!([]),
        "erin may not see the music library's songs"
    );
    let keep = json!({"IsPublic": false});
    let (code, _) = common::post(&f, "erin-token", &format!("/Playlists/{mix}"), &keep).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "an editor may update");
    let dto = json_ok(&f, "admin-token", &format!("/Playlists/{mix}")).await;
    assert_eq!(
        (&dto["OpenAccess"], &dto["ItemIds"]),
        (&json!(false), &json!([id(&music.songs[1])]))
    );
    let missing = "/Playlists/00000000000000000000000000000001";
    assert_eq!(
        common::get(&f, "admin-token", missing).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        common::get(&f, "admin-token", &format!("/Playlists/{}", id(&f.heat)))
            .await
            .0,
        StatusCode::NOT_FOUND,
        "not a playlist"
    );
}

/// `Playlist.CanDelete`: only the owner or an administrator deletes a
/// playlist, whatever the content-deletion permissions; the DTOs'
/// `CanDelete` says the same.
#[foxden_test_database::test]
async fn only_owners_delete_playlists(pool: PgPool) {
    let f = common::fixture(pool).await;
    let erin = user(&f, 1);
    let mix = create(&f, "admin-token", &json!({"Name": "Mix"})).await;
    let share = format!("/Playlists/{mix}/Users/{erin}");
    let (code, text) = common::post(&f, "admin-token", &share, &json!({"CanEdit": true})).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "{text}");
    sqlx::query("UPDATE users SET enable_content_deletion = true WHERE id = $1")
        .bind(f.users[1])
        .execute(f.database.pool())
        .await
        .expect("permission");
    let delete = |token: &'static str, id: String| {
        let f = &f;
        async move {
            common::send(f, Method::DELETE, token, &format!("/Items/{id}"), None)
                .await
                .0
        }
    };
    let can_delete = |token: &'static str, id: String| {
        let f = &f;
        async move {
            let uri = format!("/Items?ids={id}&fields=CanDelete");
            let (code, text) = common::get(f, token, &uri).await;
            assert_eq!(code, StatusCode::OK, "{text}");
            let list: Value = serde_json::from_str(&text).expect("JSON");
            list["Items"][0]["CanDelete"].as_bool().expect("CanDelete")
        }
    };
    assert!(!can_delete("erin-token", mix.clone()).await, "not hers");
    assert!(
        can_delete("admin-token", mix.clone()).await,
        "an administrator"
    );
    assert_eq!(
        delete("erin-token", mix.clone()).await,
        StatusCode::UNAUTHORIZED,
        "a shared editor with content deletion is not the owner"
    );
    sqlx::query("UPDATE users SET enable_content_deletion = false WHERE id = $1")
        .bind(f.users[1])
        .execute(f.database.pool())
        .await
        .expect("permission");
    let own = create(&f, "erin-token", &json!({"Name": "Own"})).await;
    assert!(can_delete("erin-token", own.clone()).await, "her own");
    assert_eq!(
        delete("erin-token", own).await,
        StatusCode::NO_CONTENT,
        "the owner, without content deletion"
    );
    assert_eq!(
        delete("admin-token", mix).await,
        StatusCode::NO_CONTENT,
        "an administrator"
    );
}
