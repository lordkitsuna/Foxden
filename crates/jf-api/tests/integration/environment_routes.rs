//! `/Environment`: the dashboard's folder browser.

use crate::common;

use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

fn paths(body: &str) -> Vec<String> {
    json_of(body)
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| {
            format!(
                "{} {}",
                entry["Name"].as_str().expect("name"),
                entry["Type"].as_str().expect("type")
            )
        })
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn folders_are_listed_and_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().display().to_string();
    std::fs::create_dir(dir.path().join("Films")).expect("folder");
    std::fs::write(dir.path().join("a.txt"), "x").expect("file");
    std::fs::write(dir.path().join(".hidden"), "x").expect("file");
    std::os::unix::fs::symlink(dir.path().join("Films"), dir.path().join("link")).expect("link");

    let uri = |query: &str| format!("/Environment/DirectoryContents?path={root}{query}");
    let (status, _) = common::get(&f, "erin-token", &uri("&includeDirectories=true")).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "administrators only once set up"
    );
    let (status, body) = common::get(&f, "admin-token", &uri("&includeDirectories=true")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        paths(&body),
        ["Films Directory", "link Directory"],
        "a link is what it points to"
    );
    let first = &json_of(&body)[0];
    assert_eq!(first["Path"], format!("{root}/Films"), "the full path");
    let (_, body) = common::get(&f, "admin-token", &uri("&includeFiles=true")).await;
    assert_eq!(
        paths(&body),
        [".hidden File", "a.txt File"],
        "hidden files too"
    );
    let (_, body) = common::get(&f, "admin-token", &uri("")).await;
    assert_eq!(body, "[]", "neither kind by default");
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Environment/DirectoryContents?path={root}/missing"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Environment/DirectoryContents?path={root}/a.txt"),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "not a folder");
    let (status, _) = common::get(&f, "admin-token", "/Environment/DirectoryContents").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "path is required");

    let validate = |body: Value| {
        let f = &f;
        async move {
            common::post(f, "admin-token", "/Environment/ValidatePath", &body)
                .await
                .0
        }
    };
    assert_eq!(
        validate(json!({"Path": root})).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        validate(json!({"Path": root, "ValidateWritable": true})).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        validate(json!({"Path": format!("{root}/a.txt"), "IsFile": false})).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        validate(json!({"Path": format!("{root}/a.txt"), "IsFile": true})).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        validate(json!({"Path": format!("{root}/missing")})).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        validate(json!({"IsFile": true})).await,
        StatusCode::NOT_FOUND,
        "no path"
    );
    let left: Vec<_> = std::fs::read_dir(dir.path()).expect("lists").collect();
    assert_eq!(left.len(), 4, "the probe file is gone");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn parents_drives_and_defaults(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(
        &f,
        "admin-token",
        "/Environment/ParentPath?path=/media/films/",
    )
    .await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "\"/media/films\"")
    );
    let (status, body) =
        common::get(&f, "admin-token", "/Environment/ParentPath?path=/media").await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "\"/\""));
    let (status, _) = common::get(&f, "admin-token", "/Environment/ParentPath?path=/").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the root has none");
    let (status, body) = common::get(
        &f,
        "admin-token",
        r"/Environment/ParentPath?path=%5C%5Cserver%5Cshare",
    )
    .await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, r#""\\\\server""#),
        "UNC"
    );

    let (status, body) = common::get(&f, "admin-token", "/Environment/Drives").await;
    assert_eq!(status, StatusCode::OK);
    for drive in json_of(&body).as_array().expect("drives") {
        assert_eq!(drive["Type"], "Directory", "{drive}");
        assert_eq!(drive["Name"], drive["Path"], "{drive}");
    }
    let (_, body) = common::get(&f, "admin-token", "/Environment/NetworkShares").await;
    assert_eq!(body, "[]");
    let (_, body) = common::get(&f, "admin-token", "/Environment/DefaultDirectoryBrowser").await;
    assert_eq!(body, "{}");
}
