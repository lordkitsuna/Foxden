//! jf_server::app serves static files and falls back to index.html
//! for unknown (SPA client) routes.

use axum::body::{Body, to_bytes};
use axum::http::Request;
use tower::ServiceExt;

const MARKER: &str = "JF_HELLO_MARKER";

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .body(Body::empty())
        .unwrap_or_else(|e| panic!("building request for {uri}: {e}"))
}

async fn body_text(res: axum::response::Response) -> String {
    let bytes = to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap_or_else(|e| panic!("reading body: {e}"));
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn serves_index_for_root_and_client_routes() {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
    std::fs::write(
        dir.path().join("index.html"),
        format!("<!doctype html><html><body>{MARKER}</body></html>"),
    )
    .unwrap_or_else(|e| panic!("writing index.html: {e}"));

    let app = jf_server::app(dir.path());

    for uri in ["/", "/some/client/route"] {
        let res = app
            .clone()
            .oneshot(get(uri))
            .await
            .unwrap_or_else(|e| panic!("oneshot {uri}: {e}"));
        assert_eq!(res.status(), 200, "GET {uri} should be 200");
        let body = body_text(res).await;
        assert!(
            body.contains(MARKER),
            "GET {uri} body should contain the marker: {body}"
        );
    }
}
