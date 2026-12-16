//! P19.2c: `/foxden/Webhooks` and signed deliveries to a receiver.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::common;
use common::Fixture;

const SECRET: &str = "s3cret-s3cret-s3cret";

/// A delivery the receiver got.
#[derive(Debug)]
struct Delivery {
    path: String,
    headers: HeaderMap,
    body: String,
}

#[derive(Clone)]
struct Receiver {
    sender: mpsc::UnboundedSender<Delivery>,
    /// Requests to `/flaky` so far.
    flaky: Arc<AtomicUsize>,
}

/// Records a delivery and answers as `path` says: `ok` 204, `flaky` 500
/// once then 204, `down` 500, `moved` a 307 to `ok`.
async fn receive(
    State(receiver): State<Receiver>,
    Path(path): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let answer = match path.as_str() {
        "flaky" if receiver.flaky.fetch_add(1, Ordering::SeqCst) == 0 => {
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        "down" => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        "moved" => (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, "/ok")]).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    };
    let _ = receiver.sender.send(Delivery {
        path,
        headers,
        body,
    });
    answer
}

/// A receiver on a local port; its base URL and what it gets.
async fn receiver() -> (String, mpsc::UnboundedReceiver<Delivery>) {
    let (sender, received) = mpsc::unbounded_channel();
    let state = Receiver {
        sender,
        flaky: Arc::default(),
    };
    let app = Router::new()
        .route("/{path}", routing::post(receive))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{address}"), received)
}

async fn next(received: &mut mpsc::UnboundedReceiver<Delivery>) -> Delivery {
    tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .expect("a delivery in time")
        .expect("open")
}

/// Whether nothing arrives for `wait`.
async fn stays_quiet(received: &mut mpsc::UnboundedReceiver<Delivery>, wait: Duration) -> bool {
    tokio::time::timeout(wait, received.recv()).await.is_err()
}

/// Whether `delivery` is signed with `secret`.
fn is_signed(delivery: &Delivery, secret: &str) -> bool {
    use hmac::KeyInit;
    use hmac::Mac;
    let header = delivery.headers["X-Webhook-Signature"]
        .to_str()
        .expect("text");
    let Some((time, given)) = header
        .strip_prefix("t=")
        .and_then(|rest| rest.split_once(",v1="))
    else {
        return false;
    };
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("a key");
    mac.update(format!("{time}.{}", delivery.body).as_bytes());
    hex::encode(mac.finalize().into_bytes()) == given
}

/// Creates a webhook; its JSON.
async fn create(f: &Fixture, body: &Value) -> Value {
    let (status, text) = common::post(f, "admin-token", "/foxden/Webhooks", body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    serde_json::from_str(&text).expect("JSON")
}

async fn add_user(f: &Fixture, name: &str) {
    let (status, _) = common::post(f, "admin-token", "/Users/New", &json!({"Name": name})).await;
    assert_eq!(status, StatusCode::OK, "{name} added");
}

/// Starts delivery for the fixture's app.
fn deliver(f: &Fixture) -> CancellationToken {
    let token = CancellationToken::new();
    tokio::spawn(foxden_api::run_webhooks(f.state.clone(), token.clone()));
    token
}

#[foxden_test_database::test]
async fn webhooks_are_kept_checked_and_delivered(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (base, mut received) = receiver().await;
    let bad = json!({"Name": " ", "Url": "ftp://x", "EventTypes": ["Nope"], "Secret": "short"});
    let (status, text) = common::post(&f, "admin-token", "/foxden/Webhooks", &bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    for problem in ["Name", "Url", "Nope", "Secret"] {
        assert!(text.contains(problem), "{problem}: {text}");
    }
    let token = deliver(&f);
    let body = json!({
        "Name": "chat",
        "Url": format!("{base}/ok"),
        "Secret": SECRET,
        "EventTypes": ["usercreated"],
    });
    let webhook = create(&f, &body).await;
    assert_eq!(webhook["EventTypes"], json!(["UserCreated"]));
    assert_eq!(webhook["Enabled"], true);
    assert_eq!(webhook["Secret"], SECRET, "shown when set");
    let id = webhook["Id"].as_str().expect("id").to_owned();

    add_user(&f, "fred").await;
    let delivery = next(&mut received).await;
    assert_eq!(delivery.headers["X-Webhook-Event"], "UserCreated");
    assert_eq!(delivery.headers["content-type"], "application/json");
    assert!(is_signed(&delivery, SECRET), "{:?}", delivery.headers);
    let event: Value = serde_json::from_str(&delivery.body).expect("JSON");
    assert_eq!(event["Type"], "UserCreated");
    assert_eq!(event["Data"]["UserName"], "fred");
    let delivery_id = delivery.headers["X-Webhook-Delivery"]
        .to_str()
        .expect("text");
    assert!(
        delivery_id.ends_with(&format!(":{}", event["Sequence"])),
        "{delivery_id}"
    );

    let (status, text) = common::post(
        &f,
        "admin-token",
        &format!("/foxden/Webhooks/{id}/Test"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["StatusCode"], 204);
    let test = next(&mut received).await;
    assert_eq!(test.headers["X-Webhook-Event"], "Test");

    let disabled = json!({"Name": "chat", "Url": format!("{base}/ok"), "Enabled": false});
    let (status, text) = common::post(
        &f,
        "admin-token",
        &format!("/foxden/Webhooks/{id}"),
        &disabled,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let webhook: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(webhook.get("Secret"), None, "not shown unless set");
    assert_eq!(
        webhook["EventTypes"],
        json!(["UserCreated"]),
        "kept when absent"
    );
    add_user(&f, "gina").await;
    assert!(
        stays_quiet(&mut received, Duration::from_millis(500)).await,
        "a disabled webhook gets nothing"
    );
    let enabled = json!({"Enabled": true});
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/foxden/Webhooks/{id}"),
        &enabled,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    add_user(&f, "hana").await;
    let delivery = next(&mut received).await;
    assert!(is_signed(&delivery, SECRET), "the secret was kept");

    let (status, text) = common::get(&f, "admin-token", "/foxden/Webhooks").await;
    assert_eq!(status, StatusCode::OK);
    let listed: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(listed[0].get("Secret"), None, "never listed");
    let path = format!("/foxden/Webhooks/{id}");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, text) = common::get(&f, "admin-token", "/foxden/Webhooks").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(text, "[]");
    token.cancel();
}

#[foxden_test_database::test]
async fn failures_are_retried_redirects_refused_and_deleted_webhooks_stop(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (base, mut received) = receiver().await;
    let token = deliver(&f);
    let flaky = json!({"Name": "flaky", "Url": format!("{base}/flaky"), "Secret": SECRET, "EventTypes": ["UserCreated"]});
    create(&f, &flaky).await;
    add_user(&f, "fred").await;
    let first = next(&mut received).await;
    let second = next(&mut received).await;
    assert_eq!(
        (first.path.as_str(), second.path.as_str()),
        ("flaky", "flaky")
    );
    assert_eq!(
        first.headers["X-Webhook-Delivery"], second.headers["X-Webhook-Delivery"],
        "one delivery, tried again"
    );

    let moved = json!({"Name": "moved", "Url": format!("{base}/moved"), "Secret": SECRET});
    let moved = create(&f, &moved).await;
    let id = moved["Id"].as_str().expect("id");
    let (status, text) = common::post(
        &f,
        "admin-token",
        &format!("/foxden/Webhooks/{id}/Test"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["StatusCode"], 307, "not followed");
    assert_eq!(next(&mut received).await.path, "moved");
    assert!(stays_quiet(&mut received, Duration::from_millis(300)).await);
    let path = format!("/foxden/Webhooks/{id}");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Only "flaky" remains; a "down" webhook is tried, then deleted while
    // it waits to try again.
    let down = json!({"Name": "down", "Url": format!("{base}/down"), "Secret": SECRET, "EventTypes": ["UserDeleted"]});
    let down = create(&f, &down).await;
    let id = down["Id"].as_str().expect("id");
    let (status, users) = common::get(&f, "admin-token", "/Users").await;
    assert_eq!(status, StatusCode::OK);
    let users: Value = serde_json::from_str(&users).expect("JSON");
    let fred = users
        .as_array()
        .expect("users")
        .iter()
        .find(|user| user["Name"] == "fred")
        .expect("fred");
    let fred_path = format!("/Users/{}", fred["Id"].as_str().expect("id"));
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &fred_path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(next(&mut received).await.path, "down");
    let path = format!("/foxden/Webhooks/{id}");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &path, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        stays_quiet(&mut received, Duration::from_millis(1500)).await,
        "a deleted webhook is not tried again"
    );
    token.cancel();
}

#[foxden_test_database::test]
async fn webhooks_are_for_administrators_and_known_ids(pool: PgPool) {
    let f = common::fixture(pool).await;
    let body = json!({"Name": "log", "Url": "https://hooks.example/in"});
    let webhook = create(&f, &body).await;
    let secret = webhook["Secret"].as_str().expect("a secret");
    assert_eq!(secret.len(), 64, "32 random bytes in hex");
    let id = webhook["Id"].as_str().expect("id");
    let path = format!("/foxden/Webhooks/{id}");
    let test = format!("{path}/Test");
    let (status, _) = common::get(&f, "erin-token", "/foxden/Webhooks").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::post(&f, "erin-token", "/foxden/Webhooks", &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::post(&f, "erin-token", &path, &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &path, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::post(&f, "erin-token", &test, &json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let unknown = "/foxden/Webhooks/00000000000000000000000000000001";
    let (status, _) = common::post(&f, "admin-token", unknown, &body).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", unknown, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::post(&f, "admin-token", &format!("{unknown}/Test"), &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::post(&f, "admin-token", "/foxden/Webhooks/not-an-id", &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = common::get(&f, "erin-token", "/foxden/Events/Types").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "types are for administrators"
    );
    let (status, types) = common::get(&f, "admin-token", "/foxden/Events/Types").await;
    assert_eq!(status, StatusCode::OK);
    let types: Vec<String> = serde_json::from_str(&types).expect("JSON");
    assert!(types.iter().any(|name| name == "UserCreated"), "{types:?}");

    let (status, changed) =
        common::post(&f, "admin-token", &path, &json!({"Enabled": false})).await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    let changed: Value = serde_json::from_str(&changed).expect("JSON");
    assert_eq!(changed["Name"], "log", "absent fields are kept: {changed}");
    assert_eq!(changed["Url"], "https://hooks.example/in", "{changed}");
    assert_eq!(changed["Enabled"], false, "{changed}");
    assert!(
        changed.get("Secret").is_none_or(Value::is_null),
        "{changed}"
    );
}
