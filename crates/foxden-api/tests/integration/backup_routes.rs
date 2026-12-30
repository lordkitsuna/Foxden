//! `/Backup`: create, list and read backups (ADR 0029).

use crate::common;

use std::io::Read;

use axum::http::StatusCode;
use foxden_api::ConfigStore;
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

#[foxden_test_database::test]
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
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "the server's user alone: {mode:o}");
    }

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

#[foxden_test_database::test]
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

/// A zip holding only `manifest`.
fn write_archive(path: &std::path::Path, manifest: &Value) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).expect("creates"));
    zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
        .expect("entry");
    zip.write_all(manifest.to_string().as_bytes())
        .expect("writes");
    zip.finish().expect("finishes");
}

async fn add_activity(pool: &PgPool, name: &str) {
    sqlx::query(
        "INSERT INTO activity_log (name, type, user_id, severity)
         VALUES ($1, 'X', '00000000-0000-0000-0000-000000000000', 'Information')",
    )
    .bind(name)
    .execute(pool)
    .await
    .expect("entry");
}

/// A trickplay sheet in the server's trickplay folder; its archive name.
fn trickplay_sheet(f: &common::Fixture) -> (std::path::PathBuf, String) {
    let id = foxden_core::ItemId::from_uuid(uuid::Uuid::from_u128(0x4c1e_1b5c));
    let root = f.data_path.join("trickplay");
    let set = foxden_core::trickplay_item_dir(&root, id).join("320 - 10x10");
    std::fs::create_dir_all(&set).expect("set folder");
    let sheet = set.join("0.jpg");
    std::fs::write(&sheet, "sheet").expect("sheet");
    let relative = sheet.strip_prefix(&root).expect("below the root");
    (sheet.clone(), format!("Trickplay/{}", relative.display()))
}

#[foxden_test_database::test]
async fn trickplay_sets_are_backed_up_when_asked_for(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (_, archived) = trickplay_sheet(&f);
    for (trickplay, expected) in [(false, false), (true, true)] {
        let options = json!({"Trickplay": trickplay});
        let (status, body) = common::post(&f, "admin-token", "/Backup/Create", &options).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let path = json_of(&body)["Path"].as_str().expect("path").to_owned();
        let (names, _) = entries(&path, "manifest.json");
        assert_eq!(
            names.contains(&archived),
            expected,
            "Trickplay {trickplay}: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.starts_with("Data/trickplay/")),
            "never under Data: {names:?}"
        );
    }
}

#[foxden_test_database::test]
async fn a_backup_restores_at_the_next_start(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let root = f.data_path.parent().expect("program data").to_path_buf();
    let paths = foxden_core::ServerPaths::new(&root, None, None, None, &root.join("web"));
    std::fs::create_dir_all(&paths.config_dir).expect("config folder");
    std::fs::write(paths.config_dir.join("marker.toml"), "kept = true").expect("writes");
    add_activity(&pool, "first").await;
    add_activity(&pool, "second").await;
    let (sheet, _) = trickplay_sheet(&f);
    let options = json!({"Database": true, "Trickplay": true});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Create", &options).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = std::path::Path::new(json_of(&body)["Path"].as_str().expect("path"))
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();

    sqlx::query("UPDATE users SET username = 'changed' WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("renames");
    sqlx::query("DELETE FROM activity_log")
        .execute(&pool)
        .await
        .expect("empties");
    std::fs::remove_file(paths.config_dir.join("marker.toml")).expect("removes");
    std::fs::remove_file(&sheet).expect("removes the sheet");

    let request = json!({"ArchiveFileName": name});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Restore", &request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(
        foxden_api::restore_pending_backup(&paths, &f.database).await,
        "a restore was pending"
    );
    assert!(
        !foxden_api::restore_pending_backup(&paths, &f.database).await,
        "only once"
    );

    let names: Vec<String> = sqlx::query_scalar("SELECT username FROM users ORDER BY username")
        .fetch_all(&pool)
        .await
        .expect("users");
    assert_eq!(names, ["admin", "erin"], "the rows are back");
    let entries: Vec<String> = sqlx::query_scalar("SELECT name FROM activity_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .expect("entries");
    assert_eq!(entries, ["first", "second"]);
    add_activity(&pool, "third").await;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM activity_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .expect("ids");
    assert_eq!(
        ids.len(),
        3,
        "the sequence moved past the restored rows: {ids:?}"
    );
    assert_eq!(
        std::fs::read_to_string(paths.config_dir.join("marker.toml")).expect("restored"),
        "kept = true",
        "the configuration files are back"
    );
    assert!(sheet.is_file(), "and the trickplay sets");
}

/// Audit 2026-12-25: a restored `encoding.toml` gets the checks of a
/// dashboard save. `EncoderAppPath` keeps the value from before the
/// restore; a `TranscodingTempPath` holding the server's own folders goes
/// back to the default.
#[foxden_test_database::test]
async fn restored_encoding_paths_are_checked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let root = f.data_path.parent().expect("program data").to_path_buf();
    let paths = foxden_core::ServerPaths::new(&root, None, None, None, &root.join("web"));
    std::fs::create_dir_all(&paths.config_dir).expect("config folder");
    let store = ConfigStore::open(&paths.config_dir).expect("opens");
    let before = store.encoding().expect("reads");
    let unsafe_folder = root.to_string_lossy().into_owned();
    let mut planted = before.clone();
    planted.encoder_app_path = Some("/opt/elsewhere/ffmpeg".to_owned());
    planted.transcoding_temp_path = Some(unsafe_folder.clone());
    store.save_named("encoding", &planted).expect("saves");
    let options = json!({"Database": false});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Create", &options).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = std::path::Path::new(json_of(&body)["Path"].as_str().expect("path"))
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    store.save_named("encoding", &before).expect("saves");

    let request = json!({"ArchiveFileName": name});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Restore", &request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(
        foxden_api::restore_pending_backup(&paths, &f.database).await,
        "a restore was pending"
    );
    let restored = ConfigStore::open(&paths.config_dir)
        .expect("opens")
        .encoding()
        .expect("reads");
    assert_eq!(
        restored.encoder_app_path, before.encoder_app_path,
        "the encoder path from before the restore"
    );
    assert_ne!(
        restored.transcoding_temp_path.as_deref(),
        Some(unsafe_folder.as_str()),
        "a folder holding the server's own is not restored"
    );
}

/// A restored `encoding.toml` written back by the checks keeps
/// Jellyfin's defaults for the keys a hand-edited file left out: the DTO's
/// zeros would be read by ffmpeg jobs as set (a `DownMixAudioBoost` of 0
/// mutes a downmix).
#[foxden_test_database::test]
async fn a_checked_encoding_file_keeps_the_defaults_it_lacked(pool: PgPool) {
    let f = common::fixture(pool).await;
    let root = f.data_path.parent().expect("program data").to_path_buf();
    let paths = foxden_core::ServerPaths::new(&root, None, None, None, &root.join("web"));
    std::fs::create_dir_all(&paths.config_dir).expect("config folder");
    let encoding = paths.config_dir.join("encoding.toml");
    std::fs::write(&encoding, "EncoderAppPath = \"/opt/elsewhere/ffmpeg\"\n").expect("writes");
    let options = json!({"Database": false});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Create", &options).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = std::path::Path::new(json_of(&body)["Path"].as_str().expect("path"))
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    std::fs::remove_file(&encoding).expect("removes");

    let request = json!({"ArchiveFileName": name});
    let (status, body) = common::post(&f, "admin-token", "/Backup/Restore", &request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(
        foxden_api::restore_pending_backup(&paths, &f.database).await,
        "a restore was pending"
    );
    let restored = ConfigStore::open(&paths.config_dir)
        .expect("opens")
        .encoding()
        .expect("reads");
    assert_eq!(
        restored.encoder_app_path, None,
        "the encoder path is not restored"
    );
    assert!(
        (restored.down_mix_audio_boost - 2.0).abs() < f64::EPSILON,
        "Jellyfin's boost, not 0: {}",
        restored.down_mix_audio_boost
    );
    assert_eq!(restored.h264_crf, 23, "Jellyfin's CRF");
}

#[foxden_test_database::test]
async fn other_archives_are_refused(pool: PgPool) {
    let f = common::fixture(pool).await;
    let backups = f.data_path.join("backups");
    std::fs::create_dir_all(&backups).expect("folder");
    let manifest = |engine: &str, migrations: Value| {
        json!({
            "ServerVersion": "10.11.11", "BackupEngineVersion": engine,
            "DateCreated": "2026-12-07T00:00:00Z", "DatabaseTables": [],
            "Options": {"Database": true}, "Migrations": migrations,
        })
    };
    write_archive(
        &backups.join("old-schema.zip"),
        &manifest("rs-1", json!([1])),
    );
    write_archive(&backups.join("jellyfin.zip"), &manifest("0.2.0", json!([])));
    for (name, expected) in [
        ("nope.zip", StatusCode::NOT_FOUND),
        ("old-schema.zip", StatusCode::BAD_REQUEST),
        ("../../jellyfin.zip", StatusCode::BAD_REQUEST),
    ] {
        let request = json!({"ArchiveFileName": name});
        let (status, _) = common::post(&f, "admin-token", "/Backup/Restore", &request).await;
        assert_eq!(status, expected, "{name}");
    }
    assert!(
        !backups.join(".restore-pending").exists(),
        "nothing scheduled"
    );
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/Backup/Restore",
        &json!({"ArchiveFileName": "x.zip"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
