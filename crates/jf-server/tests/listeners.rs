//! Serving over a Unix socket and over TCP, with HTTP/1.1 and cleartext
//! HTTP/2 (prior knowledge, as a reverse proxy speaks it).
#![cfg(unix)]

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use hyper::client::conn::http1;
use hyper::client::conn::http2;
use hyper_util::rt::TokioExecutor;
use hyper_util::rt::TokioIo;
use jf_api::AppState;
use jf_api::ConfigStore;
use jf_api::ServerEnvironment;
use jf_core::ServerIdentity;
use jf_db::Database;
use jf_server::UnixSocketSettings;
use sqlx::PgPool;
use tokio::io::AsyncRead;
use tokio::io::AsyncWrite;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::net::UnixStream;

async fn app(pool: PgPool, dir: &std::path::Path) -> Router {
    let state = AppState {
        config: Arc::new(ConfigStore::open(dir).expect("config")),
        database: Database::from_pool(pool).await.expect("database"),
        identity: Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        environment: Arc::new(ServerEnvironment::for_dir(dir)),
    };
    jf_server::app(state, &dir.join("web"))
}

/// `GET /health` over `stream`, with HTTP/2 or HTTP/1.1; the status and body.
async fn health<S>(stream: S, use_http2: bool) -> (StatusCode, String)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let io = TokioIo::new(stream);
    let request = Request::get("http://localhost/health")
        .body(Body::empty())
        .expect("request");
    let response = if use_http2 {
        let (mut sender, connection) = http2::handshake(TokioExecutor::new(), io)
            .await
            .expect("HTTP/2 handshake");
        tokio::spawn(connection);
        sender.send_request(request).await.expect("HTTP/2 response")
    } else {
        let (mut sender, connection) = http1::handshake(io).await.expect("HTTP/1 handshake");
        tokio::spawn(connection);
        sender.send_request(request).await.expect("HTTP/1 response")
    };
    let status = response.status();
    let bytes = body::to_bytes(Body::new(response.into_body()), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn unix_socket_serves_http1_and_http2(pool: PgPool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let settings = UnixSocketSettings {
        path: Some(dir.path().join("jellyfin.sock")),
        mode: Some(0o660),
    };
    let (listener, file) = settings.bind(dir.path()).expect("bind");
    let app = app(pool, dir.path()).await;
    tokio::spawn(async move { axum::serve(listener, app).await });

    for use_http2 in [false, true] {
        let stream = UnixStream::connect(file.path()).await.expect("connect");
        let (status, text) = health(stream, use_http2).await;
        assert_eq!(status, StatusCode::OK, "http2: {use_http2}");
        assert_eq!(text, "Healthy", "http2: {use_http2}");
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn tcp_serves_cleartext_http2(pool: PgPool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let app = app(pool, dir.path()).await;
    tokio::spawn(async move { axum::serve(listener, app).await });

    let stream = TcpStream::connect(address).await.expect("connect");
    assert_eq!(
        health(stream, true).await,
        (StatusCode::OK, "Healthy".to_owned())
    );
}
