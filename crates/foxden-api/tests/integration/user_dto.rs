//! `UserDto` from stored users.

use foxden_api::config_defaults;
use foxden_api::user_dto;
use foxden_db::Database;
use foxden_model::generated::objects::CastReceiverApplication;
use serde_json::Value;
use sqlx::PgPool;

#[foxden_test_database::test]
async fn builds_the_dto_like_get_user_dto(pool: PgPool) {
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let first = foxden_auth::ensure_first_user(&database, Some("erin"))
        .await
        .expect("user");
    let id = first.id;
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values) VALUES
            ($1, 'OrderedViews', ARRAY['0123456789abcdef0123456789abcdef', 'not-a-guid']),
            ($1, 'BlockedTags', ARRAY['gore']),
            ($1, 'BlockUnratedItems', ARRAY['Movie', 'Bogus'])",
    )
    .bind(id)
    .execute(&pool)
    .await
    .expect("preferences");
    sqlx::query("INSERT INTO access_schedules (user_id, day_of_week, start_hour, end_hour) VALUES ($1, 'Weekday', 8, 20)")
        .bind(id)
        .execute(&pool)
        .await
        .expect("schedule");

    let details = database.users().details(&[id]).await.expect("details");
    assert_eq!(details.len(), 1);
    let mut server = config_defaults::server_configuration();
    server.cast_receiver_applications = vec![CastReceiverApplication {
        id: "F007D354".to_owned(),
        name: "Stable".to_owned(),
    }];
    let dto = user_dto(&details[0], &server, "0123456789abcdef0123456789abcdef");
    let json: Value = serde_json::to_value(&dto).expect("JSON");

    assert_eq!(json["Name"], "erin");
    assert_eq!(json["HasPassword"], false);
    assert_eq!(json["EnableAutoLogin"], false);
    assert_eq!(json["ServerId"], "0123456789abcdef0123456789abcdef");
    assert!(json.get("ServerName").is_none() && json.get("PrimaryImageTag").is_none());
    let configuration = &json["Configuration"];
    assert_eq!(
        configuration["OrderedViews"],
        serde_json::json!(["0123456789abcdef0123456789abcdef"])
    );
    assert_eq!(configuration["SubtitleLanguagePreference"], "");
    assert_eq!(
        configuration["CastReceiverId"], "F007D354",
        "the server's first application"
    );
    assert_eq!(configuration["SubtitleMode"], "Default");
    let policy = &json["Policy"];
    assert_eq!(policy["IsAdministrator"], true);
    assert_eq!(policy["IsHidden"], true, "Jellyfin's default");
    assert_eq!(
        policy["EnableLyricManagement"], false,
        "never copied by GetUserDto"
    );
    assert_eq!(policy["LoginAttemptsBeforeLockout"], -1);
    assert_eq!(policy["RemoteClientBitrateLimit"], 0);
    assert_eq!(policy["BlockedTags"], serde_json::json!(["gore"]));
    assert_eq!(policy["AllowedTags"], serde_json::json!([]));
    assert_eq!(policy["BlockUnratedItems"], serde_json::json!(["Movie"]));
    assert_eq!(policy["AccessSchedules"][0]["DayOfWeek"], "Weekday");
    assert_eq!(policy["AccessSchedules"][0]["StartHour"], 8.0);
    assert_eq!(policy["SyncPlayAccess"], "CreateAndJoinGroups");
    assert_eq!(
        policy["AuthenticationProviderId"],
        foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER
    );
}
