//! `/foxden/System/Storage`: the trickplay folder setting (ADR 0071).

use crate::common;

use axum::http::StatusCode;
use foxden_core::MediaPathInfo;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

#[foxden_test_database::test]
async fn the_trickplay_folder_is_saved_for_the_next_start(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "admin-token", "/foxden/System/Storage").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let settings: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(settings["TrickplayPath"], "", "the default");
    let in_use = f.data_path.join("trickplay");
    assert_eq!(
        settings["TrickplayPathInUse"],
        in_use.display().to_string(),
        "the data folder's"
    );

    let wanted = json!({"TrickplayPath": " /srv/trickplay "});
    let (status, body) = common::post(&f, "admin-token", "/foxden/System/Storage", &wanted).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        f.config.storage().trickplay_path,
        "/srv/trickplay",
        "saved, trimmed"
    );
    let (_, body) = common::get(&f, "admin-token", "/foxden/System/Storage").await;
    let settings: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(settings["TrickplayPath"], "/srv/trickplay");
    assert_eq!(
        settings["TrickplayPathInUse"],
        in_use.display().to_string(),
        "still in use until the next start"
    );

    let (status, _) = common::post(&f, "erin-token", "/foxden/System/Storage", &wanted).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
}

#[foxden_test_database::test]
async fn media_folders_and_relative_paths_are_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("query")
        .expect("the library");
    movies.options.path_infos = vec![MediaPathInfo {
        path: "/srv/media/movies".to_owned(),
    }];
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("a media folder");
    for refused in ["trickplay", "/srv/media/movies/.trickplay", "/srv/media"] {
        let (status, body) = common::post(
            &f,
            "admin-token",
            "/foxden/System/Storage",
            &json!({"TrickplayPath": refused}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}: {body}");
    }
    // The server's own folders: the data folder itself, and the cache,
    // whose cleanup would delete the sets.
    let cache = f.state.environment.paths.cache_dir.join("trickplay");
    for refused in [f.data_path.clone(), cache] {
        let (status, body) = common::post(
            &f,
            "admin-token",
            "/foxden/System/Storage",
            &json!({"TrickplayPath": refused.display().to_string()}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{}: {body}",
            refused.display()
        );
    }
    assert_eq!(f.config.storage().trickplay_path, "", "nothing saved");
}
