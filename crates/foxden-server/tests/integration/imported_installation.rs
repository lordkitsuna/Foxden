//! P18.6b: the Jellyfin 10.11.11 fixture (`scripts/gen-jellyfin-fixture.py`)
//! imported into a fresh server, which then answers its users as the
//! Jellyfin container did (`testdata/jellyfin-10.11/answers`), and a scan
//! afterwards changes nothing.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::ItemId;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;
use foxden_library::scan::ScanCoordinator;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use sqlx::AssertSqlSafe;
use sqlx::PgPool;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";

/// The fields the fixture script asked for in its item listing.
const FIELDS: &str = "Path,ProviderIds,Genres,Studios,Tags,People,Overview,DateCreated,\
                      SortName,ParentId,MediaSources,MediaStreams,Chapters,LockedFields,\
                      OfficialRating,ProductionLocations";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/jellyfin-10.11")
}

/// A server made from the imported fixture.
struct Imported {
    app: Router,
    scans: Arc<ScanCoordinator>,
    database: Database,
    folders: Folders,
    _dirs: TempDir,
}

async fn imported(pool: PgPool) -> Imported {
    let database = Database::from_pool(pool).await.expect("migrates");
    let dirs = tempfile::tempdir().expect("a folder");
    let environment = ServerEnvironment::for_dir(dirs.path());
    environment.paths.create_dirs().expect("folders");
    let source = JellyfinSource::open(&SourceOptions {
        program_data: fixture_dir().join("program-data"),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: fixture_dir().join("media"),
        }],
    })
    .expect("the fixture opens");
    let summary = foxden_server::import_installation(&source, &environment.paths, &database)
        .await
        .expect("imports");
    let text = |id: &ItemId| id.as_uuid().simple().to_string();
    let ids: HashMap<String, String> = summary
        .moved_ids
        .iter()
        .map(|(jellyfin, ours)| (text(jellyfin), text(ours)))
        .collect();
    let config = Arc::new(ConfigStore::open(&environment.paths.config_dir).expect("config"));
    let state = AppState::new(
        config,
        database.clone(),
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        Arc::new(environment),
    );
    let scans = Arc::clone(&state.scans);
    Imported {
        app: foxden_server::app(state, &dirs.path().join("web")),
        scans,
        database,
        folders: Folders {
            media: fixture_dir().join("media").to_string_lossy().into_owned(),
            data: dirs.path().to_string_lossy().into_owned(),
            ids,
        },
        _dirs: dirs,
    }
}

impl Imported {
    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.app.clone().oneshot(request).await.expect("infallible");
        let status = response.status();
        let bytes = body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    /// Signs `name` in with the password the fixture script gave it.
    async fn sign_in(&self, name: &str) -> SignedIn {
        let request = Request::post("/Users/AuthenticateByName")
            .header(header::AUTHORIZATION, authorization(None))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"Username": name, "Pw": format!("{name}-password")}).to_string(),
            ))
            .expect("a request");
        let (status, answer) = self.send(request).await;
        assert_eq!(status, StatusCode::OK, "{name} signs in: {answer}");
        SignedIn {
            token: answer["AccessToken"].as_str().expect("a token").to_owned(),
            user_id: answer["User"]["Id"].as_str().expect("a user").to_owned(),
        }
    }

    async fn get(&self, token: &str, uri: &str) -> Value {
        let request = Request::get(uri)
            .header(header::AUTHORIZATION, authorization(Some(token)))
            .body(Body::empty())
            .expect("a request");
        let (status, answer) = self.send(request).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
        answer
    }

    /// What the fixture script recorded, asked of this server.
    async fn answers(&self, name: &str) -> Value {
        let SignedIn {
            token,
            user_id: user,
        } = self.sign_in(name).await;
        json!({
            "user": self.get(&token, &format!("/Users/{user}")).await,
            "views": self.get(&token, &format!("/UserViews?userId={user}")).await,
            "items": self.get(&token, &format!(
                "/Items?userId={user}&recursive=true&fields={FIELDS}&sortBy=SortName"
            )).await,
            "resume": self.get(&token, &format!("/UserItems/Resume?userId={user}")).await,
            "playlists": self.get(&token, &format!(
                "/Items?userId={user}&recursive=true&includeItemTypes=Playlist"
            )).await,
        })
    }
}

/// A signed-in user's token and id.
struct SignedIn {
    token: String,
    user_id: String,
}

fn authorization(token: Option<&str>) -> String {
    let client =
        r#"MediaBrowser Client="Import Test", Device="Test", DeviceId="import-test", Version="1""#;
    token.map_or_else(
        || client.to_owned(),
        |token| format!(r#"{client}, Token="{token}""#),
    )
}

fn recorded(name: &str) -> Value {
    let path = fixture_dir().join(format!("answers/{name}.json"));
    serde_json::from_str(&fs::read_to_string(path).expect("recorded")).expect("JSON")
}

/// Paths and ids as Jellyfin had them and as this server has them.
struct Folders {
    /// The media folders (Jellyfin's `/media`).
    media: String,
    /// This server's data folder (Jellyfin's `/config`).
    data: String,
    /// The ids of items whose media folder moved, as `N`-format text.
    ids: HashMap<String, String>,
}

impl Folders {
    /// `value` with Jellyfin's paths and ids as they are on this server.
    fn mapped(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                if let Some(id) = self.ids.get(text) {
                    return Value::String(id.clone());
                }
                let moved = [("/media", &self.media), ("/config", &self.data)]
                    .into_iter()
                    .find_map(|(from, to)| Some(format!("{to}{}", text.strip_prefix(from)?)));
                moved.map_or_else(|| value.clone(), Value::String)
            }
            Value::Array(values) => {
                Value::Array(values.iter().map(|value| self.mapped(value)).collect())
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, field)| (key.clone(), self.mapped(field)))
                    .collect(),
            ),
            _ => value.clone(),
        }
    }
}

/// The parts of an item both servers must agree on.
fn item_view(item: &Value, folders: &Folders) -> Value {
    let mut view = Map::new();
    for field in [
        "Id",
        "Name",
        "Type",
        "SortName",
        "IsFolder",
        "Path",
        "ProviderIds",
        "RunTimeTicks",
        "ProductionYear",
        "OfficialRating",
        "Overview",
        "Genres",
        "Tags",
        "ProductionLocations",
        "IndexNumber",
        "ParentIndexNumber",
        "SeriesId",
        "SeasonId",
        "AlbumId",
        "Container",
        "MediaType",
        "ChildCount",
    ] {
        if let Some(value) = item.get(field) {
            view.insert(field.to_owned(), folders.mapped(value));
        }
    }
    let names = |field: &str| -> Value {
        item.get(field)
            .and_then(Value::as_array)
            .map(|entries| entries.iter().map(|entry| entry["Name"].clone()).collect())
            .unwrap_or(Value::Null)
    };
    view.insert("Studios".to_owned(), names("Studios"));
    view.insert("People".to_owned(), names("People"));
    view.insert("Chapters".to_owned(), names("Chapters"));
    add_user_data(item, &mut view);
    add_media(item, &mut view);
    Value::Object(view)
}

/// The user data both servers must agree on.
fn add_user_data(item: &Value, view: &mut Map<String, Value>) {
    if let Some(data) = item.get("UserData") {
        let mut user_data = Map::new();
        for field in [
            "Played",
            "PlayCount",
            "IsFavorite",
            "PlaybackPositionTicks",
            "LastPlayedDate",
            "Rating",
            "Likes",
        ] {
            if let Some(value) = data.get(field) {
                user_data.insert(field.to_owned(), value.clone());
            }
        }
        view.insert("UserData".to_owned(), Value::Object(user_data));
    }
}

/// The image types and streams of an item.
fn add_media(item: &Value, view: &mut Map<String, Value>) {
    let image_types: Vec<Value> = item
        .get("ImageTags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.keys()
                .map(|kind| Value::String(kind.clone()))
                .collect()
        })
        .unwrap_or_default();
    view.insert("ImageTypes".to_owned(), Value::Array(image_types));
    let streams: Vec<Value> = item
        .get("MediaStreams")
        .and_then(Value::as_array)
        .map(|streams| {
            streams
                .iter()
                .map(|stream| json!([stream["Type"], stream["Codec"], stream["Index"]]))
                .collect()
        })
        .unwrap_or_default();
    view.insert("MediaStreams".to_owned(), Value::Array(streams));
}

/// The items of a listing, without the media folders Jellyfin keeps as
/// `Folder` items below a library (ADR 0059 drops them).
fn listing(answer: &Value, folders: &Folders) -> Vec<Value> {
    answer["Items"]
        .as_array()
        .expect("items")
        .iter()
        .filter(|item| item["Type"] != "Folder")
        .map(|item| item_view(item, folders))
        .collect()
}

/// Where `ours` differs from `jellyfin`, as `where: jellyfin != ours`.
fn differences(at: &str, jellyfin: &Value, ours: &Value, found: &mut Vec<String>) {
    match (jellyfin, ours) {
        (Value::Object(expected), Value::Object(actual)) => {
            for (key, value) in expected {
                let inner = format!("{at}.{key}");
                differences(
                    &inner,
                    value,
                    actual.get(key).unwrap_or(&Value::Null),
                    found,
                );
            }
        }
        (Value::Array(expected), Value::Array(actual)) if expected.len() == actual.len() => {
            for (index, (value, other)) in expected.iter().zip(actual).enumerate() {
                differences(&format!("{at}[{index}]"), value, other, found);
            }
        }
        _ if jellyfin != ours => found.push(format!("{at}: {jellyfin} != {ours}")),
        _ => {}
    }
}

/// Where the item list `ours` differs from `jellyfin`: items missing or
/// extra, out of order, or with different fields.
fn list_differences(at: &str, jellyfin: &[Value], ours: &[Value], found: &mut Vec<String>) {
    let label = |item: &Value| format!("{} ({})", item["Name"], item["Type"]);
    let ids =
        |items: &[Value]| -> Vec<Value> { items.iter().map(|item| item["Id"].clone()).collect() };
    let (expected_ids, actual_ids) = (ids(jellyfin), ids(ours));
    for item in jellyfin {
        match ours.iter().find(|other| other["Id"] == item["Id"]) {
            Some(other) => differences(&format!("{at}[{}]", label(item)), item, other, found),
            None => found.push(format!("{at}: missing {}", label(item))),
        }
    }
    for item in ours {
        if !expected_ids.contains(&item["Id"]) {
            found.push(format!("{at}: extra {}", label(item)));
        }
    }
    let common: Vec<&Value> = actual_ids
        .iter()
        .filter(|id| expected_ids.contains(id))
        .collect();
    let expected_common: Vec<&Value> = expected_ids
        .iter()
        .filter(|id| actual_ids.contains(id))
        .collect();
    if common != expected_common {
        found.push(format!("{at}: in another order"));
    }
}

/// Compares this server's answers to `name` with the recorded ones.
async fn compare(server: &Imported, name: &str) -> Vec<String> {
    let jellyfin = recorded(name);
    let ours = server.answers(name).await;
    let mut found = Vec::new();
    for list in ["items", "resume", "playlists"] {
        let at = format!("{name}.{list}");
        list_differences(
            &at,
            &listing(&jellyfin[list], &server.folders),
            &listing(&ours[list], &server.folders),
            &mut found,
        );
    }
    let views = |answer: &Value| -> Value {
        answer["views"]["Items"]
            .as_array()
            .expect("views")
            .iter()
            .map(|view| {
                json!([
                    view["Id"],
                    view["Name"],
                    view["Type"],
                    view["CollectionType"]
                ])
            })
            .collect()
    };
    differences(
        &format!("{name}.views"),
        &views(&jellyfin),
        &views(&ours),
        &mut found,
    );
    let user = |answer: &Value| -> Value {
        json!({
            "Id": answer["user"]["Id"],
            "Name": answer["user"]["Name"],
            "HasPassword": answer["user"]["HasPassword"],
            "Configuration": answer["user"]["Configuration"],
        })
    };
    differences(
        &format!("{name}.user"),
        &user(&jellyfin),
        &user(&ours),
        &mut found,
    );
    found
}

#[foxden_test_database::test]
async fn users_get_the_answers_jellyfin_gave(pool: PgPool) {
    let server = imported(pool).await;
    let mut found = compare(&server, "admin").await;
    found.extend(compare(&server, "viewer").await);
    assert!(
        found.is_empty(),
        "{} differences:\n{}",
        found.len(),
        found.join("\n")
    );
}

/// A digest of the tables a scan writes.
async fn digest(database: &Database) -> Vec<String> {
    let mut digests = Vec::new();
    // The table names are the literals below.
    for table in [
        "items",
        "item_files",
        "audio_items",
        "media_streams",
        "chapters",
        "item_images",
        "item_ancestors",
        "item_values",
        "item_value_links",
        "item_people",
        "item_provider_ids",
        "user_data",
    ] {
        let (row, only) = match table {
            // A folder's modification time is the folder's here; this
            // checkout's folders are not the ones Jellyfin read.
            "items" => (
                "CASE WHEN t.is_folder THEN to_jsonb(t) - 'date_modified' ELSE to_jsonb(t) END::text",
                "",
            ),
            // A collection's genres and studios come from its items, which
            // a scan reads again (Jellyfin on its next refresh too); the
            // fixture's were stored before a member's genres were edited.
            "item_value_links" => (
                "t::text",
                " WHERE t.item_id NOT IN (SELECT id FROM items WHERE kind = 'BoxSet')",
            ),
            _ => ("t::text", ""),
        };
        let query = format!(
            "SELECT coalesce(md5(string_agg({row}, '|' ORDER BY {row})), '') FROM {table} t{only}"
        );
        let digest: String = sqlx::query_scalar(AssertSqlSafe(query))
            .fetch_one(database.pool())
            .await
            .expect("digests");
        digests.push(format!("{table} {digest}"));
    }
    digests
}

/// Gives the fixture's media files the modification times Jellyfin
/// recorded, and its other files (NFOs, pictures) the oldest of those.
/// git keeps no file times, so in a fresh checkout every file looks
/// modified since Jellyfin read it, and a scan would read it again.
async fn restore_file_times(database: &Database) {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT i.path, (extract(epoch FROM coalesce(f.file_modified, i.date_modified)) \
         * 1000000)::bigint \
         FROM items i LEFT JOIN item_files f ON f.item_id = i.id \
         WHERE NOT i.is_folder AND i.path IS NOT NULL",
    )
    .fetch_all(database.pool())
    .await
    .expect("file times");
    let mut times = HashMap::new();
    for (path, micros) in rows {
        let micros = u64::try_from(micros).expect("a time after 1970");
        times.insert(
            PathBuf::from(path),
            UNIX_EPOCH + Duration::from_micros(micros),
        );
    }
    let oldest = *times.values().min().expect("the fixture has media files");
    let mut folders = vec![fixture_dir().join("media")];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("a fixture folder") {
            let path = entry.expect("a fixture entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let time = times.get(&path).copied().unwrap_or(oldest);
            fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|file| file.set_modified(time))
                .expect("sets a fixture file's time");
        }
    }
}

#[foxden_test_database::test]
async fn a_scan_after_the_import_changes_nothing(pool: PgPool) {
    let server = imported(pool).await;
    restore_file_times(&server.database).await;
    let before = digest(&server.database).await;
    let shutdown = CancellationToken::new();
    let scans = Arc::clone(&server.scans);
    let loop_token = shutdown.clone();
    let running = tokio::spawn(async move { scans.run(None, loop_token).await });
    server.scans.scan_and_wait().await;
    shutdown.cancel();
    running.await.expect("the scan loop stops");
    assert_eq!(digest(&server.database).await, before);
}
