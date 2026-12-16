//! Token lookup against the database.

use chrono::SubsecRound;
use chrono::TimeDelta;
use chrono::Utc;
use foxden_auth::AuthorizationInfo;
use foxden_auth::RequestCredentials;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use sqlx::PgPool;
use uuid::Uuid;

fn credentials(token: &str) -> RequestCredentials {
    RequestCredentials {
        token: Some(token.to_owned()),
        device: Some("Living Room".to_owned()),
        ..RequestCredentials::default()
    }
}

#[foxden_test_database::test]
async fn device_and_api_key_tokens(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let user = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'erin', 'Default', 'Default')",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("user");
    database
        .devices()
        .create(&NewDevice {
            user_id: user,
            access_token: "device-token",
            app_name: "Jellyfin Web",
            app_version: "10.11.11",
            device_name: "Firefox",
            device_id: "abc",
        })
        .await
        .expect("device");
    database
        .api_keys()
        .create("Sonarr", "key-token")
        .await
        .expect("key");
    let server = ServerIdentity::with_id("0123456789abcdef0123456789abcdef".to_owned());
    // Postgres keeps microseconds.
    let later = (Utc::now() + TimeDelta::minutes(10)).trunc_subsecs(6);

    let info = AuthorizationInfo::resolve(&database, credentials("device-token"), &server, later)
        .await
        .expect("device lookup");
    assert!(info.is_authenticated && !info.is_api_key);
    assert_eq!(info.user_id, Some(user));
    assert_eq!(
        info.user.as_ref().map(|access| access.username.as_str()),
        Some("erin")
    );
    assert_eq!(info.client.as_deref(), Some("Jellyfin Web"));
    let stored = database
        .devices()
        .by_access_token("device-token")
        .await
        .expect("query")
        .expect("device");
    assert_eq!(stored.device_name, "Living Room");
    assert_eq!(stored.date_last_activity, later);

    let info = AuthorizationInfo::resolve(&database, credentials("key-token"), &server, later)
        .await
        .expect("key lookup");
    assert!(info.is_authenticated && info.is_api_key);
    assert_eq!(info.client.as_deref(), Some("Sonarr"));
    assert_eq!(info.device_id.as_deref(), Some(server.id.as_str()));
    assert_eq!(info.device.as_deref(), Some("Living Room"));
    assert_eq!(info.version.as_deref(), Some("10.11.11"));

    let info = AuthorizationInfo::resolve(&database, credentials("nope"), &server, later)
        .await
        .expect("unknown");
    assert!(!info.is_authenticated);
    assert_eq!(info.user_id, None);
}
