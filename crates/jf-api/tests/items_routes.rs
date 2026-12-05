//! `ItemsController` through the API router: `GET /Items`, the resume
//! list and item user data, with their `/Users/{userId}/...` forms.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Method;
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
use jf_model::generated::objects::UserItemDataDto;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

const SERVER_ID: &str = "0123456789abcdef0123456789abcdef";

struct Fixture {
    app: Router,
    database: Database,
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
    heat.run_time_ticks = Some(1000);
    heat.overview = Some("A heist goes wrong.".to_owned());
    heat.values.genres = vec!["Crime".to_owned()];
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
        database.clone(),
        Arc::new(ServerIdentity::with_id(SERVER_ID.to_owned())),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: jf_api::api_router(state),
        database,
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
    send(fixture, Method::GET, token, uri, None).await
}

async fn post(fixture: &Fixture, token: &str, uri: &str, body: &Value) -> (StatusCode, String) {
    send(fixture, Method::POST, token, uri, Some(body)).await
}

async fn send(
    fixture: &Fixture,
    method: Method,
    token: &str,
    uri: &str,
    json: Option<&Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
    let body = match json {
        Some(json) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let request = builder.body(body).expect("request");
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

/// A 200 user data response, checked against the wire model.
async fn user_data(fixture: &Fixture, token: &str, uri: &str, update: Option<&Value>) -> Value {
    let (status, body) = match update {
        Some(update) => post(fixture, token, uri, update).await,
        None => get(fixture, token, uri).await,
    };
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<UserItemDataDto>(&body).expect("a UserItemDataDto");
    serde_json::from_str(&body).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_data_reads_updates_and_resumes(pool: PgPool) {
    let f = fixture(pool).await;
    let admin = f.users[0];
    let uri = format!("/UserItems/{}/UserData", f.heat.id);
    let blank = user_data(&f, "admin-token", &uri, None).await;
    assert_eq!(blank["Key"], f.heat.user_data_key.as_str());
    assert_eq!(blank["ItemId"], f.heat.id.to_string().replace('-', ""));
    assert_eq!(blank["Played"], false);
    assert_eq!(blank["PlayCount"], 0);
    assert!(blank.get("Rating").is_none(), "not rated");
    let resume = list(&f, "admin-token", "/UserItems/Resume").await;
    assert!(names(&resume).is_empty(), "nothing started");

    let update = json!({"PlaybackPositionTicks": 250, "Likes": true, "IsFavorite": true,
                        "LastPlayedDate": "2024-05-06T07:08:09.0000000Z"});
    let updated = user_data(&f, "admin-token", &uri, Some(&update)).await;
    assert_eq!(updated["PlaybackPositionTicks"], 250);
    assert_eq!(updated["PlayedPercentage"], 25.0);
    assert_eq!(updated["Rating"], 10.0);
    assert_eq!(updated["Likes"], true);
    assert_eq!(updated["IsFavorite"], true);
    assert_eq!(updated["LastPlayedDate"], "2024-05-06T07:08:09.0000000Z");
    let legacy = format!("/Users/{admin}/Items/{}/UserData", f.heat.id);
    assert_eq!(user_data(&f, "admin-token", &legacy, None).await, updated);
    let as_key = format!("{uri}?userId={admin}");
    assert_eq!(user_data(&f, "key-token", &as_key, None).await, updated);

    let rated = user_data(&f, "admin-token", &legacy, Some(&json!({"Rating": 3}))).await;
    assert_eq!(rated["Likes"], false, "derived from the new rating");
    assert_eq!(rated["IsFavorite"], true, "not sent, kept");

    let resume = list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(names(&resume), ["Heat"]);
    assert_eq!(resume["TotalRecordCount"], 1);
    let by_user = list(&f, "admin-token", &format!("/Users/{admin}/Items/Resume")).await;
    assert_eq!(names(&by_user), ["Heat"]);
    let kids = list(
        &f,
        "admin-token",
        &format!("/UserItems/Resume?parentId={}", f.kids.id),
    )
    .await;
    assert!(names(&kids).is_empty(), "under another parent");
    let erin = list(&f, "erin-token", "/UserItems/Resume").await;
    assert!(names(&erin).is_empty(), "her own data");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn resume_order_and_excluded_libraries(pool: PgPool) {
    let f = fixture(pool).await;
    let admin = f.users[0];
    for (movie, played) in [
        (&f.heat, "2024-01-01T00:00:00Z"),
        (&f.alien, "2024-02-01T00:00:00Z"),
        (&f.bluey, "2024-03-01T00:00:00Z"),
    ] {
        let uri = format!("/UserItems/{}/UserData", movie.id);
        let update = json!({"PlaybackPositionTicks": 10, "LastPlayedDate": played});
        user_data(&f, "admin-token", &uri, Some(&update)).await;
    }
    let resume = list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(names(&resume), ["Bluey", "Alien", "Heat"], "latest first");
    let paged = list(&f, "admin-token", "/UserItems/Resume?startIndex=1&limit=1").await;
    assert_eq!(names(&paged), ["Alien"]);
    assert_eq!(
        (
            paged["StartIndex"].clone(),
            paged["TotalRecordCount"].clone()
        ),
        (json!(1), json!(3))
    );
    sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'LatestItemExcludes', $2)")
        .bind(admin)
        .bind(vec![f.movies.id.to_string()])
        .execute(f.database.pool())
        .await
        .expect("preference");
    let resume = list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(names(&resume), ["Bluey"], "Movies is excluded from latest");
    let in_movies = list(
        &f,
        "admin-token",
        &format!("/UserItems/Resume?parentId={}", f.movies.id),
    )
    .await;
    assert_eq!(
        names(&in_movies),
        ["Alien", "Heat"],
        "a parent overrides it"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_data_errors(pool: PgPool) {
    let f = fixture(pool).await;
    let [admin, erin] = f.users;
    let heat = format!("/UserItems/{}/UserData", f.heat.id);
    let (status, _) = get(&f, "erin-token", &heat).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
    let (status, body) = get(&f, "erin-token", &format!("{heat}?userId={admin}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = get(&f, "key-token", &heat).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an API key names no user");
    let (status, _) = get(&f, "key-token", "/UserItems/Resume").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user for the resume list");
    let (status, _) = get(
        &f,
        "admin-token",
        &format!("/UserItems/{}/UserData", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown item");
    let (status, _) = post(&f, "admin-token", &heat, &json!({"Rating": 11})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "rating out of range");
    let (status, _) = send(&f, Method::POST, "admin-token", &heat, None).await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "no JSON body, as in ASP.NET"
    );
    sqlx::query("UPDATE users SET enable_user_preference_access = false WHERE id = $1")
        .bind(erin)
        .execute(f.database.pool())
        .await
        .expect("policy");
    let bluey = format!("/UserItems/{}/UserData", f.bluey.id);
    let (status, body) = post(&f, "erin-token", &bluey, &json!({"Played": true})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        "\"User is not allowed to update this item user data.\""
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_series_counts_its_unplayed_episodes(pool: PgPool) {
    let f = fixture(pool).await;
    let (series, episodes) = add_show(&f).await;
    let uri = format!("/UserItems/{}/UserData", series.id);
    let data = user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(
        (data["UnplayedItemCount"].clone(), data["Played"].clone()),
        (json!(2), json!(false))
    );
    assert!(
        data.get("PlayedPercentage").is_none(),
        "folders have no share"
    );
    let first = format!("/UserItems/{}/UserData", episodes[0].id);
    user_data(&f, "erin-token", &first, Some(&json!({"Played": true}))).await;
    let data = user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(data["UnplayedItemCount"], 1);
    let second = format!("/UserItems/{}/UserData", episodes[1].id);
    user_data(&f, "erin-token", &second, Some(&json!({"Played": true}))).await;
    let data = user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(
        (data["UnplayedItemCount"].clone(), data["Played"].clone()),
        (json!(0), json!(true))
    );
    let marked = user_data(&f, "erin-token", &uri, Some(&json!({"Played": false}))).await;
    assert_eq!(
        marked["Played"], true,
        "a series' played state comes from its episodes"
    );
    let library = format!("/UserItems/{}/UserData", f.kids.id);
    let data = user_data(&f, "erin-token", &library, None).await;
    assert!(
        data.get("UnplayedItemCount").is_none(),
        "libraries are not counted"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn requested_fields_come_through(pool: PgPool) {
    let f = fixture(pool).await;
    let uri = format!(
        "/Items?ids={}&fields=Overview,Genres,ParentId,Path,People,DateCreated",
        f.heat.id
    );
    let result = list(&f, "admin-token", &uri).await;
    let heat = &result["Items"][0];
    assert_eq!(heat["Overview"], "A heist goes wrong.");
    assert_eq!(heat["Genres"], json!(["Crime"]));
    assert_eq!(heat["GenreItems"][0]["Name"], "Crime");
    assert_eq!(heat["ParentId"], f.movies.id.to_string().replace('-', ""));
    assert_eq!(heat["Path"], "/movies/Heat.mkv");
    assert_eq!(heat["People"], json!([]));
    assert_eq!(heat["VideoType"], "VideoFile");
    assert!(heat["DateCreated"].is_string(), "a date");
    let plain = list(&f, "admin-token", &format!("/Items?ids={}", f.heat.id)).await;
    assert!(plain["Items"][0].get("Overview").is_none(), "not asked for");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn related_items_fill_names_and_counts(pool: PgPool) {
    let f = fixture(pool).await;
    let mut series = item(ItemKind::Series, "/kids/Show", "Show", Some(&f.kids));
    series.values.studios = vec!["Ludo".to_owned()];
    let mut season = item(
        ItemKind::Season,
        "/kids/Show/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    let mut episode = item(
        ItemKind::Episode,
        "/kids/Show/Season 1/E1.mkv",
        "E1",
        Some(&season),
    );
    episode.is_folder = false;
    episode.links.series_id = Some(series.id);
    episode.links.season_id = Some(season.id);
    let mut loose = item(ItemKind::Episode, "/kids/Show/E9.mkv", "E9", Some(&series));
    loose.is_folder = false;
    loose.links.series_id = Some(series.id);
    loose.parent_index_number = Some(3);
    let mut trailer = item(
        ItemKind::Video,
        "/movies/trailers/Heat.mkv",
        "Heat trailer",
        None,
    );
    trailer.is_folder = false;
    trailer.extra_type = Some(jf_core::ExtraType::Trailer);
    trailer.links.owner_id = Some(f.heat.id);
    let mut featurette = trailer.clone();
    featurette.id = ItemId::from_key(
        ItemKind::Video,
        "/movies/featurettes/Making.mkv",
        "/data",
        PathCase::Sensitive,
    )
    .expect("video");
    featurette.extra_type = Some(jf_core::ExtraType::Featurette);
    let mut teaser = trailer.clone();
    teaser.id = ItemId::from_key(
        ItemKind::Video,
        "/movies/trailers/Teaser.mkv",
        "/data",
        PathCase::Sensitive,
    )
    .expect("video");
    for saved in [
        &series,
        &season,
        &episode,
        &loose,
        &trailer,
        &teaser,
        &featurette,
    ] {
        f.database.items().save(saved).await.expect("saves");
    }
    let uri = format!(
        "/Items?ids={},{},{},{}&fields=SeriesStudio,SpecialFeatureCount,LocalTrailerCount",
        episode.id, loose.id, season.id, f.heat.id
    );
    let result = list(&f, "admin-token", &uri).await;
    let items = &result["Items"];
    assert_eq!(items[0]["SeriesName"], "Show");
    assert_eq!(items[0]["SeasonName"], "Season 1");
    assert_eq!(items[0]["SeriesStudio"], "Ludo");
    assert_eq!(items[1]["SeasonName"], "Season 3", "no season item");
    assert_eq!(items[2]["SeriesName"], "Show");
    assert!(items[2].get("SeasonName").is_none(), "seasons have none");
    assert_eq!(items[3]["LocalTrailerCount"], 2);
    assert_eq!(items[3]["SpecialFeatureCount"], 1, "the featurette");
    assert_eq!(items[0]["LocalTrailerCount"], 0);
}

/// "Bluey Show" in Kids: a series with two episodes in its folder, saved
/// with their ancestors.
async fn add_show(f: &Fixture) -> (Item, Vec<Item>) {
    let mut series = item(
        ItemKind::Series,
        "/kids/Bluey Show",
        "Bluey Show",
        Some(&f.kids),
    );
    series.run_time_ticks = Some(200);
    let mut episodes = Vec::new();
    for number in 1..=2 {
        let path = format!("/kids/Bluey Show/E{number}.mkv");
        let mut episode = item(
            ItemKind::Episode,
            &path,
            &format!("E{number}"),
            Some(&series),
        );
        episode.is_folder = false;
        episode.links.series_id = Some(series.id);
        episode.run_time_ticks = Some(100);
        episodes.push(episode);
    }
    let items = f.database.items();
    let root_ancestors = items.ancestors(f.kids.id).await.expect("ancestors");
    items.save(&series).await.expect("series");
    let mut series_ancestors = vec![f.kids.id];
    series_ancestors.extend(root_ancestors);
    items
        .set_ancestors(series.id, &series_ancestors)
        .await
        .expect("ancestors");
    let mut episode_ancestors = vec![series.id];
    episode_ancestors.extend(series_ancestors);
    for episode in &episodes {
        items.save(episode).await.expect("episode");
        items
            .set_ancestors(episode.id, &episode_ancestors)
            .await
            .expect("ancestors");
    }
    (series, episodes)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn list_dtos_carry_the_users_data_and_counts(pool: PgPool) {
    let f = fixture(pool).await;
    let (series, episodes) = add_show(&f).await;
    // A season folder with a third episode; the first and third played.
    let mut season = item(
        ItemKind::Season,
        "/kids/Bluey Show/Season 2",
        "Season 2",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    let mut third = item(
        ItemKind::Episode,
        "/kids/Bluey Show/Season 2/E3.mkv",
        "E3",
        Some(&season),
    );
    third.is_folder = false;
    third.links.series_id = Some(series.id);
    third.links.season_id = Some(season.id);
    let items = f.database.items();
    let mut ancestors = items.ancestors(series.id).await.expect("ancestors");
    ancestors.insert(0, series.id);
    items.save(&season).await.expect("season");
    items
        .set_ancestors(season.id, &ancestors)
        .await
        .expect("ancestors");
    ancestors.insert(0, season.id);
    items.save(&third).await.expect("episode");
    items
        .set_ancestors(third.id, &ancestors)
        .await
        .expect("ancestors");
    for played in [&episodes[0], &third] {
        let uri = format!("/UserItems/{}/UserData", played.id);
        user_data(&f, "erin-token", &uri, Some(&json!({"Played": true}))).await;
    }
    let second = format!("/UserItems/{}/UserData", episodes[1].id);
    let update = json!({"PlaybackPositionTicks": 50, "IsFavorite": true});
    user_data(&f, "erin-token", &second, Some(&update)).await;
    let root = list(&f, "key-token", "/Items").await["Items"][0]["Id"]
        .as_str()
        .expect("the user root's id")
        .to_owned();
    let uri = format!(
        "/Items?ids={},{},{},{},{},{root}&fields=RecursiveItemCount,ChildCount,PlayAccess,CanDelete,CanDownload,CumulativeRunTimeTicks",
        series.id, episodes[1].id, f.kids.id, f.bluey.id, season.id
    );
    let result = list(&f, "erin-token", &uri).await;
    let [show, episode, library, movie, season_dto, user_root] =
        [0, 1, 2, 3, 4, 5].map(|index| &result["Items"][index]);
    assert_eq!(show["RecursiveItemCount"], 3, "episodes, not the season");
    assert_eq!(show["ChildCount"], 1, "a series counts seasons");
    assert_eq!(show["UserData"]["UnplayedItemCount"], 1);
    let percentage = show["UserData"]["PlayedPercentage"]
        .as_f64()
        .expect("a share");
    assert!(
        (percentage - 200.0 / 3.0).abs() < 1e-9,
        "two of three played: {percentage}"
    );
    assert_eq!(show["UserData"]["Played"], false);
    assert_eq!(show["CanDownload"], false, "a folder");
    assert_eq!(show["CumulativeRunTimeTicks"], 200);
    assert_eq!(season_dto["ChildCount"], 1, "a season counts its episodes");
    assert_eq!(season_dto["UserData"]["Played"], true);
    assert_eq!(user_root["ChildCount"], 1, "only her library");
    assert_eq!(episode["UserData"]["PlaybackPositionTicks"], 50);
    assert_eq!(episode["UserData"]["PlayedPercentage"], 50.0);
    assert_eq!(episode["UserData"]["IsFavorite"], true);
    assert!(episode.get("RecursiveItemCount").is_none(), "not a folder");
    assert_eq!(library["ChildCount"], 2, "Bluey and the show");
    assert!(
        library["UserData"].get("UnplayedItemCount").is_none(),
        "libraries are not counted"
    );
    assert_eq!(movie["PlayAccess"], "Full");
    assert_eq!(movie["CanDelete"], false, "erin may not delete");
    assert_eq!(movie["CanDownload"], true);
    assert_eq!(movie["UserData"]["Played"], false, "nothing stored");
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values)
         VALUES ($1, 'EnableContentDeletionFromFolders', $2)",
    )
    .bind(f.users[1])
    .bind(vec![f.kids.id.to_string()])
    .execute(f.database.pool())
    .await
    .expect("preference");
    let allowed = list(&f, "erin-token", &uri).await;
    assert_eq!(allowed["Items"][3]["CanDelete"], true, "in her library");
    let without = list(&f, "erin-token", &format!("{uri}&enableUserData=false")).await;
    let show = &without["Items"][0];
    assert!(show.get("UserData").is_none(), "user data off");
    assert!(
        show.get("RecursiveItemCount").is_none(),
        "only computed with user data"
    );
    assert_eq!(
        without["Items"][2]["ChildCount"], 2,
        "child counts without user data"
    );
    let key = list(&f, "key-token", &uri).await;
    assert!(
        key["Items"][1].get("UserData").is_none(),
        "an API key has no user"
    );
    assert_eq!(key["Items"][3]["CanDelete"], true);
}
