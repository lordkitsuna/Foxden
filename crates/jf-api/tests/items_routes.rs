//! `GET /Items` and `GET /Users/{userId}/Items` through the API router.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::Library;
use jf_core::LibraryOptions;
use jf_core::LibraryType;
use jf_core::MediaType;
use jf_core::PathCase;
use jf_core::ServerIdentity;
use jf_db::Database;
use jf_db::NewDevice;
use jf_model::generated::objects::BaseItemDtoQueryResult;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";

struct Fixture {
    app: Router,
    _dirs: TempDir,
    movies: Item,
    kids: Item,
    heat: Item,
    alien: Item,
    bluey: Item,
    users: [Uuid; 2],
}

fn item(kind: ItemKind, path: &str, name: &str, parent: Option<&Item>) -> Item {
    let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("has a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item.links.parent_id = parent.map(|parent| parent.id);
    item.links.top_parent_id = parent.and_then(|parent| parent.links.top_parent_id);
    item.is_folder = !matches!(kind, ItemKind::Movie);
    if kind == ItemKind::Movie {
        item.media_type = Some(MediaType::Video);
    }
    item
}

/// Root → user root → libraries "Movies" (Heat 1995, Alien 1979) and
/// "Kids" (Bluey), with ancestors and library rows.
async fn save_tree(database: &Database) -> [Item; 5] {
    let root = item(ItemKind::AggregateFolder, "/data/root", "root", None);
    let user_root = item(
        ItemKind::UserRootFolder,
        "/data/root/default",
        "Media Folders",
        Some(&root),
    );
    let mut libraries = Vec::new();
    for (name, library_type) in [
        ("Movies", LibraryType::Movies),
        ("Kids", LibraryType::Mixed),
    ] {
        let path = format!("/data/root/default/{name}");
        let mut folder = item(ItemKind::CollectionFolder, &path, name, Some(&user_root));
        folder.links.top_parent_id = Some(folder.id);
        let library = Library {
            id: folder.id,
            name: name.to_owned(),
            library_type: Some(library_type),
            options: LibraryOptions::default(),
        };
        database
            .libraries()
            .insert(&library)
            .await
            .expect("library");
        libraries.push(folder);
    }
    let [movies, kids] = <[Item; 2]>::try_from(libraries).expect("two libraries");
    let mut heat = item(ItemKind::Movie, "/movies/Heat.mkv", "Heat", Some(&movies));
    heat.dates.production_year = Some(1995);
    let mut alien = item(ItemKind::Movie, "/movies/Alien.mkv", "Alien", Some(&movies));
    alien.dates.production_year = Some(1979);
    let bluey = item(ItemKind::Movie, "/kids/Bluey.mkv", "Bluey", Some(&kids));
    let items = database.items();
    for saved in [&root, &user_root, &movies, &kids, &heat, &alien, &bluey] {
        items.save(saved).await.expect("item");
    }
    items
        .set_ancestors(user_root.id, &[root.id])
        .await
        .expect("ancestors");
    for library in [&movies, &kids] {
        items
            .set_ancestors(library.id, &[user_root.id, root.id])
            .await
            .expect("ancestors");
    }
    for (movie, library) in [(&heat, &movies), (&alien, &movies), (&bluey, &kids)] {
        items
            .set_ancestors(movie.id, &[library.id, user_root.id, root.id])
            .await
            .expect("ancestors");
    }
    [movies, kids, heat, alien, bluey]
}

/// A user with a token `<name>-token`; `folders` limits the libraries.
async fn add_user(
    pool: &PgPool,
    database: &Database,
    name: &str,
    folders: Option<&[&Item]>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id,
                            is_administrator, enable_all_folders)
         VALUES ($1, $2, 'Default', 'Default', $3, $3)",
    )
    .bind(id)
    .bind(name)
    .bind(folders.is_none())
    .execute(pool)
    .await
    .expect("user");
    if let Some(folders) = folders {
        let ids: Vec<String> = folders.iter().map(|item| item.id.to_string()).collect();
        sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'EnabledFolders', $2)")
            .bind(id)
            .bind(ids)
            .execute(pool)
            .await
            .expect("folders");
    }
    let token = format!("{name}-token");
    let device_id = format!("{name}-dev");
    database
        .devices()
        .create(&NewDevice {
            user_id: id,
            access_token: &token,
            app_name: "Test",
            app_version: "1",
            device_name: "Bench",
            device_id: &device_id,
        })
        .await
        .expect("device");
    id
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let [movies, kids, heat, alien, bluey] = save_tree(&database).await;
    let admin = add_user(&pool, &database, "admin", None).await;
    let erin = add_user(&pool, &database, "erin", Some(&[&kids])).await;
    database
        .api_keys()
        .create("Script", "key-token")
        .await
        .expect("key");
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: jf_api::api_router(state),
        _dirs: dirs,
        movies,
        kids,
        heat,
        alien,
        bluey,
        users: [admin, erin],
    }
}

async fn get(fixture: &Fixture, token: &str, uri: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .uri(uri)
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .body(Body::empty())
        .expect("request");
    let response: Response = fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

/// The result of a 200 list, checked against the wire model.
async fn list(fixture: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = get(fixture, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<BaseItemDtoQueryResult>(&body).expect("a BaseItemDtoQueryResult");
    serde_json::from_str(&body).expect("JSON")
}

fn names(result: &Value) -> Vec<&str> {
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn recursive_movies_for_an_administrator(pool: PgPool) {
    let f = fixture(pool).await;
    let result = list(
        &f,
        "admin-token",
        "/Items?Recursive=true&IncludeItemTypes=Movie",
    )
    .await;
    assert_eq!(names(&result), ["Alien", "Bluey", "Heat"]);
    assert_eq!(result["TotalRecordCount"], 3);
    assert_eq!(result["StartIndex"], 0);
    let heat = &result["Items"][2];
    assert_eq!(heat["Id"], f.heat.id.to_string().replace('-', ""));
    assert_eq!(heat["ServerId"], SERVER_ID);
    assert_eq!(heat["Type"], "Movie");
    assert_eq!(heat["IsFolder"], false);
    assert_eq!(heat["MediaType"], "Video");
    assert_eq!(heat["LocationType"], "FileSystem");
    assert_eq!(heat["ProductionYear"], 1995);
    assert_eq!(heat["ImageTags"], json!({}));
    assert_eq!(heat["BackdropImageTags"], json!([]));
    let paged = list(
        &f,
        "admin-token",
        "/Items?recursive=true&includeItemTypes=Movie&sortBy=ProductionYear&sortOrder=Descending&startIndex=1&limit=1&enableTotalRecordCount=false",
    )
    .await;
    assert_eq!(names(&paged), ["Alien"]);
    assert_eq!(paged["StartIndex"], 1);
    assert_eq!(
        paged["TotalRecordCount"], 1,
        "the page's count without a total"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn libraries_and_children_follow_the_users_access(pool: PgPool) {
    let f = fixture(pool).await;
    let all = list(&f, "admin-token", "/Items").await;
    assert_eq!(names(&all), ["Kids", "Movies"]);
    assert_eq!(all["Items"][1]["CollectionType"], "movies");
    assert!(all["Items"][0].get("CollectionType").is_none(), "mixed");
    assert_eq!(all["Items"][1]["IsFolder"], true);
    assert_eq!(names(&list(&f, "erin-token", "/Items").await), ["Kids"]);
    let everything = list(&f, "erin-token", "/Items?recursive=true").await;
    assert_eq!(
        names(&everything),
        ["Bluey"],
        "only her library, no folders above"
    );
    let uri = format!("/Items?parentId={}", f.movies.id);
    assert_eq!(
        names(&list(&f, "admin-token", &uri).await),
        ["Alien", "Heat"]
    );
    let (status, body) = get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    // A string result, negotiated as JSON.
    assert_eq!(body, "\"erin is not permitted to access Library Movies.\"");
    let kids = format!("/Items?parentId={}", f.kids.id);
    assert_eq!(names(&list(&f, "erin-token", &kids).await), ["Bluey"]);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn ids_keep_their_order_and_other_libraries_drop_out(pool: PgPool) {
    let f = fixture(pool).await;
    let uri = format!("/Items?ids={},{}", f.heat.id, f.alien.id);
    assert_eq!(
        names(&list(&f, "admin-token", &uri).await),
        ["Heat", "Alien"]
    );
    assert!(
        names(&list(&f, "erin-token", &uri).await).is_empty(),
        "not hers"
    );
    // With a parent, only its children among them.
    let in_kids = format!(
        "/Items?parentId={}&ids={},{}",
        f.kids.id, f.heat.id, f.bluey.id
    );
    assert_eq!(names(&list(&f, "admin-token", &in_kids).await), ["Bluey"]);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn users_parents_and_errors(pool: PgPool) {
    let f = fixture(pool).await;
    let [admin, erin] = f.users;
    let by_route = format!("/Users/{erin}/Items?recursive=true");
    assert_eq!(names(&list(&f, "erin-token", &by_route).await), ["Bluey"]);
    // An administrator may list for another user, with that user's access.
    assert_eq!(names(&list(&f, "admin-token", &by_route).await), ["Bluey"]);
    let (status, _) = get(&f, "erin-token", &format!("/Items?userId={admin}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another user");
    let (status, _) = get(
        &f,
        "admin-token",
        &format!("/Items?userId={}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown user");
    let (status, _) = get(
        &f,
        "admin-token",
        &format!("/Items?parentId={}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown parent");
    let (status, _) = get(&f, "admin-token", "/Items?limit=many").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "bad number");
    let (status, _) = get(&f, "nobody", "/Items").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous");
    // A non-folder parent lists the user's libraries.
    let movie = format!("/Items?parentId={}", f.heat.id);
    assert_eq!(
        names(&list(&f, "admin-token", &movie).await),
        ["Kids", "Movies"]
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn an_api_key_sees_everything(pool: PgPool) {
    let f = fixture(pool).await;
    let root = list(&f, "key-token", "/Items").await;
    assert_eq!(names(&root), ["Media Folders"], "the root's child");
    let movies = list(
        &f,
        "key-token",
        "/Items?recursive=true&includeItemTypes=Movie",
    )
    .await;
    assert_eq!(names(&movies), ["Alien", "Bluey", "Heat"]);
    let erin = f.users[1];
    let as_erin = format!("/Items?userId={erin}&recursive=true&includeItemTypes=Movie");
    assert_eq!(names(&list(&f, "key-token", &as_erin).await), ["Bluey"]);
    assert_ne!(f.kids.id, f.movies.id, "two libraries");
}
