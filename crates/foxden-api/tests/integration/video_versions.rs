//! A movie's other versions (ADR 0080): files beside its own, named as
//! it with ` - {name}` at the end, stored as `Video` items it owns. They
//! are its media sources after its own, chosen by `mediaSourceId`.

use crate::common;

use std::path::Path;
use std::path::PathBuf;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

use common::Fixture;

fn clip(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

/// `item` as the file at `path`, probed and stored as a scan stores it.
async fn store_file(f: &Fixture, mut item: Item, path: &Path) -> Item {
    let probe = foxden_probe::probe_file(path).expect("probe");
    let file = ProbedFile {
        item: ProbedItem::Video,
        video_type: None,
        path,
    };
    let info = foxden_probe::media_info(&probe, &file);
    let video = info
        .streams
        .iter()
        .find(|stream| stream.kind == foxden_core::MediaStreamType::Video);
    item.media_type = Some(MediaType::Video);
    item.path = Some(path.to_string_lossy().into_owned());
    item.run_time_ticks = info.run_time_ticks;
    item.file = Some(FileData {
        container: info.container.clone(),
        size: info.size,
        total_bitrate: info.bitrate,
        width: video.and_then(|stream| stream.video.width),
        height: video.and_then(|stream| stream.video.height),
        ..FileData::default()
    });
    let items = f.database.items();
    items.save(&item).await.expect("item");
    let media = ItemMedia {
        item: item.id,
        streams: info.streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    items.save_media(&[&media]).await.expect("media");
    let keyframes = ItemKeyframes {
        item: item.id,
        keyframes: probe.keyframes.clone(),
    };
    items
        .save_keyframes(&[&keyframes])
        .await
        .expect("keyframes");
    item
}

/// Heat in its own folder in a temporary library folder: the two second
/// clip as `Heat (1995).mkv`, with versions named `Dub` (another clip)
/// and `Sar` (a third); the versions, in the order of their sources.
async fn heat_with_versions(f: &Fixture) -> (TempDir, PathBuf, Vec<Item>) {
    let media = tempfile::tempdir().expect("a folder");
    let root = media.path().join("movies");
    let folder = root.join("Heat (1995)");
    std::fs::create_dir_all(&folder).expect("folders");
    let main = folder.join("Heat (1995).mkv");
    std::fs::copy(clip("h264_aac_subs.mkv"), &main).expect("copy");
    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("reads")
        .expect("a library");
    movies
        .options
        .path_infos
        .push(foxden_core::MediaPathInfo::new(&root.to_string_lossy()));
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("saved");
    store_file(f, f.heat.clone(), &main).await;
    let mut versions = Vec::new();
    for (name, source) in [("Dub", "h264_aac.mp4"), ("Sar", "h264_sar.mkv")] {
        let extension = Path::new(source).extension().expect("extension");
        let path = folder.join(format!(
            "Heat (1995) - {name}.{}",
            extension.to_string_lossy()
        ));
        std::fs::copy(clip(source), &path).expect("copy");
        let id = ItemId::from_key(
            ItemKind::Video,
            &path.to_string_lossy(),
            "/data",
            PathCase::Sensitive,
        )
        .expect("an id");
        let mut version = Item::new(id, ItemKind::Video, name);
        version.links.owner_id = Some(f.heat.id);
        version.links.top_parent_id = f.heat.links.top_parent_id;
        versions.push(store_file(f, version, &path).await);
    }
    versions.sort_by_key(|version| {
        std::cmp::Reverse(version.file.as_ref().and_then(|file| file.width))
    });
    (media, folder, versions)
}

fn simple(id: ItemId) -> String {
    id.as_uuid().simple().to_string()
}

async fn json(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str(&body).expect("JSON")
}

async fn fetch(f: &Fixture, uri: &str) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .uri(uri)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, bytes.to_vec())
}

#[foxden_test_database::test]
async fn versions_are_media_sources_after_the_main_file(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (_media, _folder, versions) = heat_with_versions(&f).await;
    let admin = f.users[0];
    let heat = json(
        &f,
        "admin-token",
        &format!("/Users/{admin}/Items/{}?Fields=MediaSources", f.heat.id),
    )
    .await;
    let sources = heat["MediaSources"].as_array().expect("sources");
    let listed: Vec<(&str, &str)> = sources
        .iter()
        .map(|source| {
            (
                source["Id"].as_str().expect("an id"),
                source["Name"].as_str().expect("a name"),
            )
        })
        .collect();
    let mut expected = vec![(simple(f.heat.id), "Heat (1995)".to_owned())];
    for version in &versions {
        expected.push((simple(version.id), version.names.name.clone()));
    }
    let expected: Vec<(&str, &str)> = expected
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    assert_eq!(listed, expected, "the main file first, then the widest");
    assert!(
        sources[1]["Path"]
            .as_str()
            .is_some_and(|path| path.contains(" - ")),
        "a version's own file"
    );
    assert_eq!(
        heat["MediaStreams"], sources[0]["MediaStreams"],
        "the item's streams are its own file's"
    );

    let page = json(
        &f,
        "admin-token",
        &format!(
            "/Items?Ids={},{}&Fields=MediaSourceCount",
            f.heat.id, f.alien.id
        ),
    )
    .await;
    let counts: Vec<(&str, &Value)> = page["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| {
            (
                item["Name"].as_str().expect("a name"),
                &item["MediaSourceCount"],
            )
        })
        .collect();
    assert!(counts.contains(&("Heat", &json!(3))), "{counts:?}");
    assert!(
        counts.contains(&("Alien", &Value::Null)),
        "left out at one: {counts:?}"
    );

    let everything = json(&f, "admin-token", "/Items?Recursive=true").await;
    let ids: Vec<&str> = everything["Items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["Id"].as_str())
        .collect();
    assert!(
        versions
            .iter()
            .all(|version| !ids.contains(&simple(version.id).as_str())),
        "versions are not listed: {ids:?}"
    );
}

#[foxden_test_database::test]
async fn playback_chooses_a_version_by_its_source_id(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (_media, _folder, versions) = heat_with_versions(&f).await;
    // The one second clip, beside Heat's two seconds.
    let sar = versions
        .iter()
        .find(|version| version.names.name == "Sar")
        .expect("the version");
    let source = simple(sar.id);
    let (status, body) = common::post(
        &f,
        "admin-token",
        &format!("/Items/{}/PlaybackInfo?MediaSourceId={source}", f.heat.id),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let info: Value = serde_json::from_str(&body).expect("JSON");
    let sources = info["MediaSources"].as_array().expect("sources");
    assert_eq!(sources.len(), 1, "the one asked for");
    assert_eq!(sources[0]["Id"], json!(source));
    assert_eq!(sources[0]["Name"], json!("Sar"));
    assert_eq!(sources[0]["RunTimeTicks"], json!(sar.run_time_ticks));

    let file = std::fs::read(sar.path.as_deref().expect("a path")).expect("read");
    let (status, bytes) = fetch(
        &f,
        &format!(
            "/Videos/{}/stream?static=true&mediaSourceId={source}",
            f.heat.id
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, file, "the version's file");
    let (status, _) = fetch(
        &f,
        &format!(
            "/Videos/{}/stream?static=true&mediaSourceId={}",
            f.heat.id,
            simple(f.alien.id)
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another item's source");

    // HLS cuts the version's own file at its own keyframes.
    let query = format!(
        "?MediaSourceId={source}&DeviceId=d&PlaySessionId=p&VideoCodec=h264&AudioCodec=aac&SegmentContainer=mp4"
    );
    let (status, playlist) = fetch(&f, &format!("/Videos/{}/main.m3u8{query}", f.heat.id)).await;
    let playlist = String::from_utf8(playlist).expect("UTF-8");
    assert_eq!(status, StatusCode::OK, "{playlist}");
    let seconds: f64 = playlist
        .lines()
        .filter_map(|line| line.strip_prefix("#EXTINF:"))
        .filter_map(|rest| rest.split(',').next()?.parse::<f64>().ok())
        .sum();
    let expected = sar.run_time_ticks.expect("a run time") as f64 / 10_000_000.0;
    assert!(
        (seconds - expected).abs() < 0.1,
        "{seconds} s listed for a {expected} s version: {playlist}"
    );
    let mut segments = 0;
    for line in playlist.lines().filter(|line| !line.starts_with('#')) {
        let (status, _) = fetch(&f, &format!("/Videos/{}/{line}", f.heat.id)).await;
        assert_eq!(status, StatusCode::OK, "{line}");
        segments += 1;
    }
    assert!(segments > 0, "{playlist}");
}

#[foxden_test_database::test]
async fn a_version_is_seen_only_with_its_movie(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let (_media, _folder, versions) = heat_with_versions(&f).await;
    // Gail sees the Movies library, but not a movie tagged gore.
    let gail = common::add_user(&pool, &f.database, "gail", Some(&[&f.movies])).await;
    sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'BlockedTags', ARRAY['gore'])")
        .bind(gail)
        .execute(&pool)
        .await
        .expect("blocked");
    let uri = format!("/Items/{}/PlaybackInfo", versions[0].id);
    let (status, body) = common::post(&f, "gail-token", &uri, &json!({})).await;
    assert_eq!(status, StatusCode::OK, "seen with Heat: {body}");
    let mut heat = f
        .database
        .items()
        .get(f.heat.id)
        .await
        .expect("reads")
        .expect("Heat");
    heat.values.tags = vec!["gore".to_owned()];
    f.database.items().save(&heat).await.expect("saved");
    let (status, _) = common::post(&f, "gail-token", &uri, &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not without Heat");
    let (status, _) = common::post(&f, "admin-token", &uri, &json!({})).await;
    assert_eq!(status, StatusCode::OK, "the administrator's");
}

#[foxden_test_database::test]
async fn deleting_a_movie_deletes_its_versions(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (_media, folder, versions) = heat_with_versions(&f).await;
    // Not alone in its folder: only its files go.
    let other = folder.join("Other (2000).mkv");
    std::fs::write(&other, b"x").expect("a file");
    let mut beside = f.alien.clone();
    beside.path = Some(other.to_string_lossy().into_owned());
    f.database.items().save(&beside).await.expect("saved");
    std::fs::write(folder.join("Heat (1995) - Dub.en.srt"), b"x").expect("a file");
    sqlx::query("UPDATE users SET enable_content_deletion = true WHERE id = $1")
        .bind(f.users[0])
        .execute(f.database.pool())
        .await
        .expect("granted");

    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Items/{}", f.heat.id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let mut left: Vec<String> = std::fs::read_dir(&folder)
        .expect("listed")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["Other (2000).mkv"],
        "the movie, its versions and their sidecars"
    );
    for version in &versions {
        assert!(
            f.database
                .items()
                .get(version.id)
                .await
                .expect("reads")
                .is_none(),
            "gone from the library"
        );
    }
}
