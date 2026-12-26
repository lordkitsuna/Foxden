//! `RemoteImageFetcher` against a local HTTP server.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::response::Redirect;
use axum::routing;
use foxden_providers::FetchError;
use foxden_providers::RemoteImageFetcher;
use foxden_providers::RustpipedOrigin;
use image::RgbImage;
use tokio::task::JoinSet;

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_pixel(40, 20, image::Rgb([200, 10, 10]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    bytes.into_inner()
}

/// Serves the test routes; their base URL.
async fn server() -> String {
    let app = Router::new()
        .route("/poster.png", routing::get(|| async { png() }))
        .route("/gone", routing::get(|| async { StatusCode::NOT_FOUND }))
        .route(
            "/forbidden",
            routing::get(|| async { StatusCode::FORBIDDEN }),
        )
        .route(
            "/broken",
            routing::get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        )
        .route("/text", routing::get(|| async { "not an image" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[tokio::test]
async fn images_are_fetched_from_the_first_url_that_has_them() {
    let base = server().await;
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let urls = format!("{base}/gone|{base}/forbidden|{base}/poster.png");
    assert!(fetcher.cached(&urls).is_none());
    let fetched = fetcher.fetch(&urls).await.expect("fetches");
    assert!(fetched.path.starts_with(cache.path().join("remote-images")));
    assert_eq!(
        fetched.path.extension().and_then(|e| e.to_str()),
        Some("png")
    );
    assert_eq!(std::fs::read(&fetched.path).expect("reads"), png());
    let facts = fetched.facts.expect("decodes");
    assert_eq!((facts.width, facts.height), (40, 20));
    assert_eq!(fetcher.cached(&urls), Some(fetched.path), "found again");
}

#[tokio::test]
async fn gone_and_failed_fetches() {
    let base = server().await;
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let gone = fetcher
        .fetch(&format!("{base}/gone|{base}/forbidden"))
        .await;
    assert!(matches!(gone, Err(FetchError::Gone)), "{gone:?}");
    let broken = fetcher
        .fetch(&format!("{base}/broken|{base}/poster.png"))
        .await;
    assert!(
        matches!(broken, Err(FetchError::Failed(_))),
        "an error stops: {broken:?}"
    );
    let text = fetcher.fetch(&format!("{base}/text")).await;
    assert!(matches!(text, Err(FetchError::Failed(_))), "{text:?}");
    let nowhere = fetcher.fetch("http://127.0.0.1:1/x.jpg").await;
    assert!(matches!(nowhere, Err(FetchError::Failed(_))), "{nowhere:?}");
    let again = fetcher.fetch("http://127.0.0.1:1/x.jpg").await;
    assert!(
        matches!(&again, Err(FetchError::Failed(why)) if why == "failed recently"),
        "not tried again at once: {again:?}"
    );
    assert!(
        matches!(fetcher.fetch("").await, Err(FetchError::Gone)),
        "no URL"
    );
}

/// A server answering every request with `head`, then (when `endless`)
/// 64 KiB chunks until the client hangs up; its base URL.
async fn raw_server(head: &'static str, endless: bool) -> String {
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0_u8; 4096];
                let _ = socket.read(&mut request).await;
                if socket.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                if !endless {
                    return;
                }
                let chunk = [0_u8; 65_536];
                loop {
                    let size = format!("{:x}\r\n", chunk.len());
                    if socket.write_all(size.as_bytes()).await.is_err()
                        || socket.write_all(&chunk).await.is_err()
                        || socket.write_all(b"\r\n").await.is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{address}")
}

#[tokio::test]
async fn oversized_images_are_refused() {
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let endless = raw_server(
        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\n",
        true,
    )
    .await;
    let refused = fetcher.fetch(&format!("{endless}/big.png")).await;
    assert!(
        matches!(&refused, Err(FetchError::Failed(text)) if text.contains("larger than")),
        "an endless body: {refused:?}"
    );
    let announced = raw_server(
        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 999999999999\r\n\r\n",
        false,
    )
    .await;
    let refused = fetcher.fetch(&format!("{announced}/big.png")).await;
    assert!(
        matches!(&refused, Err(FetchError::Failed(text)) if text.contains("larger than")),
        "an announced size: {refused:?}"
    );
}

#[tokio::test]
async fn local_addresses_are_not_fetched() {
    let base = server().await;
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher = RemoteImageFetcher::new(cache.path(), "foxden test").expect("client");
    let port = base.rsplit(':').next().expect("a port");
    for url in [
        format!("{base}/poster.png"),
        format!("http://localhost:{port}/poster.png"),
        "file:///etc/hostname".to_owned(),
    ] {
        let refused = fetcher.fetch(&url).await;
        assert!(
            matches!(refused, Err(FetchError::Failed(_))),
            "{url}: {refused:?}"
        );
    }
}

/// A proxy from the environment would resolve names itself, past the
/// public-address check: the public client uses none. Proxy settings are
/// the process's, so the fetch runs in a child test program given them.
#[tokio::test]
async fn environment_proxies_are_not_used() {
    const CHILD: &str = "FOXDEN_TEST_PROXY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let cache = tempfile::tempdir().expect("temp dir");
        let fetcher = RemoteImageFetcher::new(cache.path(), "foxden test").expect("client");
        let fetched = fetcher.fetch("http://localhost/poster.png").await;
        assert!(
            matches!(fetched, Err(FetchError::Failed(_))),
            "not fetched through the proxy: {fetched:?}"
        );
        return;
    }
    // The test server answers a proxy's request too (the path is the same).
    let proxy = server().await;
    let program = std::env::current_exe().expect("the test program");
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(program)
            .args([
                "remote_image_fetcher::environment_proxies_are_not_used",
                "--exact",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HTTP_PROXY", &proxy)
            .env("ALL_PROXY", &proxy)
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env_remove("REQUEST_METHOD")
            .output()
            .expect("the child runs")
    })
    .await
    .expect("joins");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the child failed: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("1 passed"),
        "the child ran the test: {stdout}"
    );
}

#[tokio::test]
async fn only_the_first_three_urls_of_a_list_are_tried() {
    let base = server().await;
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let fourth = format!("{base}/gone|{base}/gone|{base}/forbidden|{base}/poster.png");
    let fetched = fetcher.fetch(&fourth).await;
    assert!(
        matches!(fetched, Err(FetchError::Gone)),
        "the fourth URL is not asked: {fetched:?}"
    );
    let third = format!("{base}/gone|{base}/forbidden|{base}/poster.png|{base}/gone");
    assert!(fetcher.fetch(&third).await.is_ok(), "the third is");
}

/// A server whose `/slow.png` answers after a moment, counting its
/// requests; its base URL and the count.
async fn counting_server() -> (String, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let app = Router::new().route(
        "/slow.png",
        routing::get(move || {
            let counted = Arc::clone(&counted);
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(200)).await;
                png()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}"), asked)
}

#[tokio::test]
async fn one_download_per_image_at_a_time() {
    let (base, asked) = counting_server().await;
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let url = format!("{base}/slow.png");
    let mut running = JoinSet::new();
    for _ in 0..5 {
        let fetcher = fetcher.clone();
        let url = url.clone();
        running.spawn(async move { fetcher.fetch(&url).await });
    }
    while let Some(fetched) = running.join_next().await {
        let fetched = fetched.expect("joins");
        assert!(fetched.is_ok(), "every request gets the image: {fetched:?}");
    }
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "the others waited for the first download"
    );
}

/// A server with `/poster.png`, `/here.png` redirecting to it and
/// `/away.png` redirecting to `target`; its base URL.
async fn redirecting_server(target: String) -> String {
    let app = Router::new()
        .route("/poster.png", routing::get(|| async { png() }))
        .route(
            "/away.png",
            routing::get(move || {
                let target = target.clone();
                async move { Redirect::temporary(&target) }
            }),
        )
        .route(
            "/here.png",
            routing::get(|| async { Redirect::temporary("/poster.png") }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[tokio::test]
async fn rustpiped_pictures_come_only_from_its_address() {
    let elsewhere = server().await;
    let rustpiped = redirecting_server(format!("{elsewhere}/poster.png")).await;
    let origin = RustpipedOrigin::from_address(&rustpiped).expect("an address");
    let cache = tempfile::tempdir().expect("temp dir");
    let fetcher =
        RemoteImageFetcher::reaching_local_addresses(cache.path(), "foxden test").expect("client");
    let own = fetcher
        .fetch_from(&format!("{rustpiped}/poster.png"), &origin)
        .await;
    assert!(own.is_ok(), "rustpiped's own picture: {own:?}");
    let within = fetcher
        .fetch_from(&format!("{rustpiped}/here.png"), &origin)
        .await;
    assert!(within.is_ok(), "a redirect within rustpiped: {within:?}");
    for refused in [
        format!("{elsewhere}/poster.png"),
        format!("{rustpiped}/away.png"),
        "/etc/hostname".to_owned(),
    ] {
        let fetched = fetcher.fetch_from(&refused, &origin).await;
        assert!(
            matches!(fetched, Err(FetchError::Failed(_))),
            "{refused}: {fetched:?}"
        );
    }
}
