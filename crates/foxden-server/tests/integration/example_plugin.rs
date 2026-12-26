//! P19.2g: the example plugin (`examples/notifier`) against a running
//! server: it registers, takes its settings from the dashboard's API,
//! posts the events chosen to a chat webhook, and pauses while disabled.

use std::time::Duration;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::routing;
use example_notifier::Notifier;
use example_notifier::Options;
use example_notifier::PLUGIN_ID;
use example_notifier::PLUGIN_VERSION;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tower::ServiceExt;

use crate::web_socket;
use crate::web_socket::Fixture;

/// A chat webhook on a local port: its URL and the texts it receives.
async fn chat_receiver() -> (String, mpsc::UnboundedReceiver<String>) {
    let (sender, received) = mpsc::unbounded_channel();
    let app = Router::new().route(
        "/hook",
        routing::post(move |body: String| {
            let sender = sender.clone();
            async move {
                let message: Value = serde_json::from_str(&body).expect("JSON");
                let text = message["text"].as_str().expect("text").to_owned();
                sender.send(text).expect("the test listens");
                StatusCode::OK
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}/hook"), received)
}

/// `method path` as the administrator; the status.
async fn admin(f: &Fixture, method: &str, path: &str, body: &Value) -> StatusCode {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let _ = body::to_bytes(response.into_body(), usize::MAX).await;
    status
}

async fn add_user(f: &Fixture, name: &str) {
    let status = admin(f, "POST", "/Users/New", &json!({"Name": name})).await;
    assert_eq!(status, StatusCode::OK, "{name} added");
}

async fn next(received: &mut mpsc::UnboundedReceiver<String>) -> String {
    tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .expect("a message in time")
        .expect("the receiver runs")
}

#[foxden_test_database::test]
async fn the_example_notifier_posts_the_events_it_is_set_to(pool: PgPool) {
    let f = web_socket::fixture(pool).await;
    f.state
        .database
        .api_keys()
        .create("Chat notifier", "notifier-key")
        .await
        .expect("key");
    let (target, mut received) = chat_receiver().await;
    let server = format!("http://{}", f.address);
    let options = Options::try_new(&server, "notifier-key".to_owned()).expect("options");
    #[expect(
        deprecated,
        reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (ready, is_ready) = oneshot::channel();
    let notifier = Notifier::new(options).expect("notifier");
    let running = tokio::spawn(notifier.run(move || {
        let _ = ready.send(());
    }));
    tokio::time::timeout(Duration::from_secs(10), is_ready)
        .await
        .expect("ready in time")
        .expect("ready");

    let settings = json!({"TargetUrl": target, "Events": ["UserCreated"], "Prefix": "jf: "});
    let path = format!("/Plugins/{PLUGIN_ID}/Configuration");
    assert_eq!(
        admin(&f, "POST", &path, &settings).await,
        StatusCode::NO_CONTENT
    );
    add_user(&f, "gina").await;
    assert_eq!(next(&mut received).await, "jf: UserCreated: gina");

    let version = PLUGIN_VERSION;
    let disable = format!("/Plugins/{PLUGIN_ID}/{version}/Disable");
    assert_eq!(
        admin(&f, "POST", &disable, &json!({})).await,
        StatusCode::NO_CONTENT
    );
    add_user(&f, "hana").await;
    let enable = format!("/Plugins/{PLUGIN_ID}/{version}/Enable");
    assert_eq!(
        admin(&f, "POST", &enable, &json!({})).await,
        StatusCode::NO_CONTENT
    );
    add_user(&f, "ida").await;
    assert_eq!(
        next(&mut received).await,
        "jf: UserCreated: ida",
        "nothing while disabled"
    );
    assert!(received.try_recv().is_err(), "nothing else posted");
    running.abort();
}
