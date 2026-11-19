//! jf_server::app serves static files and falls back to index.html
//! for unknown (SPA client) routes.

use std::fs;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::response::Response;

const MARKER: &str = "JF_HELLO_MARKER";

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("a static URI builds a valid request")
}

async fn body_text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("reading the response body");
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn serves_index_for_root_and_client_routes() {
    use tower::ServiceExt;

    let dir = tempfile::tempdir().expect("creating a temp dir");
    fs::write(
        dir.path().join("index.html"),
        format!("<!doctype html><html><body>{MARKER}</body></html>"),
    )
    .expect("writing index.html");

    let app = jf_server::app(dir.path());

    for uri in ["/", "/some/client/route"] {
        let response = app
            .clone()
            .oneshot(get(uri))
            .await
            .expect("the router is infallible");
        assert_eq!(response.status(), 200, "GET {uri} should be 200");
        let body = body_text(response).await;
        assert!(
            body.contains(MARKER),
            "GET {uri} body should contain the marker: {body}"
        );
    }
}
