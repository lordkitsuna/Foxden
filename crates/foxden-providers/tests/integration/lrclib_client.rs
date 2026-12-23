//! `LrcLibClient` against a local stand-in for LRCLIB.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use axum::Router;
use axum::http::StatusCode;
use axum::http::header;
use axum::routing;
use foxden_providers::LrcLibClient;
use foxden_providers::LrcLibError;

/// A stand-in answering every record with a 429 that asks for ten
/// minutes; the number of requests it got.
async fn busy_server() -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    let app = Router::new().route(
        "/api/get/{id}",
        routing::get(move || {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::RETRY_AFTER, "600")],
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}/"), requests)
}

#[tokio::test]
async fn a_long_retry_after_fails_requests_at_once() {
    let (base, requests) = busy_server().await;
    let client = LrcLibClient::new(&base, "foxden-test").expect("client");
    let started = Instant::now();
    for _ in 0..3 {
        let error = client.record(1).await.expect_err("busy");
        assert!(
            matches!(error, LrcLibError::Status(StatusCode::TOO_MANY_REQUESTS)),
            "{error}"
        );
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "nobody waits ten minutes"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "LRCLIB is not asked again before its time"
    );
}
