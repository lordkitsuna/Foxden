//! UDP client discovery (`AutoDiscoveryHost`, P23.4b) on a socket of the
//! test's own instead of port 7359.

use crate::common;

use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;

#[foxden_test_database::test]
async fn the_question_is_answered_and_others_are_not(pool: PgPool) {
    let f = common::fixture(pool).await;
    let server = UdpSocket::bind("127.0.0.1:0").await.expect("binds");
    let address = server.local_addr().expect("address");
    let shutdown = CancellationToken::new();
    let state = f.state.clone();
    let stop = shutdown.clone();
    let task =
        tokio::spawn(async move { foxden_api::serve_discovery(&state, &server, &stop).await });
    let client = UdpSocket::bind("127.0.0.1:0").await.expect("binds");
    let mut buffer = [0_u8; 2048];
    client.send_to(b"hello?", address).await.expect("sends");
    let silent = tokio::time::timeout(Duration::from_millis(200), client.recv(&mut buffer)).await;
    assert!(silent.is_err(), "other datagrams get no answer");
    client
        .send_to(b"Who is JellyfinServer?", address)
        .await
        .expect("sends");
    let length = tokio::time::timeout(Duration::from_secs(5), client.recv(&mut buffer))
        .await
        .expect("answered in time")
        .expect("receives");
    let text = std::str::from_utf8(&buffer[..length]).expect("UTF-8");
    let answer: Value = serde_json::from_str(text).expect("JSON");
    assert_eq!(answer["Id"], f.state.identity.id.as_str());
    assert!(answer["Name"].as_str().is_some_and(|name| !name.is_empty()));
    let url = answer["Address"].as_str().expect("an address");
    assert!(url.starts_with("http://"), "{url}");
    assert!(
        text.ends_with(r#""EndpointAddress":null}"#),
        "Jellyfin's shape: {text}"
    );
    shutdown.cancel();
    task.await.expect("stops");
}
