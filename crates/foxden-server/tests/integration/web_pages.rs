//! Our web client's pages under `/web/` (ADR 0032) through the full
//! HTTP shell: sign-in with a cookie, the libraries, a poster grid with
//! its island, sign-out, and the WASM package files.

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_api::SyncPlayHub;
use foxden_auth::PasswordHash;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_server::UnixSocketPeer;
use foxden_web::WasmPackage;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

pub(crate) struct Fixture {
    pub(crate) app: Router,
    pub(crate) config: Arc<ConfigStore>,
    pub(crate) database: Database,
    /// The server's SyncPlay groups, for tests to look into.
    pub(crate) sync_play: Arc<SyncPlayHub>,
    /// The startup problems the dashboard shows.
    pub(crate) warnings: Arc<foxden_api::ServerWarnings>,
    pub(crate) movies: ItemId,
    pub(crate) heat: ItemId,
    _dirs: TempDir,
}

fn item(kind: ItemKind, path: &str, name: &str, parent: Option<&Item>) -> Item {
    let id = ItemId::from_key(kind, path, "/data", PathCase::Sensitive).expect("a type");
    let mut item = Item::new(id, kind, name);
    item.path = Some(path.to_owned());
    item.names.sort_name = name.to_lowercase();
    item.links.parent_id = parent.map(|parent| parent.id);
    item.links.top_parent_id = parent.and_then(|parent| parent.links.top_parent_id);
    item.is_folder = kind != ItemKind::Movie;
    item
}

/// Root → user root → "Movies" with Heat (1995).
async fn save_library(database: &Database) -> [ItemId; 2] {
    let root = item(ItemKind::AggregateFolder, "/data/root", "root", None);
    let user_root = item(
        ItemKind::UserRootFolder,
        "/data/root/default",
        "Media Folders",
        Some(&root),
    );
    let mut movies = item(
        ItemKind::CollectionFolder,
        "/data/root/default/Movies",
        "Movies",
        Some(&user_root),
    );
    movies.links.top_parent_id = Some(movies.id);
    let library = Library {
        id: movies.id,
        name: "Movies".to_owned(),
        library_type: Some(LibraryType::Movies),
        options: LibraryOptions::default(),
    };
    database
        .libraries()
        .insert(&library)
        .await
        .expect("library");
    let mut heat = item(ItemKind::Movie, "/movies/Heat.mkv", "Heat", Some(&movies));
    heat.dates.production_year = Some(1995);
    heat.media_type = Some(MediaType::Video);
    heat.run_time_ticks = Some(72_000_000_000);
    heat.overview = Some("A heist goes wrong.".to_owned());
    heat.people = vec![
        credit("Michael Mann", PersonKind::Director, None),
        credit("Al Pacino", PersonKind::Actor, Some("Vincent Hanna")),
    ];
    let items = database.items();
    for saved in [&root, &user_root, &movies, &heat] {
        items.save(saved).await.expect("item");
    }
    items
        .set_ancestors(user_root.id, &[root.id])
        .await
        .expect("ancestors");
    items
        .set_ancestors(movies.id, &[user_root.id, root.id])
        .await
        .expect("ancestors");
    items
        .set_ancestors(heat.id, &[movies.id, user_root.id, root.id])
        .await
        .expect("ancestors");
    [movies.id, heat.id]
}

fn credit(name: &str, kind: PersonKind, role: Option<&str>) -> ItemPerson {
    ItemPerson {
        id: foxden_core::person_id(name, Path::new("/data"), PathCase::Sensitive),
        name: name.to_owned(),
        kind,
        role: role.map(str::to_owned),
        sort_order: None,
        image_url: None,
    }
}

pub(crate) async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    // The server's folders apart from the tests' media folders: a
    // library inside them is refused.
    let server_dir = dirs.path().join("server");
    std::fs::create_dir(&server_dir).expect("server folder");
    let config = Arc::new(ConfigStore::open(&server_dir).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, authentication_provider_id,
                            password_reset_provider_id, is_administrator, is_hidden)
         VALUES ($1, 'erin', $2, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', false, false)",
    )
    .bind(Uuid::new_v4())
    .bind(PasswordHash::create("secret").to_string())
    .execute(&pool)
    .await
    .expect("user");
    let [movies, heat] = save_library(&database).await;
    let site = dirs.path().join("web");
    std::fs::create_dir_all(site.join("pkg")).expect("site");
    std::fs::write(site.join("pkg/foxden_web.js"), "export default 1;").expect("package");
    let state = AppState::new(
        Arc::clone(&config),
        database.clone(),
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(&server_dir)),
    );
    Fixture {
        sync_play: Arc::clone(&state.sync_play),
        warnings: Arc::clone(&state.warnings),
        app: foxden_server::app(state, &site),
        config,
        database,
        movies,
        heat,
        _dirs: dirs,
    }
}

pub(crate) async fn send(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    form: Option<&str>,
) -> Response {
    send_from(fixture, method, uri, cookie, form, "same-origin").await
}

/// `send`, from a page of `site` (`Sec-Fetch-Site`).
pub(crate) async fn send_from(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    form: Option<&str>,
    site: &str,
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("sec-fetch-site", site);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    if form.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    let body = form.map_or_else(Body::empty, |form| Body::from(form.to_owned()));
    let request = request.body(body).expect("request");
    fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
}

pub(crate) async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

pub(crate) fn location(response: &Response) -> &str {
    response.headers()[header::LOCATION]
        .to_str()
        .expect("ASCII")
}

/// The `name=value` parts of the response's `Set-Cookie` headers.
pub(crate) fn cookies(response: &Response, path: &str) -> Vec<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| {
            let text = value.to_str().expect("ASCII");
            assert!(
                text.contains("HttpOnly") && text.contains(&format!("Path={path};")),
                "{text}"
            );
            text.split(';').next().expect("a pair").to_owned()
        })
        .collect()
}

#[foxden_test_database::test]
async fn sign_in_browse_and_sign_out(pool: PgPool) {
    let f = fixture(pool).await;
    let anonymous = send(&f, "GET", "/web/", None, None).await;
    assert_eq!(anonymous.status(), StatusCode::SEE_OTHER, "signed out");
    assert_eq!(location(&anonymous), "/web/login");
    let form = text(send(&f, "GET", "/web/login", None, None).await).await;
    assert!(
        form.starts_with("<!DOCTYPE html>") && form.contains("name=\"password\""),
        "{form}"
    );
    assert!(!form.contains("modulepreload"), "no islands, no WASM");

    let wrong = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=nope"),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::OK, "the form again");
    assert!(
        text(wrong)
            .await
            .contains("Invalid username or password. Please try again."),
        "with the error"
    );
    // The API answers an empty name 400, as Jellyfin does.
    let nameless = send(&f, "POST", "/web/login", None, Some("username=&password=x")).await;
    assert_eq!(nameless.status(), StatusCode::OK, "the form again");
    assert!(
        text(nameless)
            .await
            .contains("Invalid username or password. Please try again."),
        "with the error"
    );
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    assert_eq!(signed_in.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&signed_in), "/web/");
    let cookie = cookies(&signed_in, "/web").join("; ");
    assert!(
        cookie.starts_with("foxden_token=") && cookie.contains("; foxden_device="),
        "{cookie}"
    );

    let home = text(send(&f, "GET", "/web/", Some(&cookie), None).await).await;
    let library_link = format!("/web/library/{}", f.movies.as_uuid().simple());
    assert!(
        home.contains("Movies") && home.contains(&format!("href=\"{}\"", &library_link[1..])),
        "{home}"
    );
    let library = send(&f, "GET", &library_link, Some(&cookie), None).await;
    assert_eq!(library.status(), StatusCode::OK);
    let library = text(library).await;
    assert!(
        library.contains("Heat") && library.contains("1995"),
        "{library}"
    );
    assert!(library.contains("<leptos-island"), "the selection's island");
    assert!(
        library.contains("data-card-size") && !library.contains("PosterGrid"),
        "the card size slider is plain HTML (navigation.js): {library}"
    );
    assert!(
        library.contains("1-1 of 1") && library.contains(">Favorites</a>"),
        "pager and tabs: {library}"
    );
    let sorted =
        format!("{library_link}?tab=movies&sort=PremiereDate&order=Descending&filter=played");
    let none = text(send(&f, "GET", &sorted, Some(&cookie), None).await).await;
    assert!(
        none.contains("0-0 of 0") && !none.contains(">Heat<"),
        "nothing played yet: {none}"
    );
    let filtered = |query: &str| format!("{library_link}?tab=movies&{query}");
    let of_1995 = text(
        send(
            &f,
            "GET",
            &filtered("f=unplayed&years=1995"),
            Some(&cookie),
            None,
        )
        .await,
    )
    .await;
    assert!(
        of_1995.contains(">Heat<") && of_1995.contains("Filters (2)"),
        "the filter panel's choices: {of_1995}"
    );
    assert!(
        of_1995.contains(r#"name="years" value="1995" checked"#),
        "{of_1995}"
    );
    assert!(
        !library.contains(r#"name="years""#) && library.contains("data-filter-values="),
        "the dialog's values come when it opens: {library}"
    );
    let values = text(
        send(
            &f,
            "GET",
            &format!("{library_link}/filters?tab=movies"),
            Some(&cookie),
            None,
        )
        .await,
    )
    .await;
    assert!(
        values.contains("filter-values") && values.contains(r#"name="years" value="1995""#),
        "/Items/Filters' years: {values}"
    );
    let of_2001 = text(send(&f, "GET", &filtered("years=2001"), Some(&cookie), None).await).await;
    assert!(
        of_2001.contains("0-0 of 0") && !of_2001.contains(">Heat<"),
        "{of_2001}"
    );
    let suggestions = text(
        send(
            &f,
            "GET",
            &format!("{library_link}?tab=suggestions"),
            Some(&cookie),
            None,
        )
        .await,
    )
    .await;
    assert!(
        suggestions.contains("Recently Added Movies") && suggestions.contains(">Heat<"),
        "the suggestions rows: {suggestions}"
    );
    assert!(
        !suggestions.contains("of 1") && !suggestions.contains("<form class=\"view-options"),
        "rows, not a list: {suggestions}"
    );
    let genres = text(
        send(
            &f,
            "GET",
            &format!("{library_link}?tab=genres"),
            Some(&cookie),
            None,
        )
        .await,
    )
    .await;
    assert!(
        genres.contains("?tab=genres\" aria-current=\"page\""),
        "the genres tab: {genres}"
    );
    assert!(
        library.contains("/web") && library.contains("foxden_web"),
        "its loader: {library}"
    );
    let heat_link = format!("/web/item/{}", f.heat.as_uuid().simple());
    assert!(library.contains(&heat_link[1..]), "cards lead to the item");
    let details = text(send(&f, "GET", &heat_link, Some(&cookie), None).await).await;
    assert!(
        details.contains("A heist goes wrong.") && details.contains("<video"),
        "{details}"
    );
    assert!(
        details.contains("VideoPlayer_")
            && details.contains("data-start")
            && details.contains("&quot;api_key&quot;:"),
        "the player island, idle until started: {details}"
    );
    assert!(
        !details.contains("/stream"),
        "no stream before PlaybackInfo"
    );
    let folder = send(
        &f,
        "GET",
        &format!("/web/item/{}", f.movies.as_uuid().simple()),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        location(&folder),
        library_link,
        "folders show their contents"
    );
    let missing = send(&f, "GET", "/web/library/not-an-id!", Some(&cookie), None).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let version = WasmPackage::read(&f._dirs.path().join("web/pkg"));
    let loader = format!("/web/{}/foxden_web.js", version.served_dir());
    assert!(
        library.contains(&format!("({:?}, {:?}", "/web", version.served_dir())),
        "the loader names the package's version: {library}"
    );
    let package = send(&f, "GET", &loader, None, None).await;
    assert_eq!(
        package.status(),
        StatusCode::OK,
        "the WASM loader is served"
    );
    assert_eq!(
        package.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable",
        "kept for good: a new build has a new address"
    );
    let unversioned = send(&f, "GET", "/web/pkg/foxden_web.js", None, None).await;
    assert_ne!(
        unversioned.status(),
        StatusCode::OK,
        "only below its version"
    );

    let signed_out = send(&f, "POST", "/web/logout", Some(&cookie), None).await;
    assert_eq!(location(&signed_out), "/web/login");
    assert_eq!(
        cookies(&signed_out, "/web"),
        ["foxden_token=", "foxden_guest="],
        "the token is forgotten"
    );
    let stale = send(&f, "GET", "/web/", Some(&cookie), None).await;
    assert_eq!(location(&stale), "/web/login", "the session ended");
}

/// Behind a base URL (`/jf`), the pages say so: `<base href>`, the
/// redirects, the cookie path and the island loader.
#[foxden_test_database::test]
async fn pages_follow_the_base_url(pool: PgPool) {
    let f = fixture(pool).await;
    let mut network = (*f.config.network()).clone();
    network.base_url = "/jf".to_owned();
    f.config.save_network(network).expect("save");
    let anonymous = send(&f, "GET", "/jf/web/", None, None).await;
    assert_eq!(location(&anonymous), "/jf/web/login");
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/jf/web/login", None, Some(form)).await;
    assert_eq!(location(&signed_in), "/jf/web/");
    let cookie = cookies(&signed_in, "/jf/web").join("; ");
    let home = text(send(&f, "GET", "/jf/web/", Some(&cookie), None).await).await;
    assert!(home.contains("<base href=\"/jf/\">"), "{home}");
    let library = format!("/jf/web/library/{}", f.movies.as_uuid().simple());
    let library = text(send(&f, "GET", &library, Some(&cookie), None).await).await;
    assert!(
        library.contains("(\"/jf/web\", \"pkg/"),
        "the loader's root: {library}"
    );
    let old_start = send(&f, "GET", "/jf/web/index.html", Some(&cookie), None).await;
    assert_eq!(location(&old_start), "/jf/web/");
}

/// Pages speak the browser's language (jellyfin-web's translations):
/// `Accept-Language`, else the language chosen in our settings.
#[foxden_test_database::test]
async fn pages_speak_the_browser_language(pool: PgPool) {
    let f = fixture(pool).await;
    let request = Request::get("/web/login")
        .header(header::ACCEPT_LANGUAGE, "de-DE,de;q=0.9,en;q=0.8")
        .body(Body::empty())
        .expect("request");
    let german = text(f.app.clone().oneshot(request).await.expect("infallible")).await;
    assert!(
        german.contains("<html lang=\"de\" dir=\"ltr\">"),
        "{german}"
    );
    assert!(
        german.contains("Einloggen") && german.contains("Passwort"),
        "{german}"
    );
    let chosen = send(&f, "GET", "/web/login", Some("foxden_language=ar"), None).await;
    let arabic = text(chosen).await;
    assert!(
        arabic.contains("<html lang=\"ar\" dir=\"rtl\">"),
        "right to left"
    );
}

/// A page asked for while signed out comes back after signing in, with a
/// password or with Quick Connect approved on another device.
#[foxden_test_database::test]
async fn sign_in_returns_to_the_page_asked_for(pool: PgPool) {
    let f = fixture(pool).await;
    let heat = format!("/web/item/{}", f.heat.as_uuid().simple());
    let asked = send(&f, "GET", &heat, None, None).await;
    let login = location(&asked).to_owned();
    let encoded = format!(
        "/web/login?next=%2Fweb%2Fitem%2F{}",
        f.heat.as_uuid().simple()
    );
    assert_eq!(login, encoded, "the page is remembered");
    let page = text(send(&f, "GET", &login, None, None).await).await;
    assert!(
        page.contains(&format!("name=\"next\" value=\"{heat}\"")),
        "{page}"
    );
    let quick_link = format!("web/login/quick-connect?next={}", heat.replace('/', "%2F"));
    assert!(
        page.contains(&quick_link),
        "Quick Connect is on by default: {page}"
    );
    assert!(!page.contains("modulepreload"), "and needs no script");
    let form = format!(
        "username=erin&password=secret&next={}",
        heat.replace('/', "%2F")
    );
    let signed_in = send(&f, "POST", "/web/login", None, Some(&form)).await;
    assert_eq!(location(&signed_in), heat, "back to the page");
    let hostile = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret&next=%2F%2Fevil.example"),
    )
    .await;
    assert_eq!(location(&hostile), "/web/", "never another site");

    // Quick Connect: this browser asks for a code, a signed-in device
    // approves it, the page (reloading itself) signs in.
    let asking = send(&f, "GET", &format!("/{quick_link}"), None, None).await;
    assert_eq!(asking.headers()["refresh"], "5", "polls like jellyfin-web");
    let pending: Vec<String> = asking
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| {
            value
                .to_str()
                .expect("ASCII")
                .split(';')
                .next()
                .expect("a pair")
                .to_owned()
        })
        .collect();
    let page = text(asking).await;
    let code = page
        .split("class=\"quick-connect-code\">")
        .nth(1)
        .and_then(|rest| rest.split('<').next())
        .expect("the code")
        .to_owned();
    let token = cookies(&signed_in, "/web")[0]
        .trim_start_matches("foxden_token=")
        .to_owned();
    let approve = Request::post(format!("/QuickConnect/Authorize?code={code}")).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
    let approved = f
        .app
        .clone()
        .oneshot(approve.body(Body::empty()).expect("request"))
        .await
        .expect("infallible");
    assert_eq!(
        approved.status(),
        StatusCode::OK,
        "approved on the other device"
    );
    let pending = pending.join("; ");
    let done = send(&f, "GET", &format!("/{quick_link}"), Some(&pending), None).await;
    assert_eq!(location(&done), heat, "signed in and back to the page");
    let set: Vec<&str> = done
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().expect("ASCII"))
        .collect();
    assert!(
        set.iter()
            .any(|cookie| cookie.starts_with("foxden_token=")
                && !cookie.starts_with("foxden_token=;")),
        "{set:?}"
    );
    assert!(
        set.iter()
            .any(|cookie| cookie.starts_with("foxden_quick_connect=;")),
        "the secret is forgotten"
    );
    let stale = send(
        &f,
        "GET",
        "/web/login/quick-connect",
        Some("foxden_quick_connect=nope"),
        None,
    )
    .await;
    assert_eq!(stale.status(), StatusCode::OK, "the form again");
    assert!(
        text(stale).await.contains("Quick Connect was deactivated"),
        "with the reason"
    );
}

/// The home page's rows: Continue Watching after a stop half way, and the
/// latest items of each library.
#[foxden_test_database::test]
async fn home_rows_follow_playback(pool: PgPool) {
    let f = fixture(pool).await;
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/web/login", None, Some(form)).await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let token = cookies(&signed_in, "/web")[0]
        .trim_start_matches("foxden_token=")
        .to_owned();
    let home = text(send(&f, "GET", "/web/", Some(&cookie), None).await).await;
    assert!(home.contains("Recently Added in Movies"), "{home}");
    assert!(!home.contains("Continue Watching"), "nothing started yet");
    let socket = format!("<body data-socket=\"socket?api_key={token}&amp;deviceId=");
    assert!(home.contains(&socket), "the page keeps a socket: {home}");
    assert!(
        home.contains("data-live-refresh"),
        "the home page refreshes itself: {home}"
    );
    let stop = Request::post("/Sessions/Playing/Stopped")
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(format!(
            "{{\"ItemId\":\"{}\",\"PositionTicks\":36000000000}}",
            f.heat.as_uuid().simple()
        )))
        .expect("request");
    let stopped = f.app.clone().oneshot(stop).await.expect("infallible");
    assert_eq!(stopped.status(), StatusCode::NO_CONTENT);
    let home = text(send(&f, "GET", "/web/", Some(&cookie), None).await).await;
    assert!(home.contains("Continue Watching"), "{home}");
    assert!(
        home.contains("card wide playable") && home.contains("width:50.0%"),
        "half watched: {home}"
    );
    let id = f.heat.as_uuid().simple().to_string();
    for expected in [
        format!("action=\"web/item/{id}/played\""),
        format!("action=\"web/item/{id}/hidden\""),
        "Remove from Continue Watching".to_owned(),
    ] {
        assert!(home.contains(&expected), "the card's menu: {expected}");
    }
    // The item's page resumes, or starts over.
    let page = format!("/web/item/{}", f.heat.as_uuid().simple());
    let details = text(send(&f, "GET", &page, Some(&cookie), None).await).await;
    for expected in [
        "data-play=\"\"",
        "Resume",
        "data-play-over=\"\"",
        "Play from beginning",
    ] {
        assert!(details.contains(expected), "{expected}: {details}");
    }
    // "Remove from Continue Watching" (ADR 0026) empties the row.
    let hidden = send(
        &f,
        "POST",
        &format!("/web/item/{id}/hidden"),
        Some(&cookie),
        Some("value=true&next=/web/"),
    )
    .await;
    assert_eq!(location(&hidden), "/web/", "back home");
    let home = text(send(&f, "GET", "/web/", Some(&cookie), None).await).await;
    assert!(!home.contains("Continue Watching"), "no longer tracked");
}

/// The playback and subtitle settings: each stored where jellyfin-web
/// stores it, and shown again by the pages.
#[foxden_test_database::test]
async fn user_settings_store_where_jellyfin_web_does(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/web/login", None, Some(form)).await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let token = cookies(&signed_in, "/web")[0]
        .trim_start_matches("foxden_token=")
        .to_owned();
    let page = page_text(&f, &cookie, "/web/settings/playback").await;
    for expected in [
        "Skip forward length",
        "value=\"30000\" selected",
        "aria-current=\"page\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let saved = send(
        &f,
        "POST",
        "/web/settings/playback",
        Some(&cookie),
        Some("audio=fra&next-episode=true&skip-forward=15000&skip-back=5000"),
    )
    .await;
    assert_eq!(location(&saved), "/web/settings/playback");
    let subtitles = send(
        &f,
        "POST",
        "/web/settings/subtitles",
        Some(&cookie),
        Some("language=eng&mode=Always"),
    )
    .await;
    assert_eq!(location(&subtitles), "/web/settings/subtitles");
    let api = |path: &'static str| {
        let token = token.clone();
        let app = f.app.clone();
        async move {
            let request = Request::get(path)
                .header(
                    header::AUTHORIZATION,
                    format!("MediaBrowser Token=\"{token}\""),
                )
                .body(Body::empty())
                .expect("request");
            let answer = app.oneshot(request).await.expect("infallible");
            serde_json::from_str::<serde_json::Value>(&text(answer).await).expect("JSON")
        }
    };
    let user = api("/Users/Me").await;
    let configuration = &user["Configuration"];
    assert_eq!(configuration["AudioLanguagePreference"], "fra");
    assert_eq!(configuration["EnableNextEpisodeAutoPlay"], true);
    assert_eq!(configuration["PlayDefaultAudioTrack"], false, "unticked");
    assert_eq!(configuration["SubtitleLanguagePreference"], "eng");
    assert_eq!(configuration["SubtitleMode"], "Always");
    let preferences = api("/DisplayPreferences/usersettings?client=emby").await;
    assert_eq!(preferences["CustomPrefs"]["skipForwardLength"], "15000");
    assert_eq!(preferences["CustomPrefs"]["skipBackLength"], "5000");
    assert_eq!(
        preferences["CustomPrefs"]["enableNextVideoInfoOverlay"], "False",
        "a typed preference, printed as C# prints it"
    );
    assert_eq!(
        preferences["CustomPrefs"]["rsenablenextvideoinfooverlay"], "false",
        "our copy (ADR 0037)"
    );
    let page = page_text(&f, &cookie, "/web/settings/playback").await;
    assert!(
        page.contains("value=\"15000\" selected"),
        "shown again: {page}"
    );
    let page = page_text(&f, &cookie, "/web/settings/subtitles").await;
    assert!(page.contains("value=\"Always\" selected"), "{page}");
    // Per-library defaults (P23.8n): each page keeps the other's part.
    let page = page_text(&f, &cookie, "/web/settings/playback").await;
    let library = page
        .split("name=\"audio-")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a library's audio choice")
        .to_owned();
    let saved = send(
        &f,
        "POST",
        "/web/settings/playback/libraries",
        Some(&cookie),
        Some(&format!("audio-{library}=jpn")),
    )
    .await;
    assert_eq!(location(&saved), "/web/settings/playback");
    send(
        &f,
        "POST",
        "/web/settings/subtitles/libraries",
        Some(&cookie),
        Some(&format!("language-{library}=eng&mode-{library}=Always")),
    )
    .await;
    let stored: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT audio_language, subtitle_language, subtitle_mode FROM library_track_defaults",
    )
    .fetch_one(&pool)
    .await
    .expect("one library's defaults");
    assert_eq!(
        stored,
        (
            Some("jpn".to_owned()),
            Some("eng".to_owned()),
            Some("Always".to_owned())
        )
    );
    let page = page_text(&f, &cookie, "/web/settings/playback").await;
    assert!(page.contains("value=\"jpn\" selected"), "{page}");
    browser_kept_fields(&f, &cookie).await;
}

/// The settings jellyfin-web keeps in the browser are rendered for the
/// `LocalSettings` island under its keys (P15.12c2).
async fn browser_kept_fields(f: &Fixture, cookie: &str) {
    let playback = page_text(f, cookie, "/web/settings/playback").await;
    for expected in [
        "id=\"local-settings\"",
        "data-quality=\"Video-true\"",
        "data-quality=\"Video-false\"",
        "data-quality=\"Audio-false\"",
        "<option value=\"1500000\">1.5 Mbps</option>",
        "<option value=\"64000\">64 kbps</option>",
    ] {
        assert!(playback.contains(expected), "{expected}: {playback}");
    }
    let subtitles = page_text(f, cookie, "/web/settings/subtitles").await;
    for expected in [
        "data-key=\"subtitleburnin\"",
        "<option value=\"allcomplexformats\">",
        "data-key=\"alwaysBurnInSubtitleWhenTranscoding\"",
        "data-key=\"foxden-subtitle-size\"",
        "data-key=\"foxden-subtitle-font\"",
        "data-key=\"foxden-subtitle-position\"",
        "<option value=\"#ffff00\">",
    ] {
        assert!(subtitles.contains(expected), "{expected}: {subtitles}");
    }
    let display = page_text(f, cookie, "/web/settings/display").await;
    let key = display
        .split("data-key=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default();
    let (user_id, name) = key.split_at(key.len().min(32));
    assert!(
        user_id.len() == 32
            && user_id.chars().all(|c| c.is_ascii_hexdigit())
            && name == "-language",
        "jellyfin-web's per-user key: {key}"
    );
    for expected in [
        "data-cookie=\"foxden_language\" data-cookie-path=\"/web\"",
        "<option value=\"bn_BD\">",
        "Display language",
        &format!("data-key=\"{user_id}-screensaver\""),
        &format!("data-key=\"{user_id}-screensaverTime\""),
        &format!("data-key=\"{user_id}-backdropScreensaverInterval\""),
        "<option value=\"backdropscreensaver\">",
        "name=\"pagesize\"",
        "name=\"nextupdays\"",
        "name=\"missing\"",
    ] {
        assert!(display.contains(expected), "{expected}: {display}");
    }
    let shell = page_text(f, cookie, "/web/").await;
    assert!(
        shell.contains(&format!("data-user=\"{user_id}\"")),
        "the page script's user: {shell}"
    );
}

/// The favourites page: jellyfin-web's empty message, then a favourite
/// in its section; the drawer links it.
#[foxden_test_database::test]
async fn favorites_list_the_marked_items(pool: PgPool) {
    let f = fixture(pool).await;
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/web/login", None, Some(form)).await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let empty = page_text(&f, &cookie, "/web/favorites").await;
    assert!(
        empty.contains("No favorites are currently available."),
        "{empty}"
    );
    assert!(
        empty.contains("href=\"web/favorites\" aria-current=\"page\""),
        "the drawer's entry, current: {empty}"
    );
    let id = f.heat.as_uuid().simple().to_string();
    let marked = send(
        &f,
        "POST",
        &format!("/web/item/{id}/favorite"),
        Some(&cookie),
        Some("value=true&next=/web/favorites"),
    )
    .await;
    assert_eq!(location(&marked), "/web/favorites");
    let page = page_text(&f, &cookie, "/web/favorites").await;
    assert!(
        page.contains(">Movies</h2>") && page.contains(">Heat<"),
        "{page}"
    );
    assert!(!page.contains("No favorites"), "{page}");
}

/// The search page: results grouped as jellyfin-web groups them, a
/// message when nothing matches, the top bar's way there.
#[foxden_test_database::test]
async fn search_groups_results(pool: PgPool) {
    let f = fixture(pool).await;
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/web/login", None, Some(form)).await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let empty = page_text(&f, &cookie, "/web/search").await;
    assert!(
        empty.contains("data-live-search") && empty.contains("autofocus"),
        "a field ready for typing: {empty}"
    );
    assert!(
        empty.contains("href=\"web/search\""),
        "the top bar's button"
    );
    let found = page_text(&f, &cookie, "/web/search?q=hea").await;
    assert!(found.contains(">Movies</h2>"), "{found}");
    assert!(found.contains(">Heat<"), "{found}");
    let none = page_text(&f, &cookie, "/web/search?q=zzzz").await;
    assert!(
        none.contains("Sorry! No results found for \"zzzz\""),
        "{none}"
    );
}

/// The home screen settings: sections in the order and choice the user
/// saves, kept where jellyfin-web keeps them, and the merged row.
#[foxden_test_database::test]
async fn home_sections_follow_the_settings(pool: PgPool) {
    let f = fixture(pool).await;
    let form = "username=erin&password=secret";
    let signed_in = send(&f, "POST", "/web/login", None, Some(form)).await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let token = cookies(&signed_in, "/web")[0]
        .trim_start_matches("foxden_token=")
        .to_owned();
    let home = page_text(&f, &cookie, "/web/").await;
    let position = |page: &str, text: &str| page.find(text).unwrap_or(usize::MAX);
    assert!(
        position(&home, "My Media") < position(&home, "Recently Added in Movies"),
        "jellyfin-web's default order: {home}"
    );
    assert!(home.contains("href=\"web/settings/home\""), "{home}");
    let settings = page_text(&f, &cookie, "/web/settings/home").await;
    for expected in [
        "id=\"home-section-order\"",
        "value=\"nextup\"",
        "Continue Listening",
        "name=\"library\"",
        "Display on home screen",
        "name=\"hideplayed\"",
    ] {
        assert!(settings.contains(expected), "{expected}: {settings}");
    }

    let saved = send(
        &f,
        "POST",
        "/web/settings/home",
        Some(&cookie),
        Some("order=latestmedia&show=latestmedia&order=smalllibrarytiles&show=smalllibrarytiles&order=resume&merge=true"),
    )
    .await;
    assert_eq!(location(&saved), "/web/", "back home");
    let home = page_text(&f, &cookie, "/web/").await;
    assert!(
        position(&home, "Recently Added in Movies") < position(&home, "My Media"),
        "the saved order: {home}"
    );
    let request = Request::get("/DisplayPreferences/usersettings?client=emby")
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .body(Body::empty())
        .expect("request");
    let answer = f.app.clone().oneshot(request).await.expect("infallible");
    let preferences: serde_json::Value = serde_json::from_str(&text(answer).await).expect("JSON");
    let custom = &preferences["CustomPrefs"];
    assert_eq!(custom["homesection0"], "latestmedia");
    assert_eq!(custom["homesection1"], "smalllibrarytiles");
    assert_eq!(custom["homesection2"], "none", "unticked");
    assert_eq!(custom["rsmergeresumenextup"], "true");
}

/// A library page's cards can be selected (P15.12d): the bar's form
/// marks the posted ids played or not and returns to the page.
#[foxden_test_database::test]
async fn selected_cards_are_marked(pool: PgPool) {
    let f = fixture(pool).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let library = f.movies.as_uuid().simple().to_string();
    let heat = f.heat.as_uuid().simple().to_string();
    let page = format!("/web/library/{library}");
    let listing = page_text(&f, &cookie, &page).await;
    for expected in [
        "data-multi-select",
        "data-select-start",
        "action=\"web/items/played\"",
        "name=\"value\" value=\"false\" class=\"button\">Mark unplayed</button>",
        "data-id=\"",
    ] {
        assert!(listing.contains(expected), "{expected}: {listing}");
    }
    assert!(!listing.contains("badge played"), "{listing}");
    let next = format!("/web/library/{library}?tab=movies&sort=SortName&order=Ascending&start=0");
    assert!(
        listing.contains(&next.replace('&', "&amp;")),
        "the page to return to: {listing}"
    );
    let encoded = next
        .replace('/', "%2F")
        .replace('?', "%3F")
        .replace('&', "%26")
        .replace('=', "%3D");
    let mark = |value: &str| format!("next={encoded}&value={value}&id={heat}");
    let marked = send(
        &f,
        "POST",
        "/web/items/played",
        Some(&cookie),
        Some(&mark("true")),
    )
    .await;
    assert_eq!(marked.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&marked), next);
    assert!(page_text(&f, &cookie, &page).await.contains("badge played"));
    send(
        &f,
        "POST",
        "/web/items/played",
        Some(&cookie),
        Some(&mark("false")),
    )
    .await;
    assert!(!page_text(&f, &cookie, &page).await.contains("badge played"));
    for (form, site, status) in [
        (format!("id={heat}"), "same-origin", StatusCode::BAD_REQUEST),
        (
            "value=true&id=../Users".to_owned(),
            "same-origin",
            StatusCode::BAD_REQUEST,
        ),
        (mark("true"), "cross-site", StatusCode::FORBIDDEN),
    ] {
        let refused = send_from(
            &f,
            "POST",
            "/web/items/played",
            Some(&cookie),
            Some(&form),
            site,
        )
        .await;
        assert_eq!(refused.status(), status, "{form}");
    }
}

/// An item's page: details, people, and the played and favourite forms,
/// which change the user's data and return to the page.
#[foxden_test_database::test]
async fn item_details_and_marks(pool: PgPool) {
    let f = fixture(pool).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let id = f.heat.as_uuid().simple().to_string();
    let page = format!("/web/item/{id}");
    let details = text(send(&f, "GET", &page, Some(&cookie), None).await).await;
    for expected in [
        "<dt>Director</dt>",
        ">Michael Mann</a>",
        "Cast &amp; Crew",
        "as Vincent Hanna",
        "data-play",
        "2h 0m",
        &format!("action=\"web/item/{id}/played\""),
    ] {
        assert!(details.contains(expected), "{expected}: {details}");
    }
    assert!(
        details.contains("title=\"Mark played\"") && details.contains("aria-pressed=\"false\""),
        "not played yet: {details}"
    );

    let played = send(
        &f,
        "POST",
        &format!("{page}/played"),
        Some(&cookie),
        Some("value=true"),
    )
    .await;
    assert_eq!(played.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&played), page, "back to the item");
    let favorite = send(
        &f,
        "POST",
        &format!("{page}/favorite"),
        Some(&cookie),
        Some("value=true&next=/web/"),
    )
    .await;
    assert_eq!(location(&favorite), "/web/", "to the page named");
    let details = text(send(&f, "GET", &page, Some(&cookie), None).await).await;
    assert!(
        details.contains("title=\"Played\"") && details.contains("title=\"Favorite\""),
        "both marks set: {details}"
    );
    assert!(!details.contains("aria-pressed=\"false\""), "{details}");

    let forged = send_from(
        &f,
        "POST",
        &format!("{page}/favorite"),
        Some(&cookie),
        Some("value=false"),
        "cross-site",
    )
    .await;
    assert_eq!(
        forged.status(),
        StatusCode::FORBIDDEN,
        "another site's form"
    );
    let elsewhere = send(
        &f,
        "POST",
        &format!("{page}/played"),
        Some(&cookie),
        Some("value=false&next=https://evil.example/"),
    )
    .await;
    assert_eq!(location(&elsewhere), "/web/", "never off the client");
}

/// The page at `path`, as text.
impl Fixture {
    /// "Heat"'s id, as pages write it.
    pub(crate) fn heat_id(&self) -> String {
        self.heat.as_uuid().simple().to_string()
    }

    /// The movie library's id, as pages write it.
    pub(crate) fn movies_id(&self) -> String {
        self.movies.as_uuid().simple().to_string()
    }
}

pub(crate) async fn page_text(f: &Fixture, cookie: &str, path: &str) -> String {
    text(send(f, "GET", path, Some(cookie), None).await).await
}

/// Episode `number` of `season`: aired in 2018 + `number`, directed by
/// Ada Lind, the second written by Wes Hale.
fn show_episode(number: i32, series: &Item, season: &Item) -> Item {
    let path = format!("/shows/Night Shift/Season 1/E{number}.mkv");
    let mut episode = item(
        ItemKind::Episode,
        &path,
        &format!("Shift {number}"),
        Some(season),
    );
    episode.is_folder = false;
    episode.media_type = Some(MediaType::Video);
    episode.links.series_id = Some(series.id);
    episode.links.season_id = Some(season.id);
    episode.parent_index_number = Some(1);
    episode.index_number = Some(number);
    episode.dates.production_year = Some(2018 + number);
    episode.overview = Some(format!("Night {number} goes wrong."));
    episode.people = vec![credit("Ada Lind", PersonKind::Director, None)];
    if number == 2 {
        episode
            .people
            .push(credit("Wes Hale", PersonKind::Writer, None));
    }
    episode
}

/// A series "Night Shift" with one season of two episodes (2019, 2020),
/// each directed and the second also written, below `movies`; returns the
/// series, the season and the two episodes.
pub(crate) async fn save_show(f: &Fixture) -> [ItemId; 4] {
    let items = f.database.items();
    let library = items.get(f.movies).await.expect("query").expect("library");
    let mut ancestors = vec![f.movies];
    ancestors.extend(items.ancestors(f.movies).await.expect("ancestors"));
    let series = item(
        ItemKind::Series,
        "/shows/Night Shift",
        "Night Shift",
        Some(&library),
    );
    let mut season = item(
        ItemKind::Season,
        "/shows/Night Shift/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    season.index_number = Some(1);
    items.save(&series).await.expect("series");
    items
        .set_ancestors(series.id, &ancestors)
        .await
        .expect("ancestors");
    ancestors.insert(0, series.id);
    items.save(&season).await.expect("season");
    items
        .set_ancestors(season.id, &ancestors)
        .await
        .expect("ancestors");
    ancestors.insert(0, season.id);
    let mut episode_ids = Vec::new();
    for number in 1..=2 {
        let episode = show_episode(number, &series, &season);
        items.save(&episode).await.expect("episode");
        items
            .set_ancestors(episode.id, &ancestors)
            .await
            .expect("ancestors");
        episode_ids.push(episode.id);
    }
    [series.id, season.id, episode_ids[0], episode_ids[1]]
}

/// The dashboard (P15.13a): administrators only, linked from their
/// drawer; its home shows the server, devices, activity and paths, and
/// starts a library scan. The About page is everyone's.
#[foxden_test_database::test]
async fn dashboard_is_for_administrators(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let sign_in = || {
        send(
            &f,
            "POST",
            "/web/login",
            None,
            Some("username=erin&password=secret"),
        )
    };
    let cookie = cookies(&sign_in().await, "/web").join("; ");
    let refused = send(&f, "GET", "/web/dashboard", Some(&cookie), None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let home = page_text(&f, &cookie, "/web/").await;
    assert!(
        !home.contains("href=\"web/dashboard\""),
        "no drawer entry: {home}"
    );
    let refused = send(&f, "POST", "/web/dashboard/scan", Some(&cookie), None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let about = page_text(&f, &cookie, "/web/about").await;
    for expected in [
        "Compatible with",
        "Jellyfin 10.11.11",
        "GPL-3.0-only",
        "JPEG XL images",
    ] {
        assert!(about.contains(expected), "{expected}: {about}");
    }
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let dashboard = page_text(&f, &cookie, "/web/dashboard").await;
    for expected in [
        "href=\"web/dashboard\" aria-current=\"page\"",
        "Server name",
        "Scan All Libraries",
        "popovertarget=\"confirm-restart\"",
        "Are you sure you wish to shut the server down?",
        "<h2>Devices</h2>",
        "<h2>Paths</h2>",
        "Program Data",
        "Jellyfin 10.11.11",
    ] {
        assert!(dashboard.contains(expected), "{expected}: {dashboard}");
    }
    assert!(!dashboard.contains("Needs attention"), "no warnings yet");
    f.warnings
        .add("No usable jellyfin-ffmpeg was found.".to_owned());
    let dashboard = page_text(&f, &cookie, "/web/dashboard").await;
    assert!(
        dashboard.contains("Needs attention") && dashboard.contains("No usable jellyfin-ffmpeg"),
        "a startup problem is shown: {dashboard}"
    );
    let scanned = send(&f, "POST", "/web/dashboard/scan", Some(&cookie), None).await;
    assert_eq!(scanned.status(), StatusCode::SEE_OTHER);
    assert_eq!(location(&scanned), "/web/dashboard");
}

/// The dashboard's general and networking settings (P15.13b): shown from
/// the server's configuration, saved back with fields the form does not
/// show kept.
#[foxden_test_database::test]
async fn dashboard_settings_pages_save_the_configuration(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let general = page_text(&f, &cookie, "/web/dashboard/settings").await;
    for expected in [
        "name=\"ServerName\"",
        "name=\"UICulture\"",
        "name=\"QuickConnectAvailable\" value=\"true\" checked",
        "name=\"ParallelImageEncodingLimit\"",
    ] {
        assert!(general.contains(expected), "{expected}: {general}");
    }
    for unused in ["name=\"CachePath\"", "name=\"MetadataPath\""] {
        assert!(
            !general.contains(unused),
            "{unused}: stored, never used (ADR 0070): {general}"
        );
    }
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/settings",
        Some(&cookie),
        Some("ServerName=Den&UICulture=de&LibraryScanFanoutConcurrency=3&ParallelImageEncodingLimit=x"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/settings");
    let server = f.config.server();
    assert_eq!(server.server_name, "Den");
    assert_eq!(server.ui_culture, "de");
    assert_eq!(server.library_scan_fanout_concurrency, 3);
    assert!(!server.quick_connect_available, "unticked");
    let network = page_text(&f, &cookie, "/web/dashboard/networking").await;
    assert!(
        network.contains("name=\"LocalNetworkSubnets\""),
        "{network}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/networking",
        Some(&cookie),
        Some("InternalHttpPort=8097&LocalNetworkSubnets=10.0.0.0%2F8%2C+192.168.1.0%2F24&IsRemoteIPFilterBlacklist=true&EnableIPv4=true"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/networking");
    let network = page_text(&f, &cookie, "/web/dashboard/networking").await;
    for expected in [
        "name=\"InternalHttpPort\" value=\"8097\"",
        "value=\"10.0.0.0/8, 192.168.1.0/24\"",
        "<option value=\"true\" selected>Blacklist</option>",
    ] {
        assert!(network.contains(expected), "{expected}: {network}");
    }
    // The libraries' display (P23.8l): flags in the configuration itself.
    let display = page_text(&f, &cookie, "/web/dashboard/libraries/display").await;
    assert!(display.contains("name=\"EnableFolderView\""), "{display}");
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/libraries/display",
        Some(&cookie),
        Some("EnableFolderView=true&DisplaySpecialsWithinSeasons=true"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/libraries/display");
    let server = f.config.server();
    assert!(server.enable_folder_view && server.display_specials_within_seasons);
    assert!(!server.enable_grouping_movies_into_collections, "unticked");
    // Disc folders (P23.8q): our own setting, on by default.
    assert!(
        display.contains("name=\"disc-folders\" value=\"true\" checked"),
        "{display}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/libraries/display/scan",
        Some(&cookie),
        Some(""),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/libraries/display");
    let display = page_text(&f, &cookie, "/web/dashboard/libraries/display").await;
    assert!(
        display.contains("name=\"disc-folders\" value=\"true\">"),
        "switched off: {display}"
    );
    // Trickplay: fields of `TrickplayOptions`, the widths a number list.
    let trickplay = page_text(&f, &cookie, "/web/dashboard/playback/trickplay").await;
    assert!(
        trickplay.contains("name=\"WidthResolutions\" value=\"320\""),
        "{trickplay}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/playback/trickplay",
        Some(&cookie),
        Some("WidthResolutions=320%2C+x%2C+640&Interval=5000&TileWidth=8&TileHeight=8&JpegQuality=80"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/playback/trickplay");
    let options = f.config.server().trickplay_options.clone();
    assert_eq!(options.width_resolutions, [320, 640]);
    assert_eq!(
        (options.interval, options.tile_width, options.jpeg_quality),
        (5000, 8, 80)
    );
    assert_eq!(f.config.server().server_name, "Den", "the rest kept");
}

#[foxden_test_database::test]
async fn a_refused_settings_save_shows_the_reasons(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    // An address without a key: the API's 400, refused before any request.
    let refused = send(
        &f,
        "POST",
        "/web/dashboard/denkeeper",
        Some(&cookie),
        Some("Address=http%3A%2F%2Fdenkeeper.invalid&ApiKey="),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let page = text(refused).await;
    for expected in [
        "role=\"alert\"",
        "The Denkeeper API key is required.",
        "value=\"http://denkeeper.invalid\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
}

/// Branding (P23.8k): the dashboard page saves it, every page carries the
/// custom CSS (unable to end its style element) and the sign-in page the
/// disclaimer, markdown with any HTML shown as text.
#[foxden_test_database::test]
async fn branding_reaches_every_page(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let page = page_text(&f, &cookie, "/web/dashboard/branding").await;
    for expected in [
        "name=\"LoginDisclaimer\"",
        "name=\"CustomCss\"",
        "name=\"SplashscreenEnabled\"",
        "action=\"web/dashboard/branding/splashscreen\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/branding",
        Some(&cookie),
        Some("LoginDisclaimer=**Members+only**+%3Ci%3Ehi%3C%2Fi%3E&CustomCss=.page-title+%7B+color%3A+red+%7D+%3C%2Fstyle%3E"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/branding");
    let branding = f.config.branding();
    assert_eq!(
        branding.login_disclaimer.as_deref(),
        Some("**Members only** <i>hi</i>")
    );
    let home = page_text(&f, &cookie, "/web/dashboard").await;
    assert!(
        home.contains("data-branding=\"\">.page-title { color: red } <\\/style></style>"),
        "{home}"
    );
    let login = text(send(&f, "GET", "/web/login", None, None).await).await;
    assert!(
        login.contains(
            "<div class=\"login-disclaimer\"><p><strong>Members only</strong> &lt;i&gt;hi&lt;/i&gt;</p>"
        ),
        "{login}"
    );
}

/// The dashboard's users (P15.13c): the list, adding a user with access
/// to one library, deleting them.
#[foxden_test_database::test]
async fn dashboard_adds_and_deletes_users(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let users = page_text(&f, &cookie, "/web/dashboard/users").await;
    assert!(
        users.contains("<strong>erin</strong>") && users.contains("Administrator"),
        "{users}"
    );
    let library = f.movies.as_uuid().simple().to_string();
    let add = page_text(&f, &cookie, "/web/dashboard/users/add").await;
    assert!(
        add.contains(&format!("name=\"EnabledFolders\" value=\"{library}\"")),
        "{add}"
    );
    let added = send(
        &f,
        "POST",
        "/web/dashboard/users/add",
        Some(&cookie),
        Some(&format!("name=fred&password=pw&EnabledFolders={library}")),
    )
    .await;
    assert!(location(&added).ends_with("/profile"), "on to the profile");
    let listed = api_json(&f, &cookie, "/Users").await;
    let fred = listed
        .as_array()
        .and_then(|users| users.iter().find(|user| user["Name"] == "fred"))
        .expect("fred was created")
        .clone();
    assert_eq!(fred["Policy"]["EnableAllFolders"], false);
    assert_eq!(
        fred["Policy"]["EnabledFolders"].as_array().map(Vec::len),
        Some(1),
        "{fred}"
    );
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=fred&password=pw"),
    )
    .await;
    assert_eq!(
        signed_in.status(),
        StatusCode::SEE_OTHER,
        "fred signs in with the password"
    );
    let fred_id = fred["Id"].as_str().expect("an id").to_owned();
    let deleted = send(
        &f,
        "POST",
        &format!("/web/dashboard/users/{fred_id}/delete"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&deleted), "/web/dashboard/users");
    let users = page_text(&f, &cookie, "/web/dashboard/users").await;
    assert!(!users.contains("<strong>fred</strong>"), "{users}");
}

/// The policy fields P23.8m added: where media may be deleted, SyncPlay
/// access and access schedules (half hours, ending after they start).
#[foxden_test_database::test]
async fn dashboard_sets_deletion_sync_play_and_schedules(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let added = send(
        &f,
        "POST",
        "/web/dashboard/users/add",
        Some(&cookie),
        Some("name=fred&password=pw&EnableAllFolders=true"),
    )
    .await;
    let profile = location(&added).to_owned();
    let base = profile.trim_end_matches("/profile").to_owned();
    let page = page_text(&f, &cookie, &profile).await;
    for expected in [
        "name=\"SyncPlayAccess\"",
        "name=\"EnableContentDeletion\"",
        "name=\"EnableContentDeletionFromFolders\"",
        "/image\" enctype=\"multipart/form-data\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let library = f.movies.as_uuid().simple().to_string();
    send(
        &f,
        "POST",
        &profile,
        Some(&cookie),
        Some(&format!(
            "Name=fred&SyncPlayAccess=JoinGroups&EnableContentDeletionFromFolders={library}"
        )),
    )
    .await;
    let fred = find_user(&f, &cookie, "fred").await;
    assert_eq!(fred["Policy"]["SyncPlayAccess"], "JoinGroups");
    assert_eq!(fred["Policy"]["EnableContentDeletion"], false);
    assert_eq!(
        fred["Policy"]["EnableContentDeletionFromFolders"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "{fred}"
    );
    let schedule = format!("{base}/parental/schedule");
    let added = send(
        &f,
        "POST",
        &schedule,
        Some(&cookie),
        Some("day=Weekday&start=8.5&end=20"),
    )
    .await;
    assert_eq!(location(&added), format!("{base}/parental?saved=settings"));
    let backwards = send(
        &f,
        "POST",
        &schedule,
        Some(&cookie),
        Some("day=Sunday&start=20&end=8"),
    )
    .await;
    assert_eq!(
        location(&backwards),
        format!("{base}/parental?saved=schedule-error")
    );
    let fred = find_user(&f, &cookie, "fred").await;
    let schedules = &fred["Policy"]["AccessSchedules"];
    assert_eq!(schedules.as_array().map(Vec::len), Some(1), "{fred}");
    assert_eq!(schedules[0]["DayOfWeek"], "Weekday");
    assert_eq!(schedules[0]["StartHour"], 8.5);
    let parental = page_text(&f, &cookie, &format!("{base}/parental")).await;
    assert!(parental.contains("Weekdays: 08:30 – 20:00"), "{parental}");
    send(
        &f,
        "POST",
        &format!("{schedule}/remove"),
        Some(&cookie),
        Some("index=0"),
    )
    .await;
    let fred = find_user(&f, &cookie, "fred").await;
    assert_eq!(fred["Policy"]["AccessSchedules"], serde_json::json!([]));
}

/// One user's dashboard pages (P15.13d): profile, access, parental
/// control and password, each saved into the user's policy or password.
#[foxden_test_database::test]
async fn dashboard_edits_a_user(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let added = send(
        &f,
        "POST",
        "/web/dashboard/users/add",
        Some(&cookie),
        Some("name=fred&password=pw&EnableAllFolders=true"),
    )
    .await;
    let profile = location(&added).to_owned();
    assert!(
        profile.ends_with("/profile"),
        "the new user's profile: {profile}"
    );
    let base = profile.trim_end_matches("/profile").to_owned();
    let page = page_text(&f, &cookie, &profile).await;
    for expected in [
        "name=\"Name\" value=\"fred\"",
        "name=\"EnableMediaPlayback\" value=\"true\" checked",
        "aria-current=\"page\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let saved = send(
        &f,
        "POST",
        &profile,
        Some(&cookie),
        Some("Name=freddy&EnableRemoteAccess=true&RemoteClientBitrateLimit=4&MaxActiveSessions=2"),
    )
    .await;
    assert_eq!(location(&saved), format!("{profile}?saved=settings"));
    let fred = find_user(&f, &cookie, "freddy").await;
    assert_eq!(fred["Policy"]["EnableMediaPlayback"], false, "unticked");
    assert_eq!(fred["Policy"]["RemoteClientBitrateLimit"], 4_000_000);
    assert_eq!(fred["Policy"]["MaxActiveSessions"], 2);
    let access = page_text(&f, &cookie, &format!("{base}/access")).await;
    assert!(
        access.contains("name=\"EnableAllFolders\" value=\"true\" checked"),
        "{access}"
    );
    let library = f.movies.as_uuid().simple().to_string();
    send(
        &f,
        "POST",
        &format!("{base}/access"),
        Some(&cookie),
        Some(&format!("EnabledFolders={library}&EnableAllDevices=true")),
    )
    .await;
    let fred = find_user(&f, &cookie, "freddy").await;
    assert_eq!(fred["Policy"]["EnableAllFolders"], false);
    assert_eq!(
        fred["Policy"]["EnabledFolders"].as_array().map(Vec::len),
        Some(1),
        "{fred}"
    );
    let parental = page_text(&f, &cookie, &format!("{base}/parental")).await;
    assert!(
        parental.contains("name=\"MaxParentalRating\""),
        "{parental}"
    );
    send(
        &f,
        "POST",
        &format!("{base}/parental"),
        Some(&cookie),
        Some("BlockUnratedItems=Movie&BlockedTags=gore%2C+horror"),
    )
    .await;
    let fred = find_user(&f, &cookie, "freddy").await;
    assert_eq!(
        fred["Policy"]["BlockUnratedItems"],
        serde_json::json!(["Movie"])
    );
    assert_eq!(
        fred["Policy"]["BlockedTags"],
        serde_json::json!(["gore", "horror"])
    );
    let password = format!("{base}/password");
    let mismatch = send(
        &f,
        "POST",
        &password,
        Some(&cookie),
        Some("new=a&confirm=b"),
    )
    .await;
    assert_eq!(location(&mismatch), format!("{password}?saved=mismatch"));
    let mismatch_page = page_text(&f, &cookie, &format!("{password}?saved=mismatch")).await;
    assert!(mismatch_page.contains("must match"), "{mismatch_page}");
    send(
        &f,
        "POST",
        &password,
        Some(&cookie),
        Some("new=n3w&confirm=n3w"),
    )
    .await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=freddy&password=n3w"),
    )
    .await;
    assert_eq!(
        signed_in.status(),
        StatusCode::SEE_OTHER,
        "the new password works"
    );
}

/// The user named `name`, as the API lists them.
async fn find_user(f: &Fixture, cookie: &str, name: &str) -> serde_json::Value {
    let users = api_json(f, cookie, "/Users").await;
    users
        .as_array()
        .and_then(|users| users.iter().find(|user| user["Name"] == name))
        .cloned()
        .unwrap_or_else(|| panic!("{name} is listed: {users}"))
}

/// The dashboard's libraries (P15.13e): add one with a folder from the
/// folder browser, manage its folders and options, rename and remove it;
/// the default metadata language and country.
#[foxden_test_database::test]
async fn dashboard_manages_libraries(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let media = f._dirs.path().join("media");
    for folder in ["kids", "more"] {
        std::fs::create_dir_all(media.join(folder)).expect("folder");
    }
    let encode = |text: &str| {
        text.replace('%', "%25")
            .replace('/', "%2F")
            .replace(' ', "+")
            .replace('&', "%26")
    };
    let media_text = media.to_string_lossy().into_owned();
    let browse = page_text(
        &f,
        &cookie,
        &format!(
            "/web/dashboard/libraries/add?name=Kids&type=movies&path={}",
            encode(&media_text)
        ),
    )
    .await;
    // Folders submit the form, keeping what was typed into it.
    for expected in [
        ">kids</button>",
        ">more</button>",
        "form=\"library-add\" name=\"browse\"",
        "<option value=\"movies\" selected>",
    ] {
        assert!(browse.contains(expected), "{expected}: {browse}");
    }
    let kids = media.join("kids").to_string_lossy().into_owned();
    let into_kids = page_text(
        &f,
        &cookie,
        &format!(
            "/web/dashboard/libraries/add?type=movies&name=Kids&path={}&browse={}",
            encode(&media_text),
            encode(&kids)
        ),
    )
    .await;
    assert!(
        into_kids.contains(&format!("name=\"path\" value=\"{kids}\"")),
        "browsed into kids: {into_kids}"
    );
    assert!(
        into_kids.contains("name=\"name\" value=\"Kids\""),
        "the name stays"
    );
    let added = send(
        &f,
        "POST",
        "/web/dashboard/libraries/add",
        Some(&cookie),
        Some(&format!("type=movies&name=Kids&path={}", encode(&kids))),
    )
    .await;
    assert_eq!(location(&added), "/web/dashboard/libraries");
    let list = page_text(&f, &cookie, "/web/dashboard/libraries").await;
    assert!(
        list.contains("<strong>Kids</strong>") && list.contains(&kids),
        "{list}"
    );
    let manage = "/web/dashboard/libraries/manage?name=Kids";
    let more = media.join("more").to_string_lossy().into_owned();
    let folder_added = send(
        &f,
        "POST",
        "/web/dashboard/libraries/folder/add?name=Kids",
        Some(&cookie),
        Some(&format!("path={}", encode(&more))),
    )
    .await;
    assert_eq!(location(&folder_added), manage);
    let page = page_text(&f, &cookie, manage).await;
    assert!(page.contains(&format!("<code>{more}</code>")), "{page}");
    send(
        &f,
        "POST",
        &format!(
            "/web/dashboard/libraries/folder/remove?name=Kids&path={}",
            encode(&more)
        ),
        Some(&cookie),
        None,
    )
    .await;
    let page = page_text(&f, &cookie, manage).await;
    assert!(!page.contains(&format!("<code>{more}</code>")), "{page}");
    send(
        &f,
        "POST",
        "/web/dashboard/libraries/options?name=Kids",
        Some(&cookie),
        Some("EnableRealtimeMonitor=true&PreferredMetadataLanguage=de&MetadataCountryCode="),
    )
    .await;
    let folders = api_json(&f, &cookie, "/Library/VirtualFolders").await;
    let kids_library = folders
        .as_array()
        .and_then(|folders| folders.iter().find(|folder| folder["Name"] == "Kids"))
        .expect("listed")
        .clone();
    assert_eq!(
        kids_library["LibraryOptions"]["EnableRealtimeMonitor"],
        true
    );
    assert_eq!(
        kids_library["LibraryOptions"]["PreferredMetadataLanguage"],
        "de"
    );
    send(
        &f,
        "POST",
        "/web/dashboard/libraries/rename?name=Kids",
        Some(&cookie),
        Some("new-name=Family"),
    )
    .await;
    let list = page_text(&f, &cookie, "/web/dashboard/libraries").await;
    assert!(
        list.contains("<strong>Family</strong>") && !list.contains("<strong>Kids</strong>"),
        "{list}"
    );
    send(
        &f,
        "POST",
        "/web/dashboard/libraries/remove?name=Family",
        Some(&cookie),
        None,
    )
    .await;
    let list = page_text(&f, &cookie, "/web/dashboard/libraries").await;
    assert!(!list.contains("<strong>Family</strong>"), "{list}");
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/libraries/metadata",
        Some(&cookie),
        Some("PreferredMetadataLanguage=fr&MetadataCountryCode=FR"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/libraries/metadata");
    let server = f.config.server();
    assert_eq!(server.preferred_metadata_language, "fr");
    assert_eq!(server.metadata_country_code, "FR");
}

/// The startup wizard (P15.13f): the sign-in page leads there until the
/// server is set up; each step stores its answers; finishing leads to the
/// sign-in page, where the first user signs in.
#[foxden_test_database::test]
async fn startup_wizard_sets_the_server_up(pool: PgPool) {
    let f = fixture(pool).await;
    let mut server = (*f.config.server()).clone();
    server.is_startup_wizard_completed = false;
    f.config.save_server(server).expect("save");
    let login = send(&f, "GET", "/web/login", None, None).await;
    assert_eq!(location(&login), "/web/wizard/start");
    let start = text(send(&f, "GET", "/web/wizard/start", None, None).await).await;
    assert!(
        start.contains("name=\"server-name\"") && start.contains("name=\"language\""),
        "{start}"
    );
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/start",
                None,
                Some("server-name=Den&language=de")
            )
            .await
        ),
        "/web/wizard/user"
    );
    assert_eq!(f.config.server().server_name, "Den");
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/user",
                None,
                Some("name=admin&password=pw&confirm=nope")
            )
            .await
        ),
        "/web/wizard/user",
        "a mismatch stays"
    );
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/user",
                None,
                Some("name=admin&password=pw&confirm=pw")
            )
            .await
        ),
        "/web/wizard/library"
    );
    let media = f._dirs.path().join("wizard-media");
    std::fs::create_dir_all(&media).expect("folder");
    let path = media.to_string_lossy().replace('/', "%2F");
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/library",
                None,
                Some(&format!("type=movies&name=Films&path={path}"))
            )
            .await
        ),
        "/web/wizard/library"
    );
    let library = text(send(&f, "GET", "/web/wizard/library", None, None).await).await;
    assert!(library.contains("<strong>Films</strong>"), "{library}");
    assert!(
        library.contains("form=\"library-add\" formmethod=\"post\" name=\"next\""),
        "Next posts the form: {library}"
    );
    // Next with a library filled in adds it and goes on.
    let shows = f._dirs.path().join("wizard-shows");
    std::fs::create_dir_all(&shows).expect("folder");
    let shows_path = shows.to_string_lossy().replace('/', "%2F");
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/library",
                None,
                Some(&format!("type=tvshows&name=&path={shows_path}&next=1"))
            )
            .await
        ),
        "/web/wizard/settings"
    );
    let listed = text(send(&f, "GET", "/web/wizard/library", None, None).await).await;
    assert!(
        listed.contains("<strong>wizard-shows</strong>"),
        "added under its folder's name: {listed}"
    );
    assert_eq!(
        location(
            &send(
                &f,
                "POST",
                "/web/wizard/settings",
                None,
                Some("language=fr&country=FR")
            )
            .await
        ),
        "/web/wizard/remote"
    );
    assert_eq!(f.config.server().preferred_metadata_language, "fr");
    assert_eq!(
        location(&send(&f, "POST", "/web/wizard/remote", None, Some("remote=true")).await),
        "/web/wizard/finish"
    );
    assert_eq!(
        location(&send(&f, "POST", "/web/wizard/finish", None, Some("")).await),
        "/web/login"
    );
    assert!(f.config.server().is_startup_wizard_completed);
    let again = send(&f, "GET", "/web/wizard/start", None, None).await;
    assert_eq!(location(&again), "/web/", "finished: home");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=admin&password=pw"),
    )
    .await;
    assert_eq!(
        signed_in.status(),
        StatusCode::SEE_OTHER,
        "the first user signs in"
    );
}

/// The dashboard's playback settings (P15.13g): resume, streaming and
/// transcoding saved into the server's and the encoding configuration.
#[foxden_test_database::test]
async fn dashboard_playback_settings(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let resume = page_text(&f, &cookie, "/web/dashboard/playback/resume").await;
    assert!(
        resume.contains("name=\"MinResumePct\" value=\"5\""),
        "{resume}"
    );
    send(
        &f,
        "POST",
        "/web/dashboard/playback/resume",
        Some(&cookie),
        Some("MinResumePct=10&MaxResumePct=85"),
    )
    .await;
    send(
        &f,
        "POST",
        "/web/dashboard/playback/streaming",
        Some(&cookie),
        Some("RemoteClientBitrateLimit=12.5"),
    )
    .await;
    let server = f.config.server();
    assert_eq!((server.min_resume_pct, server.max_resume_pct), (10, 85));
    assert_eq!(server.remote_client_bitrate_limit, 12_500_000);
    let limits = page_text(&f, &cookie, "/web/dashboard/playback/streamlimits").await;
    assert!(
        limits.contains("name=\"MaxStreamsPerUser\" value=\"5\""),
        "the default: {limits}"
    );
    send(
        &f,
        "POST",
        "/web/dashboard/playback/streamlimits",
        Some(&cookie),
        Some("MaxStreamsPerUser=2"),
    )
    .await;
    let limits = api_json(&f, &cookie, "/foxden/Streaming/Settings").await;
    assert_eq!(limits["MaxStreamsPerUser"], 2, "{limits}");
    let storage = page_text(&f, &cookie, "/web/dashboard/playback/storage").await;
    assert!(
        storage.contains("name=\"TrickplayPath\" value=\"\""),
        "the default, empty: {storage}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/playback/storage",
        Some(&cookie),
        Some("TrickplayPath=%2Fsrv%2Ftrickplay"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/playback/storage");
    let storage = api_json(&f, &cookie, "/foxden/System/Storage").await;
    assert_eq!(storage["TrickplayPath"], "/srv/trickplay", "{storage}");
    let transcoding = page_text(&f, &cookie, "/web/dashboard/playback/transcoding").await;
    for expected in [
        "name=\"EncoderPreset\"",
        "name=\"DownMixAudioBoost\"",
        "name=\"TonemappingAlgorithm\"",
        "name=\"EnableFallbackFont\"",
    ] {
        assert!(transcoding.contains(expected), "{expected}: {transcoding}");
    }
    assert!(
        !transcoding.contains("name=\"EnableTonemapping\""),
        "the hardware tone mapping switch no encoder reads is left out: {transcoding}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/dashboard/playback/transcoding",
        Some(&cookie),
        Some("EncoderPreset=fast&DownMixAudioBoost=1.5&H264Crf=21&DownMixStereoAlgorithm=Rfc7845&TonemappingAlgorithm=hable"),
    )
    .await;
    assert_eq!(location(&saved), "/web/dashboard/playback/transcoding");
    let encoding = api_json(&f, &cookie, "/System/Configuration/encoding").await;
    assert_eq!(encoding["EncoderPreset"], "fast");
    assert_eq!(encoding["DownMixAudioBoost"], 1.5);
    assert_eq!(encoding["H264Crf"], 21);
    assert_eq!(encoding["DownMixStereoAlgorithm"], "Rfc7845");
    assert_eq!(encoding["TonemappingAlgorithm"], "hable");
    assert_eq!(encoding["EnableThrottling"], false, "unticked");
    let missing = send(
        &f,
        "GET",
        "/web/dashboard/playback/nothing",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

/// The dashboard's scheduled tasks and activity log (P15.13h): the list,
/// a task's triggers added and removed, a run started; the log's views.
#[foxden_test_database::test]
async fn dashboard_tasks_and_activity(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let list = page_text(&f, &cookie, "/web/dashboard/tasks").await;
    assert!(list.contains("Scan Media Library"), "{list}");
    let tasks = api_json(&f, &cookie, "/ScheduledTasks").await;
    let scan = tasks
        .as_array()
        .and_then(|tasks| tasks.iter().find(|task| task["Key"] == "RefreshLibrary"))
        .expect("the scan task")
        .clone();
    let id = scan["Id"].as_str().expect("an id").to_owned();
    let before = scan["Triggers"].as_array().map_or(0, Vec::len);
    let page = page_text(&f, &cookie, &format!("/web/dashboard/tasks/{id}")).await;
    assert!(
        page.contains("Task Triggers") && page.contains("name=\"interval\""),
        "{page}"
    );
    let added = send(
        &f,
        "POST",
        &format!("/web/dashboard/tasks/{id}/triggers"),
        Some(&cookie),
        Some("type=DailyTrigger&day=Monday&time=126000000000&interval=9000000000&limit="),
    )
    .await;
    assert_eq!(location(&added), format!("/web/dashboard/tasks/{id}"));
    let page = page_text(&f, &cookie, &format!("/web/dashboard/tasks/{id}")).await;
    assert!(page.contains("Daily at 03:30"), "{page}");
    let task = api_json(&f, &cookie, &format!("/ScheduledTasks/{id}")).await;
    assert_eq!(task["Triggers"].as_array().map(Vec::len), Some(before + 1));
    send(
        &f,
        "POST",
        &format!("/web/dashboard/tasks/{id}/triggers?remove={before}"),
        Some(&cookie),
        None,
    )
    .await;
    let task = api_json(&f, &cookie, &format!("/ScheduledTasks/{id}")).await;
    assert_eq!(task["Triggers"].as_array().map(Vec::len), Some(before));
    let started = send(
        &f,
        "POST",
        &format!("/web/dashboard/tasks/{id}/start"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&started), "/web/dashboard/tasks");
    let activity = page_text(&f, &cookie, "/web/dashboard/activity").await;
    assert!(
        activity.contains("successfully authenticated"),
        "{activity}"
    );
    let system = page_text(&f, &cookie, "/web/dashboard/activity?view=system").await;
    assert!(
        !system.contains("successfully authenticated"),
        "users' entries are not the system's: {system}"
    );
}

/// The dashboard's logs, devices and API keys (P15.13i).
#[foxden_test_database::test]
async fn dashboard_logs_devices_and_keys(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let logs = page_text(&f, &cookie, "/web/dashboard/logs").await;
    assert!(logs.contains("name=\"SlowResponseThresholdMs\""), "{logs}");
    send(
        &f,
        "POST",
        "/web/dashboard/logs",
        Some(&cookie),
        Some("EnableSlowResponseWarning=true&SlowResponseThresholdMs=750"),
    )
    .await;
    assert_eq!(f.config.server().slow_response_threshold_ms, 750);
    let devices = page_text(&f, &cookie, "/web/dashboard/devices").await;
    let device = api_json(&f, &cookie, "/Devices").await["Items"][0].clone();
    let id = device["Id"]
        .as_str()
        .expect("the browser's device")
        .to_owned();
    assert!(devices.contains("Delete All"), "{devices}");
    let renamed = send(
        &f,
        "POST",
        &format!("/web/dashboard/devices/rename?id={id}"),
        Some(&cookie),
        Some("name=Den+laptop"),
    )
    .await;
    assert_eq!(location(&renamed), "/web/dashboard/devices");
    let devices = page_text(&f, &cookie, "/web/dashboard/devices").await;
    assert!(devices.contains("<strong>Den laptop</strong>"), "{devices}");
    send(
        &f,
        "POST",
        "/web/dashboard/devices/delete-all",
        Some(&cookie),
        None,
    )
    .await;
    let devices = page_text(&f, &cookie, "/web/dashboard/devices").await;
    assert!(
        devices.contains("Den laptop"),
        "this browser stays: {devices}"
    );
    send(
        &f,
        "POST",
        "/web/dashboard/keys",
        Some(&cookie),
        Some("app=Tester"),
    )
    .await;
    let keys = api_json(&f, &cookie, "/Auth/Keys").await;
    let token = keys["Items"]
        .as_array()
        .and_then(|keys| keys.iter().find(|key| key["AppName"] == "Tester"))
        .and_then(|key| key["AccessToken"].as_str())
        .expect("the new key")
        .to_owned();
    let shown = send(&f, "GET", "/web/dashboard/keys", Some(&cookie), None).await;
    assert_eq!(
        shown.headers()[header::CACHE_CONTROL],
        "private, no-store",
        "keys are kept in no cache, the service worker's neither"
    );
    let page = text(shown).await;
    assert!(page.contains(&format!("<code>{token}</code>")), "{page}");
    let home = send(&f, "GET", "/web/", Some(&cookie), None).await;
    assert_eq!(
        home.headers()[header::CACHE_CONTROL],
        "private, no-cache",
        "other pages may be kept"
    );
    let revoked = send(
        &f,
        "POST",
        &format!("/web/dashboard/keys/{token}/revoke"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&revoked), "/web/dashboard/keys");
    assert!(
        !page_text(&f, &cookie, "/web/dashboard/keys")
            .await
            .contains(&token),
        "revoked"
    );
}

/// The dashboard's backups (P15.13j): one created with metadata, listed
/// with its contents and a confirming Restore; an unknown archive is not
/// restored.
#[foxden_test_database::test]
async fn dashboard_backups(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let created = send(
        &f,
        "POST",
        "/web/dashboard/backups",
        Some(&cookie),
        Some("metadata=true"),
    )
    .await;
    assert_eq!(location(&created), "/web/dashboard/backups");
    let page = page_text(&f, &cookie, "/web/dashboard/backups").await;
    for expected in [
        "Database, Metadata",
        "popovertarget=\"restore-0\"",
        "WARNING: You are about to restore",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
    let missing = send(
        &f,
        "POST",
        "/web/dashboard/backups/restore",
        Some(&cookie),
        Some("path=jellyfin-backup-none.zip"),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

/// The API's JSON answer to `path`, as the signed-in browser's user
/// (the token from its cookies).
pub(crate) async fn api_json(f: &Fixture, cookie: &str, path: &str) -> serde_json::Value {
    let token = cookie
        .split("; ")
        .find_map(|part| part.strip_prefix("foxden_token="))
        .expect("signed in");
    let request = Request::get(path)
        .header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        )
        .body(Body::empty())
        .expect("request");
    let answer = f.app.clone().oneshot(request).await.expect("infallible");
    serde_json::from_str(&text(answer).await).expect("JSON")
}

/// Spoiler protection (P15.12f, ADR 0039): set on the display page,
/// unstarted episodes' descriptions fold away on the season and episode
/// pages; a played episode's stays open.
#[foxden_test_database::test]
async fn spoiler_protection_folds_unwatched_descriptions(pool: PgPool) {
    let f = fixture(pool).await;
    let [_, season, first, second] = save_show(&f).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let page = |id: ItemId| format!("/web/item/{}", id.as_uuid().simple());
    let folded = |number: i32| {
        format!(
            "<details class=\"spoiler\"><summary>Show description</summary><p class=\"episode-overview\">Night {number} goes wrong.</p>"
        )
    };
    let season_page = page_text(&f, &cookie, &page(season)).await;
    assert!(
        !season_page.contains("class=\"spoiler\""),
        "off by default: {season_page}"
    );
    let saved = send(
        &f,
        "POST",
        "/web/settings/display",
        Some(&cookie),
        Some("spoilers=true"),
    )
    .await;
    assert_eq!(location(&saved), "/web/settings/display");
    let display = page_text(&f, &cookie, "/web/settings/display").await;
    assert!(
        display.contains("name=\"spoilers\" value=\"true\" checked"),
        "{display}"
    );
    let season_page = page_text(&f, &cookie, &page(season)).await;
    for number in [1, 2] {
        assert!(
            season_page.contains(&folded(number)),
            "episode {number}: {season_page}"
        );
    }
    let played = format!("{}/played", page(first));
    send(&f, "POST", &played, Some(&cookie), Some("value=true")).await;
    let season_page = page_text(&f, &cookie, &page(season)).await;
    assert!(
        !season_page.contains(&folded(1)) && season_page.contains("Night 1 goes wrong."),
        "a played episode's description stays open: {season_page}"
    );
    assert!(season_page.contains(&folded(2)), "{season_page}");
    let episode_page = page_text(&f, &cookie, &page(second)).await;
    assert!(
        episode_page.contains(
            "<details class=\"spoiler\"><summary>Show description</summary><div class=\"overview\">"
        ),
        "{episode_page}"
    );
    send(&f, "POST", "/web/settings/display", Some(&cookie), Some("")).await;
    let season_page = page_text(&f, &cookie, &page(season)).await;
    assert!(
        !season_page.contains("class=\"spoiler\""),
        "off again: {season_page}"
    );
}

/// Series, season and episode pages: seasons with their years, the
/// episodes' crew, the episode list with played toggles that return to
/// the season, links between them.
#[foxden_test_database::test]
async fn tv_pages(pool: PgPool) {
    let f = fixture(pool).await;
    let [series, season, first, episode] = save_show(&f).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let page = |id: ItemId| format!("/web/item/{}", id.as_uuid().simple());
    let series_page = send(&f, "GET", &page(series), Some(&cookie), None).await;
    assert_eq!(
        series_page.status(),
        StatusCode::OK,
        "series have pages now"
    );
    let series_page = text(series_page).await;
    for expected in [
        ">Seasons</h2>",
        "2019–2020",
        "<dt>Director</dt>",
        ">Ada Lind</a>",
        "<dt>Writer</dt>",
        &format!("href=\"web/item/{}\"", season.as_uuid().simple()),
    ] {
        assert!(series_page.contains(expected), "{expected}: {series_page}");
    }

    let season_page = page_text(&f, &cookie, &page(season)).await;
    for expected in [
        ">Episodes</h2>",
        "1. Shift 1",
        "2. Shift 2",
        "Night 2 goes wrong.",
        ">Night Shift</span></a>",
        &format!("name=\"next\" value=\"{}\"", page(season)),
    ] {
        assert!(season_page.contains(expected), "{expected}: {season_page}");
    }
    let marked = send(
        &f,
        "POST",
        &format!("{}/played", page(episode)),
        Some(&cookie),
        Some(&format!("value=true&next={}", page(season))),
    )
    .await;
    assert_eq!(location(&marked), page(season), "back to the season");
    let season_page = page_text(&f, &cookie, &page(season)).await;
    assert!(season_page.contains("title=\"Played\""), "{season_page}");

    let episode_page = page_text(&f, &cookie, &page(episode)).await;
    for expected in [
        "<h1>2. Shift 2</h1>",
        ">Season 1</a>",
        "More from Season 1",
        "S1:E1 - Shift 1",
        "<video",
    ] {
        assert!(
            episode_page.contains(expected),
            "{expected}: {episode_page}"
        );
    }
    // The first episode's player offers the second as "Up next" (its
    // props are JSON in an attribute).
    let first_page = page_text(&f, &cookie, &page(first)).await;
    let next = format!(
        "&quot;next&quot;:{{&quot;href&quot;:&quot;web/item/{}&quot;,\
         &quot;title&quot;:&quot;2. Shift 2&quot;",
        episode.as_uuid().simple()
    );
    assert!(first_page.contains(&next), "{next}: {first_page}");
    assert!(
        episode_page.contains("&quot;next&quot;:null"),
        "the last has none"
    );
    assert!(
        first_page.contains("&quot;missing&quot;:null"),
        "nothing missing: {first_page}"
    );
    // With the second renumbered 4, the card warns (P23.8o).
    sqlx::query("UPDATE items SET index_number = 4 WHERE id = $1")
        .bind(episode.as_uuid())
        .execute(f.database.pool())
        .await
        .expect("renumbered");
    let first_page = page_text(&f, &cookie, &page(first)).await;
    let warning = "&quot;missing&quot;:&quot;Not in the library: S1:E2-3&quot;";
    assert!(first_page.contains(warning), "{warning}: {first_page}");
}

/// An album "Night Cartography" by Lumen Drift on two discs, its second
/// disc's track featuring a guest, below `movies`; returns the album.
pub(crate) async fn save_album(f: &Fixture) -> ItemId {
    let items = f.database.items();
    let library = items.get(f.movies).await.expect("query").expect("library");
    let mut ancestors = vec![f.movies];
    ancestors.extend(items.ancestors(f.movies).await.expect("ancestors"));
    let mut album = item(
        ItemKind::MusicAlbum,
        "/music/Lumen Drift/Night Cartography",
        "Night Cartography",
        Some(&library),
    );
    album.values.album_artists = vec!["Lumen Drift".to_owned()];
    album.values.artists = vec!["Lumen Drift".to_owned()];
    items.save(&album).await.expect("album");
    items
        .set_ancestors(album.id, &ancestors)
        .await
        .expect("ancestors");
    ancestors.insert(0, album.id);
    for (disc, title, artist) in [
        (1, "Polaris", "Lumen Drift"),
        (2, "Small Hours", "Orla Venn"),
    ] {
        let path = format!("/music/Lumen Drift/Night Cartography/{disc}-01 {title}.flac");
        let mut track = item(ItemKind::Audio, &path, title, Some(&album));
        track.is_folder = false;
        track.media_type = Some(MediaType::Audio);
        track.parent_index_number = Some(disc);
        track.index_number = Some(1);
        track.run_time_ticks = Some(2_450_000_000);
        track.values.album_artists = vec!["Lumen Drift".to_owned()];
        track.values.artists = vec![artist.to_owned()];
        items.save(&track).await.expect("track");
        items
            .set_ancestors(track.id, &ancestors)
            .await
            .expect("ancestors");
    }
    album.id
}

/// An album page lists its tracks by disc with their lengths, and the
/// album opens as a page of its own (artist names need by-name artist
/// items, which this fixture has none of).
#[foxden_test_database::test]
async fn album_pages(pool: PgPool) {
    let f = fixture(pool).await;
    let album = save_album(&f).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let path = format!("/web/item/{}", album.as_uuid().simple());
    let response = send(&f, "GET", &path, Some(&cookie), None).await;
    assert_eq!(response.status(), StatusCode::OK, "albums have pages");
    let page = text(response).await;
    for expected in [
        ">Tracks</h2>",
        ">Disc 1</h3>",
        ">Disc 2</h3>",
        ">Polaris</a>",
        "4:05",
        "2 songs",
        // The music player (ADR 0035): in the shell, fed by the buttons.
        "<div id=\"music-bar\"><leptos-island",
        // The queue's tracks into a playlist (P23.5e3), hidden while the
        // queue is empty, as it is until the island reads it.
        "href=\"web/add/playlist?\"",
        "data-music-play=\"[{&quot;id&quot;:",
        "&quot;name&quot;:&quot;Polaris&quot;",
        "data-music-queue=\"[{",
        "data-music-index=\"1\"",
        // The queue menus (P15.10b): the album's (in its "⋯" menu,
        // P23.5f) and each row's.
        "popovertarget=\"item-more-menu\"",
        "popovertarget=\"track-menu-1\"",
        "data-music-mode=\"next\"",
        "data-music-mode=\"add\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
}

/// The home page's Latest rows show an episode alone in the newest items
/// as its series; music cards (here search's) are square unless the user
/// turns that off.
#[foxden_test_database::test]
async fn home_latest_rows_show_series_and_square_music(pool: PgPool) {
    let f = fixture(pool).await;
    let [series, _, _, second] = save_show(&f).await;
    let items = f.database.items();
    items.delete(second).await.expect("deleted");
    let album = save_album(&f).await;
    let mut cover = items.get(album).await.expect("query").expect("album");
    let mut picture = ItemImage::new(ImageType::Primary, "/music/cover.jpg".to_owned(), None);
    picture.width = 400;
    picture.height = 600;
    cover.images.push(picture);
    items.save(&cover).await.expect("album");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let card = |id: ItemId| format!("data-id=\"{}\"", id.as_uuid().simple());
    let album_card = |home: &str| {
        let start = home.find(&card(album)).expect("the album's card");
        home[start..]
            .split("</a>")
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let home = page_text(&f, &cookie, "/web/").await;
    assert!(home.contains(&card(series)), "the series: {home}");
    assert!(!home.contains("Shift 1"), "not the episode: {home}");
    let search = "/web/search?q=night%20cart";
    let square = album_card(&page_text(&f, &cookie, search).await);
    assert!(square.contains("--aspect:1.0000"), "{square}");
    let display = page_text(&f, &cookie, "/web/settings/display").await;
    assert!(
        display.contains("name=\"squaremusic\" value=\"true\" checked"),
        "on by default: {display}"
    );
    send(&f, "POST", "/web/settings/display", Some(&cookie), Some("")).await;
    let tall = album_card(&page_text(&f, &cookie, search).await);
    assert!(
        tall.contains("--aspect:0.6667"),
        "the cover's shape: {tall}"
    );
}

/// A person's page: their life and the movies they are credited on.
#[foxden_test_database::test]
async fn person_pages(pool: PgPool) {
    let f = fixture(pool).await;
    let director = credit("Michael Mann", PersonKind::Director, None);
    let mut person = Item::new(director.id, ItemKind::Person, "Michael Mann");
    person.names.sort_name = "michael mann".to_owned();
    person.production_locations = vec!["Chicago".to_owned()];
    f.database.items().save(&person).await.expect("person");
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let page = page_text(
        &f,
        &cookie,
        &format!("/web/item/{}", director.id.as_uuid().simple()),
    )
    .await;
    for expected in [
        "<h1>Michael Mann</h1>",
        "Birth place: Chicago",
        ">Movies</h2>",
        ">Heat</span>",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }
}

#[foxden_test_database::test]
async fn dashboard_webhooks(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let page = "/web/dashboard/webhooks";
    let user = sign_in_erin(&f).await;
    let refused = send(&f, "GET", page, Some(&user), None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "for administrators"
    );
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let cookie = sign_in_erin(&f).await;
    let shown = page_text(&f, &cookie, page).await;
    assert!(
        shown.contains(r#"value="UserCreated""#),
        "a box per type: {shown}"
    );

    let short = "name=Chat&url=http%3A%2F%2F127.0.0.1%3A9%2Fin&secret=short&type=UserCreated";
    let answer = send(&f, "POST", page, Some(&cookie), Some(short)).await;
    assert_eq!(answer.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let kept = text(answer).await;
    assert!(kept.contains("The server refused these settings"), "{kept}");
    assert!(
        kept.contains(r#"value="short""#),
        "the form keeps what was typed: {kept}"
    );
    assert_eq!(
        api_json(&f, &cookie, "/foxden/Webhooks").await,
        serde_json::json!([])
    );

    // Port 9 (discard) is closed: the test delivery fails at once.
    let form = "name=%3Cb%3EChat&url=http%3A%2F%2F127.0.0.1%3A9%2Fin&secret=&type=UserCreated&type=UserDeleted";
    let answer = send(&f, "POST", page, Some(&cookie), Some(form)).await;
    assert_eq!(
        answer.headers()[header::CACHE_CONTROL],
        "private, no-store",
        "it holds the secret"
    );
    let created = text(answer).await;
    assert!(
        created.contains("The secret of &lt;b&gt;Chat, shown only now:"),
        "{created}"
    );
    let webhooks = api_json(&f, &cookie, "/foxden/Webhooks").await;
    let id = webhooks[0]["Id"]
        .as_str()
        .expect("the new webhook")
        .to_owned();
    assert_eq!(
        webhooks[0]["EventTypes"],
        serde_json::json!(["UserCreated", "UserDeleted"])
    );
    let shown = page_text(&f, &cookie, page).await;
    assert!(shown.contains("UserCreated, UserDeleted"), "{shown}");
    assert!(
        !shown.contains("shown only now"),
        "the secret is shown once"
    );
    assert!(!shown.contains("<b>Chat"), "names are escaped: {shown}");

    let base = format!("{page}/{id}");
    let disabled = send(&f, "POST", &format!("{base}/disable"), Some(&cookie), None).await;
    assert_eq!(location(&disabled), page);
    let shown = page_text(&f, &cookie, page).await;
    let enable = format!(r#"action="web/dashboard/webhooks/{id}/enable""#);
    assert!(shown.contains(&enable), "{shown}");
    assert_eq!(
        api_json(&f, &cookie, "/foxden/Webhooks").await[0]["EventTypes"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "kept"
    );
    let test = format!("test={id}");
    let tested = text(send(&f, "POST", page, Some(&cookie), Some(&test)).await).await;
    assert!(
        tested.contains("<strong>&lt;b&gt;Chat</strong>"),
        "{tested}"
    );
    assert!(tested.contains("no answer"), "{tested}");

    let delete = format!("{base}/delete");
    let elsewhere = send_from(&f, "POST", &delete, Some(&cookie), None, "cross-site").await;
    assert_eq!(
        elsewhere.status(),
        StatusCode::FORBIDDEN,
        "not from another site"
    );
    let elsewhere = send_from(&f, "POST", page, Some(&cookie), Some(&test), "cross-site").await;
    assert_eq!(
        elsewhere.status(),
        StatusCode::FORBIDDEN,
        "not from another site"
    );
    let bad = send(
        &f,
        "POST",
        &format!("{page}/x%2Fy/delete"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let unknown = send(&f, "POST", &format!("{base}/nothing"), Some(&cookie), None).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let deleted = send(&f, "POST", &delete, Some(&cookie), None).await;
    assert_eq!(location(&deleted), page);
    assert_eq!(
        api_json(&f, &cookie, "/foxden/Webhooks").await,
        serde_json::json!([])
    );
}

/// Erin's sign-in cookie.
pub(crate) async fn sign_in_erin(f: &Fixture) -> String {
    let signed_in = send(
        f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    cookies(&signed_in, "/web").join("; ")
}

#[foxden_test_database::test]
async fn dashboard_plugins(pool: PgPool) {
    let f = fixture(pool.clone()).await;
    let page = "/web/dashboard/plugins";
    let user = sign_in_erin(&f).await;
    let refused = send(&f, "GET", page, Some(&user), None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "for administrators"
    );
    sqlx::query("UPDATE users SET is_administrator = true WHERE username = 'erin'")
        .execute(&pool)
        .await
        .expect("administrator");
    let cookie = sign_in_erin(&f).await;
    let empty = page_text(&f, &cookie, page).await;
    assert!(empty.contains("No plugin has registered yet."), "{empty}");

    let id = Uuid::from_u128(0x5c1e_2a5d_0b8f_4f9a_9d1e_3b7c_6a2f_8e41);
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let registration = foxden_db::PluginRegistration {
        id,
        name: "Chat <notifier>".to_owned(),
        version: "1.2.0".to_owned(),
        description: "Posts to chat".to_owned(),
        overview: String::new(),
        owner: "someone".to_owned(),
        category: String::new(),
        changelog: String::new(),
        settings_schema: serde_json::json!([
            {"Name": "Url", "Type": "String", "Label": "Chat address"},
            {"Name": "Retries", "Type": "Integer", "Minimum": 0, "Maximum": 5, "Default": 2},
            {"Name": "Token", "Type": "String", "Secret": true},
            {"Name": "Loud", "Type": "Boolean"},
            {"Name": "Rooms", "Type": "StringList"},
        ]),
    };
    database
        .plugins()
        .register(&registration)
        .await
        .expect("registered");
    let hex = id.simple().to_string();
    let listed = page_text(&f, &cookie, page).await;
    assert!(
        listed.contains("Chat &lt;notifier&gt;"),
        "escaped: {listed}"
    );
    assert!(
        listed.contains(&format!(r#"href="web/dashboard/plugins/{hex}""#)),
        "{listed}"
    );

    let settings = format!("{page}/{hex}");
    let drawn = "shown=Url&shown=Retries&shown=Token&shown=Loud&shown=Rooms";
    let form = &format!(
        "{drawn}&Url=https%3A%2F%2Fchat.example&Retries=4&Token=s3cret&Loud=true&Rooms=a%0D%0Ab%0D%0A"
    );
    let saved = text(send(&f, "POST", &settings, Some(&cookie), Some(form)).await).await;
    assert!(saved.contains("Settings saved."), "{saved}");
    let configuration = api_json(&f, &cookie, &format!("/Plugins/{hex}/Configuration")).await;
    assert_eq!(
        configuration,
        serde_json::json!({"Url": "https://chat.example", "Retries": 4, "Token": "s3cret", "Loud": true, "Rooms": ["a", "b"]})
    );
    assert!(!saved.contains("s3cret"), "a secret is not shown");
    assert!(
        saved.contains(r#"<input type="hidden" name="shown" value="Token">"#),
        "{saved}"
    );
    let kept = &format!("{drawn}&Url=https%3A%2F%2Fchat.example&Retries=4&Token=&Rooms=");
    send(&f, "POST", &settings, Some(&cookie), Some(kept)).await;
    let configuration = api_json(&f, &cookie, &format!("/Plugins/{hex}/Configuration")).await;
    assert_eq!(
        configuration["Token"], "s3cret",
        "an empty secret keeps the saved one"
    );
    assert_eq!(configuration["Loud"], false, "unticked");

    let bad = &format!("{drawn}&Url=x&Retries=9&Token=");
    let answer = send(&f, "POST", &settings, Some(&cookie), Some(bad)).await;
    assert_eq!(answer.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let answer = text(answer).await;
    assert!(
        answer.contains("The server refused these settings"),
        "{answer}"
    );
    assert!(
        answer.contains(r#"value="9""#),
        "the form keeps what was typed: {answer}"
    );
    assert!(!answer.contains("s3cret"), "nor in a refused answer");
    let bad_id = send(&f, "GET", &format!("{page}/x%2Fy"), Some(&cookie), None).await;
    assert_eq!(bad_id.status(), StatusCode::BAD_REQUEST);

    let disabled = send(
        &f,
        "POST",
        &format!("{settings}/disable"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&disabled), page);
    let listed = page_text(&f, &cookie, page).await;
    assert!(
        listed.contains(&format!(r#"action="web/dashboard/plugins/{hex}/enable""#)),
        "{listed}"
    );
    let enabled = send(
        &f,
        "POST",
        &format!("{settings}/enable"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&enabled), page);
    let listed = page_text(&f, &cookie, page).await;
    let disable = format!(r#"action="web/dashboard/plugins/{hex}/disable""#);
    assert!(listed.contains(&disable), "{listed}");
    let elsewhere = send_from(
        &f,
        "POST",
        &format!("{settings}/uninstall"),
        Some(&cookie),
        None,
        "cross-site",
    )
    .await;
    assert_eq!(elsewhere.status(), StatusCode::FORBIDDEN);
    let unknown = send(
        &f,
        "POST",
        &format!("{settings}/nothing"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let removed = send(
        &f,
        "POST",
        &format!("{settings}/uninstall"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(location(&removed), page);
    assert!(
        page_text(&f, &cookie, page)
            .await
            .contains("No plugin has registered yet."),
        "uninstalled"
    );
}

/// Signs erin in, through a Unix socket proxy when `proxied`, saying
/// the browser came over `proto`; the `Set-Cookie` headers.
async fn sign_in_cookies(f: &Fixture, proto: &str, proxied: bool) -> Vec<String> {
    let mut request = Request::post("/web/login")
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("x-forwarded-proto", proto)
        .body(Body::from("username=erin&password=secret"))
        .expect("request");
    if proxied {
        request.extensions_mut().insert(UnixSocketPeer);
    }
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "signed in");
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().expect("ASCII").to_owned())
        .collect()
}

#[foxden_test_database::test]
async fn cookies_are_secure_over_https(pool: PgPool) {
    let f = fixture(pool).await;
    let secure = sign_in_cookies(&f, "https", true).await;
    assert!(
        !secure.is_empty() && secure.iter().all(|cookie| cookie.contains("; Secure")),
        "a trusted proxy says HTTPS: {secure:?}"
    );
    // `Secure` costs nothing when wrong: a proxy missing from
    // `KnownProxies` still gets secure cookies.
    let untrusted = sign_in_cookies(&f, "https", false).await;
    assert!(
        !untrusted.is_empty() && untrusted.iter().all(|cookie| cookie.contains("; Secure")),
        "an untrusted client's header: {untrusted:?}"
    );
    let plain = sign_in_cookies(&f, "http", true).await;
    assert!(
        !plain.is_empty() && plain.iter().all(|cookie| !cookie.contains("Secure")),
        "plain HTTP: {plain:?}"
    );
}

/// Pages allow only the client's files and their own nonce's inline
/// scripts and styles; the same page keeps its nonce (and `ETag`).
#[foxden_test_database::test]
async fn pages_carry_a_content_security_policy(pool: PgPool) {
    let f = fixture(pool).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let page = send(&f, "GET", "/web/", Some(&cookie), None).await;
    let policy = page
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|value| value.to_str().ok())
        .expect("a policy")
        .to_owned();
    let etag = page.headers().get(header::ETAG).cloned();
    let html = text(page).await;
    let nonce = policy
        .split("'nonce-")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("a nonce")
        .to_owned();
    assert!(policy.contains("default-src 'self'"), "{policy}");
    assert!(policy.contains("frame-ancestors 'self'"), "{policy}");
    assert!(
        html.contains(&format!("nonce=\"{nonce}\"")),
        "inline elements carry it: {html}"
    );
    assert!(!html.contains("foxden-nonce-"), "{html}");
    let again = send(&f, "GET", "/web/", Some(&cookie), None).await;
    assert_eq!(
        again.headers().get(header::ETAG),
        etag.as_ref(),
        "same page"
    );
    assert_eq!(
        again
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|value| value.to_str().ok()),
        Some(policy.as_str()),
        "same nonce"
    );
}

/// A library tab keeps the sort last chosen on it (a cookie of that
/// library's page): an address without a sort lists by it, one with a
/// sort wins and is kept instead.
#[foxden_test_database::test]
async fn a_library_tab_keeps_its_sort(pool: PgPool) {
    let f = fixture(pool).await;
    let signed_in = send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = cookies(&signed_in, "/web").join("; ");
    let library = f.movies.as_uuid().simple().to_string();
    let page = format!("/web/library/{library}");
    let chosen = send(
        &f,
        "GET",
        &format!("{page}?tab=movies&sort=DateCreated&order=Descending"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(chosen.status(), StatusCode::OK);
    let kept = cookies(&chosen, &page);
    assert_eq!(kept, ["fd-sort-movies=DateCreated.Descending"]);
    let with_kept = format!("{cookie}; {}", kept[0]);
    let plain = page_text(&f, &with_kept, &page).await;
    let by_date = "?tab=movies&amp;sort=DateCreated&amp;order=Descending&amp;start=0";
    assert!(plain.contains(by_date), "the kept sort: {plain}");
    let other = send(&f, "GET", &page, Some(&with_kept), None).await;
    assert!(
        other.headers().get(header::SET_COOKIE).is_none(),
        "a visit without a sort stores nothing"
    );
    let named = page_text(&f, &with_kept, &format!("{page}?sort=SortName")).await;
    assert!(
        named.contains("?tab=movies&amp;sort=SortName&amp;order=Ascending&amp;start=0"),
        "the address wins: {named}"
    );
}
