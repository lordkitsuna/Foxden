//! The HTTP shell: redirects, base URL, web client, 404s, routing case,
//! legacy prefixes and CORS.

use std::fs;
use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_web::WasmPackage;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;

struct Shell {
    app: Router,
    config: Arc<ConfigStore>,
    _dirs: TempDir,
}

async fn shell(pool: PgPool) -> Shell {
    let dirs = tempfile::tempdir().expect("temp dir");
    let web = dirs.path().join("web");
    fs::create_dir_all(web.join("pkg")).expect("web dir");
    fs::write(web.join("pkg/foxden_web.js"), "export default 1;").expect("script");
    // web-build's precompressed copy: a larger file, sent as it is.
    let wasm = "(module)".repeat(200);
    fs::write(web.join("pkg/foxden_web_bg.wasm"), &wasm).expect("module");
    fs::write(web.join("pkg/foxden_web_bg.wasm.br"), "brotli bytes").expect("copy");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let state = AppState::new(
        Arc::clone(&config),
        Database::from_pool(pool).await.expect("database"),
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Shell {
        app: foxden_server::app(state, &web),
        config,
        _dirs: dirs,
    }
}

/// Marks the server set up: until then the sign-in page leads to the
/// startup wizard (P15.13f).
fn finish_setup(shell: &Shell) {
    let mut server = (*shell.config.server()).clone();
    server.is_startup_wizard_completed = true;
    shell.config.save_server(server).expect("save");
}

async fn send(shell: &Shell, request: Request<Body>) -> Response {
    shell
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("the router is infallible")
}

async fn get(shell: &Shell, uri: &str) -> Response {
    send(
        shell,
        Request::get(uri).body(Body::empty()).expect("request"),
    )
    .await
}

fn location(response: &Response) -> &str {
    response.headers()[header::LOCATION]
        .to_str()
        .expect("ASCII location")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8 body")
}

#[foxden_test_database::test]
async fn root_and_web_redirects(pool: PgPool) {
    let shell = shell(pool).await;
    let root = get(&shell, "/").await;
    assert_eq!(root.status(), StatusCode::FOUND);
    assert_eq!(location(&root), "web/");
    let web = get(&shell, "/web?x=1").await;
    assert_eq!(web.status(), StatusCode::MOVED_PERMANENTLY);
    assert_eq!(location(&web), "/web/?x=1");
    let robots = get(&shell, "/robots.txt").await;
    assert_eq!(robots.status(), StatusCode::FOUND);
    assert_eq!(location(&robots), "web/robots.txt");
}

/// `/web/` is our client (ADR 0032): its pages, files and jellyfin-web's
/// start page; nothing else below it.
#[foxden_test_database::test]
async fn web_client_pages_and_files(pool: PgPool) {
    let shell = shell(pool).await;
    finish_setup(&shell);
    let home = get(&shell, "/web/").await;
    assert_eq!(home.status(), StatusCode::SEE_OTHER, "signed out");
    assert_eq!(location(&home), "/web/login");
    let login = get(&shell, "/web/login").await;
    assert_eq!(login.headers()[header::CACHE_CONTROL], "private, no-cache");
    let login = text(login).await;
    let theme = login
        .split("data-theme=\"")
        .nth(1)
        .and_then(|part| part.split('"').next())
        .expect("the inlined theme's address");
    let theme = get(&shell, &format!("/{theme}")).await;
    assert_eq!(theme.status(), StatusCode::OK);
    assert_eq!(
        theme.headers()[header::CONTENT_TYPE],
        "text/css; charset=utf-8"
    );
    let cache = &theme.headers()[header::CACHE_CONTROL];
    assert_eq!(
        cache, "public, max-age=31536000, immutable",
        "versioned by content"
    );
    assert!(login.contains("<style nonce="), "inlined on a first visit");
    assert!(
        login.contains(" data-theme=\"web/assets/theme-") && !login.contains("prefetch"),
        "navigation.js fetches it, no prefetch link"
    );
    let cookie = theme.headers()[header::SET_COOKIE].to_str().expect("ASCII");
    assert!(
        cookie.starts_with("foxden_theme=") && cookie.contains("Path=/web;"),
        "{cookie}"
    );
    let pair = cookie.split(';').next().expect("a pair");
    let again = Request::get("/web/login").header(header::COOKIE, pair);
    let again = text(send(&shell, again.body(Body::empty()).expect("request")).await).await;
    assert!(
        again.contains("rel=\"stylesheet\"") && !again.contains("data-theme="),
        "linked once cached: {again}"
    );
    let stale = get(&shell, "/web/assets/theme-0000000000000000.css").await;
    assert_eq!(stale.status(), StatusCode::NOT_FOUND);
    let old_start = get(&shell, "/web/index.html").await;
    assert_eq!(location(&old_start), "/web/", "jellyfin-web's start page");
    let script = get(&shell, &package_file(&shell, "foxden_web.js")).await;
    assert_eq!(script.status(), StatusCode::OK);
    let robots = text(get(&shell, "/web/robots.txt").await).await;
    assert_eq!(robots, "User-agent: *\nDisallow: /\n");
    assert!(
        login.contains("web/assets/navigation-"),
        "the navigation script"
    );
    let worker = get(&shell, "/web/sw.js").await;
    assert_eq!(
        worker.headers()[header::CACHE_CONTROL],
        "no-cache",
        "checked for updates"
    );
    assert_eq!(
        worker.headers()["service-worker-allowed"],
        "/",
        "images live outside /web/"
    );
    let worker = text(worker).await;
    assert!(
        !worker.contains("__VERSION__") && worker.contains("const VERSION = \""),
        "versioned"
    );
    let unknown = get(&shell, "/web/some/client/route").await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND, "no catch-all page");
}

#[foxden_test_database::test]
async fn unknown_paths_are_bare_404s(pool: PgPool) {
    let shell = shell(pool).await;
    for uri in ["/nope", "/Users/x/Nope", "/webx"] {
        let response = get(&shell, uri).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(text(response).await, "", "{uri}");
    }
}

#[foxden_test_database::test]
async fn routes_ignore_case_and_legacy_prefixes(pool: PgPool) {
    let shell = shell(pool).await;
    for uri in ["/health", "/HEALTH", "/emby/health", "/MediaBrowser/Health"] {
        let response = get(&shell, uri).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert_eq!(text(response).await, "Healthy", "{uri}");
    }
}

#[foxden_test_database::test]
async fn base_url_prefixes_everything(pool: PgPool) {
    let shell = shell(pool).await;
    let mut network = (*shell.config.network()).clone();
    network.base_url = "jf/".to_owned();
    shell.config.save_network(network).expect("save");

    for (uri, target) in [
        ("/", "jf/web/"),
        ("/jf", "jf/web/"),
        ("/jf/", "web/"),
        ("/Users/x", "../jf/web/"),
        ("/jfx/Users", "../jf/web/"),
        ("/health", "/jf/health"),
    ] {
        let response = get(&shell, uri).await;
        assert_eq!(response.status(), StatusCode::FOUND, "{uri}");
        assert_eq!(location(&response), target, "{uri}");
    }
    assert_eq!(text(get(&shell, "/JF/health").await).await, "Healthy");
    let home = get(&shell, "/jf/web/").await;
    assert_eq!(
        location(&home),
        "/jf/web/login",
        "the web client knows the base URL"
    );
    let web = get(&shell, "/jf/web").await;
    assert_eq!(location(&web), "/jf/web/");
}

#[foxden_test_database::test]
async fn cors_allows_any_origin_by_default(pool: PgPool) {
    let shell = shell(pool).await;
    let simple = Request::get("/health")
        .header(header::ORIGIN, "https://app.example")
        .body(Body::empty())
        .unwrap();
    let response = send(&shell, simple).await;
    assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
    );

    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri("/Users/AuthenticateByName")
        .header(header::ORIGIN, "https://app.example")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(
            header::ACCESS_CONTROL_REQUEST_HEADERS,
            "authorization,content-type",
        )
        .body(Body::empty())
        .unwrap();
    let response = send(&shell, preflight).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let headers = response.headers();
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_METHODS], "POST");
    assert_eq!(
        headers[header::ACCESS_CONTROL_ALLOW_HEADERS],
        "authorization,content-type"
    );
}

#[foxden_test_database::test]
async fn cors_host_list_echoes_allowed_origins_with_credentials(pool: PgPool) {
    let shell = shell(pool).await;
    let mut server = (*shell.config.server()).clone();
    server.cors_hosts = vec!["https://app.example".to_owned()];
    shell.config.save_server(server).expect("save");
    let request = |origin: &str| {
        Request::get("/health")
            .header(header::ORIGIN, origin)
            .body(Body::empty())
            .unwrap()
    };
    let allowed = send(&shell, request("https://APP.example")).await;
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://APP.example"
    );
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_CREDENTIALS],
        "true"
    );
    let other = send(&shell, request("https://evil.example")).await;
    assert!(
        !other
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    );
}

#[foxden_test_database::test]
async fn web_client_pages_get_no_cors_headers(pool: PgPool) {
    let shell = shell(pool).await;
    finish_setup(&shell);
    let mut server = (*shell.config.server()).clone();
    server.cors_hosts = vec!["https://app.example".to_owned()];
    shell.config.save_server(server).expect("save");
    let request = |uri: &str| {
        Request::get(uri)
            .header(header::ORIGIN, "https://app.example")
            .body(Body::empty())
            .unwrap()
    };
    for uri in ["/web/", "/web/pkg/foxden_web.js", "/WEB/"] {
        let response = send(&shell, request(uri)).await;
        let headers = response.headers();
        assert!(
            !headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                && !headers.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
            "{uri}: {headers:?}"
        );
    }
    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri("/web/")
        .header(header::ORIGIN, "https://app.example")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .body(Body::empty())
        .unwrap();
    let response = send(&shell, preflight).await;
    assert!(
        !response
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "no preflight for the pages"
    );
    let api = send(&shell, request("/web/ConfigurationPages")).await;
    assert_eq!(
        api.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://app.example",
        "an API route below /web/"
    );
}

/// Text answers are compressed as the client allows (P15.6c); media never;
/// pages carry a weak ETag and answer 304 when unchanged.
#[foxden_test_database::test]
async fn compression_and_page_revalidation(pool: PgPool) {
    let shell = shell(pool).await;
    finish_setup(&shell);
    let request = Request::get("/web/login")
        .header(header::ACCEPT_ENCODING, "gzip, br, zstd")
        .body(Body::empty())
        .expect("request");
    let page = send(&shell, request).await;
    assert_eq!(
        page.headers()[header::CONTENT_ENCODING],
        "zstd",
        "zstd, then Brotli, then gzip"
    );
    let tag = page.headers()[header::ETAG]
        .to_str()
        .expect("ASCII")
        .to_owned();
    assert!(tag.starts_with("W/\""), "{tag}");
    let request = Request::get("/web/login").header(header::IF_NONE_MATCH, &tag);
    let again = send(&shell, request.body(Body::empty()).expect("request")).await;
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED, "unchanged");
    for (accepted, chosen) in [("gzip, br", "br"), ("gzip", "gzip")] {
        let request = Request::get("/web/login")
            .header(header::ACCEPT_ENCODING, accepted)
            .body(Body::empty())
            .expect("request");
        let answer = send(&shell, request).await;
        assert_eq!(
            answer.headers()[header::CONTENT_ENCODING],
            chosen,
            "{accepted}"
        );
    }
    let request = Request::get(package_file(&shell, "foxden_web.js"))
        .header(header::ACCEPT_ENCODING, "br")
        .body(Body::empty())
        .expect("request");
    let small = send(&shell, request).await;
    assert!(
        !small.headers().contains_key(header::CONTENT_ENCODING),
        "too small to bother"
    );
    let request = Request::get(package_file(&shell, "foxden_web_bg.wasm"))
        .header(header::ACCEPT_ENCODING, "gzip, br")
        .body(Body::empty())
        .expect("request");
    let module = send(&shell, request).await;
    assert_eq!(
        module.headers()[header::CONTENT_ENCODING],
        "br",
        "web-build's copy"
    );
    assert_eq!(
        module.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(text(module).await, "brotli bytes", "not compressed again");
}

/// The address of the WASM package's `file`, below its version.
fn package_file(shell: &Shell, file: &str) -> String {
    let package = WasmPackage::read(&shell._dirs.path().join("web/pkg"));
    format!("/web/{}/{file}", package.served_dir())
}

#[foxden_test_database::test]
async fn every_answer_carries_its_response_time(pool: PgPool) {
    let shell = shell(pool).await;
    for uri in ["/System/Info/Public", "/nothing/here"] {
        let response = get(&shell, uri).await;
        let time = response
            .headers()
            .get("X-Response-Time-ms")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<f64>().ok());
        assert!(
            time.is_some_and(|milliseconds| milliseconds >= 0.0),
            "{uri}: {:?}",
            response.headers()
        );
    }
}
