//! `/Backup`: create, list and read backups (ADR 0029).

mod common;

use std::io::Read;

use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

/// The archive's entry names and the text of `wanted`.
fn entries(path: &str, wanted: &str) -> (Vec<String>, String) {
    let file = std::fs::File::open(path).expect("archive");
    let mut archive = zip::ZipArchive::new(file).expect("a zip");
    let names: Vec<String> = archive
        .file_names()
        .map(|name| name.expect("a readable name").into_owned())
        .collect();
    let mut text = String::new();
    if let Ok(mut entry) = archive.by_name(wanted) {
        entry.read_to_string(&mut text).expect("reads");
    }
    (names, text)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn backups_are_created_listed_and_read(pool: PgPool) {
    let f = common::fixture(pool).await;
    let options = json!({"Database": true, "Metadata": true});
    let (status, _) = common::post(&f, "erin-token", "/Backup/Create", &options).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators only");
    // The fixture's configuration store lives elsewhere; this is the
    // server's configuration folder.
    let config_dir = f
        .data_path
        .parent()
        .expect("program data")
        .join("config/ScheduledTasks");
    std::fs::create_dir_all(&config_dir).expect("config folder");
    std::fs::write(config_dir.join("marker.js"), "[]").expect("writes");
    let (status, body) = common::post(&f, "admin-token", "/Backup/Create", &options).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let manifest = json_of(&body);
    assert_eq!(manifest["BackupEngineVersion"], "rs-1");
    assert_eq!(manifest["ServerVersion"], "10.11.11");
    assert_eq!(
        manifest["Options"],
        json!({"Database": true, "Metadata": true, "Subtitles": false, "Trickplay": false})
    );
    let path = manifest["Path"].as_str().expect("path").to_owned();
    let backups = f.data_path.join("backups");
    assert!(
        path.starts_with(&backups.join("jellyfin-backup-").display().to_string()),
        "{path}"
    );
    assert!(path.ends_with(".zip"), "{path}");

    let (names, users) = entries(&path, "Database/users.copy");
    assert!(
        users.contains("admin") && users.contains("erin"),
        "the users table: {users}"
    );
    assert!(names.contains(&"manifest.json".to_owned()), "{names:?}");
    assert!(
        names
            .iter()
            .any(|name| name == "Config/ScheduledTasks/marker.js"),
        "the configuration folder, nested files too: {names:?}"
    );
    assert!(
        !names.iter().any(|name| name.starts_with("Data/backups")),
        "no backup in a backup"
    );
    let (_, stored) = entries(&path, "manifest.json");
    let stored = json_of(&stored);
    let tables = stored["DatabaseTables"].as_array().expect("tables");
    assert!(
        tables.contains(&json!("items")) && !tables.contains(&json!("_sqlx_migrations")),
        "{tables:?}"
    );
    assert!(
        !stored["Migrations"]
            .as_array()
            .expect("migrations")
            .is_empty()
    );

    let (status, body) = common::get(&f, "admin-token", "/Backup").await;
    assert_eq!(status, StatusCode::OK);
    let listed = json_of(&body);
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(listed[0]["Path"], path.as_str());

    let name = std::path::Path::new(&path)
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    let uri = format!("/Backup/Manifest?path=../../etc/{name}");
    let (status, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "only the file name counts: {body}");
    assert_eq!(json_of(&body)["Path"], path.as_str());
    let (status, _) = common::get(&f, "admin-token", "/Backup/Manifest?path=nope.zip").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    std::fs::write(backups.join("broken.zip"), "not a zip").expect("writes");
    let (status, _) = common::get(&f, "admin-token", "/Backup/Manifest?path=broken.zip").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "no readable manifest");
    let (_, body) = common::get(&f, "admin-token", "/Backup").await;
    assert_eq!(
        json_of(&body).as_array().map(Vec::len),
        Some(1),
        "unreadable archives are skipped"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn without_options_the_tables_stay_out(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::send(
        &f,
        axum::http::Method::POST,
        "admin-token",
        "/Backup/Create",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let manifest = json_of(&body);
    assert_eq!(manifest["Options"]["Database"], false);
    let (names, stored) = entries(manifest["Path"].as_str().expect("path"), "manifest.json");
    assert!(
        !names.iter().any(|name| name.starts_with("Database/")),
        "{names:?}"
    );
    assert_eq!(json_of(&stored)["DatabaseTables"], json!([]));
}
