//! `RemoteImageFetcher` against a local HTTP server.

use std::io::Cursor;

use axum::Router;
use axum::http::StatusCode;
use axum::routing;
use image::RgbImage;
use jf_providers::FetchError;
use jf_providers::RemoteImageFetcher;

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
    let fetcher = RemoteImageFetcher::new(cache.path(), "jellyfin-rs test").expect("client");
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
    let fetcher = RemoteImageFetcher::new(cache.path(), "jellyfin-rs test").expect("client");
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
    let fetcher = RemoteImageFetcher::new(cache.path(), "jellyfin-rs test").expect("client");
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
