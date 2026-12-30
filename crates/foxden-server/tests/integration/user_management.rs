//! The `UserController` management routes through the full HTTP shell.

use std::sync::Arc;

use axum::Router;
use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_api::AppState;
use foxden_api::ConfigStore;
use foxden_api::ServerEnvironment;
use foxden_auth::PasswordHash;
use foxden_core::ServerIdentity;
use foxden_db::Database;
use foxden_db::NewDevice;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use tower::ServiceExt;
use uuid::Uuid;

struct Fixture {
    app: Router,
    pool: PgPool,
    admin: Uuid,
    erin: Uuid,
    _dirs: TempDir,
}

async fn add_user(
    pool: &PgPool,
    database: &Database,
    name: &str,
    admin: bool,
    password: Option<&str>,
) -> Uuid {
    let id = Uuid::new_v4();
    let hash = password.map(|password| PasswordHash::create(password).to_string());
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, authentication_provider_id,
                            password_reset_provider_id, is_administrator, is_hidden)
         VALUES ($1, $2, $3, 'Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider',
                 'Default', $4, false)",
    )
    .bind(id)
    .bind(name)
    .bind(hash)
    .bind(admin)
    .execute(pool)
    .await
    .expect("user");
    for device in ["a", "b"] {
        let token = format!("{name}-{device}");
        database
            .devices()
            .create(&NewDevice {
                user_id: id,
                access_token: &token,
                app_name: "Test",
                app_version: "1",
                device_name: "Bench",
                device_id: &token,
            })
            .await
            .expect("device");
    }
    id
}

async fn fixture(pool: PgPool) -> Fixture {
    let dirs = tempfile::tempdir().expect("temp dir");
    let config = Arc::new(ConfigStore::open(dirs.path()).expect("config"));
    let mut server = (*config.server()).clone();
    server.is_startup_wizard_completed = true;
    config.save_server(server).expect("save");
    let database = Database::from_pool(pool.clone()).await.expect("database");
    let admin = add_user(&pool, &database, "Admin", true, None).await;
    let erin = add_user(&pool, &database, "erin", false, Some("secret")).await;
    let state = AppState::new(
        config,
        database,
        Arc::new(ServerIdentity::with_id(
            "0123456789abcdef0123456789abcdef".to_owned(),
        )),
        Arc::new(ServerEnvironment::for_dir(dirs.path())),
    );
    Fixture {
        app: foxden_server::app(state, &dirs.path().join("web")),
        pool,
        admin,
        erin,
        _dirs: dirs,
    }
}

async fn send(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Response {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(
            header::AUTHORIZATION,
            format!("MediaBrowser Client=\"Test\", Device=\"Bench\", DeviceId=\"login\", Version=\"1\", Token=\"{token}\""),
        );
    }
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    fixture
        .app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("infallible")
}

async fn text(response: Response) -> String {
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

async fn json(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK, "expected a JSON result");
    serde_json::from_str(&text(response).await).expect("JSON")
}

async fn status(
    fixture: &Fixture,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> StatusCode {
    send(fixture, method, uri, token, body).await.status()
}

fn names(users: &Value) -> Vec<&str> {
    users
        .as_array()
        .expect("array")
        .iter()
        .map(|user| user["Name"].as_str().expect("name"))
        .collect()
}

#[foxden_test_database::test]
async fn listing_and_reading_users(pool: PgPool) {
    let fixture = fixture(pool).await;
    let all = json(send(&fixture, "GET", "/Users", Some("erin-a"), None).await).await;
    assert_eq!(names(&all), ["Admin", "erin"]);
    // A hidden user is listed to administrators and itself only (stricter
    // than Jellyfin).
    sqlx::query("UPDATE users SET is_hidden = true WHERE username = 'Admin'")
        .execute(&fixture.pool)
        .await
        .expect("hide");
    let seen = json(send(&fixture, "GET", "/Users", Some("erin-a"), None).await).await;
    assert_eq!(names(&seen), ["erin"]);
    let seen = json(send(&fixture, "GET", "/Users", Some("Admin-a"), None).await).await;
    assert_eq!(names(&seen), ["Admin", "erin"]);
    // Reading one by id follows the list: another user's hidden account is
    // not found, as an unknown one.
    let hidden = format!("/Users/{}", fixture.admin);
    let refused = send(&fixture, "GET", &hidden, Some("erin-a"), None).await;
    assert_eq!(refused.status(), StatusCode::NOT_FOUND, "hidden from erin");
    assert_eq!(text(refused).await, "\"User not found\"");
    let own = json(send(&fixture, "GET", &hidden, Some("Admin-a"), None).await).await;
    assert_eq!(own["Name"], "Admin", "administrators read hidden users");
    let erin = format!("/Users/{}", fixture.erin);
    let visible = json(send(&fixture, "GET", &erin, Some("erin-a"), None).await).await;
    assert_eq!(visible["Name"], "erin");
    sqlx::query("UPDATE users SET is_hidden = false WHERE username = 'Admin'")
        .execute(&fixture.pool)
        .await
        .expect("show");
    sqlx::query("UPDATE users SET is_disabled = true WHERE username = 'erin'")
        .execute(&fixture.pool)
        .await
        .expect("disable");
    let enabled = json(
        send(
            &fixture,
            "GET",
            "/Users?isDisabled=false",
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(names(&enabled), ["Admin"]);
    let public = json(send(&fixture, "GET", "/Users/Public", None, None).await).await;
    assert_eq!(names(&public), ["Admin"], "disabled users are not public");
    let invalid = send(
        &fixture,
        "GET",
        "/Users?isHidden=maybe",
        Some("Admin-a"),
        None,
    )
    .await;
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let by_id = json(
        send(
            &fixture,
            "GET",
            &format!("/Users/{}", fixture.erin),
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(by_id["Name"], "erin");
    let missing = send(
        &fixture,
        "GET",
        &format!("/Users/{}", Uuid::new_v4()),
        Some("Admin-a"),
        None,
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(text(missing).await, "\"User not found\"");
    let bad = send(&fixture, "GET", "/Users/not-a-guid", Some("Admin-a"), None).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let problem: Value = serde_json::from_str(&text(bad).await).expect("JSON");
    assert_eq!(
        problem["errors"]["userId"][0],
        "The value 'not-a-guid' is not valid for userId."
    );

    let me = json(send(&fixture, "GET", "/Users/Me", Some("Admin-a"), None).await).await;
    assert_eq!(me["Id"], fixture.admin.simple().to_string().as_str());
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", None, None).await,
        StatusCode::UNAUTHORIZED
    );
}

#[foxden_test_database::test]
async fn creating_and_deleting_users(pool: PgPool) {
    let fixture = fixture(pool).await;
    let body = json!({"Name": "newbie", "Password": "pw"});
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/New",
            Some("erin-a"),
            Some(body.clone())
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let created =
        json(send(&fixture, "POST", "/Users/New", Some("Admin-a"), Some(body)).await).await;
    assert_eq!(created["Name"], "newbie");
    assert_eq!(created["HasPassword"], true);
    assert_eq!(created["Policy"]["IsHidden"], true, "Jellyfin's default");
    assert_eq!(created["Policy"]["IsAdministrator"], false);
    let duplicate = send(
        &fixture,
        "POST",
        "/Users/New",
        Some("Admin-a"),
        Some(json!({"Name": "NEWBIE"})),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    assert_eq!(text(duplicate).await, "Error processing request.");
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/New",
            Some("Admin-a"),
            Some(json!({"Name": "bad/name"}))
        )
        .await,
        StatusCode::BAD_REQUEST
    );

    let last_admin = format!("/Users/{}", fixture.admin);
    assert_eq!(
        status(&fixture, "DELETE", &last_admin, Some("Admin-a"), None).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", Some("Admin-a"), None).await,
        StatusCode::OK,
        "a refused delete keeps the tokens"
    );
    let erin = format!("/Users/{}", fixture.erin);
    assert_eq!(
        status(&fixture, "DELETE", &erin, Some("Admin-a"), None).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(&fixture, "DELETE", &erin, Some("Admin-a"), None).await,
        StatusCode::NOT_FOUND
    );
    // The only user left cannot be deleted: 400 (Jellyfin: 500; M1 review, J).
    let users = json(send(&fixture, "GET", "/Users", Some("Admin-a"), None).await).await;
    for user in users.as_array().expect("users") {
        if user["Name"] != "Admin" {
            let path = format!("/Users/{}", user["Id"].as_str().expect("id"));
            assert_eq!(
                status(&fixture, "DELETE", &path, Some("Admin-a"), None).await,
                StatusCode::NO_CONTENT
            );
        }
    }
    let only = send(&fixture, "DELETE", &last_admin, Some("Admin-a"), None).await;
    assert_eq!(only.status(), StatusCode::BAD_REQUEST);
    assert_eq!(text(only).await, "Error processing request.");
}

#[foxden_test_database::test]
async fn policy_updates(pool: PgPool) {
    let fixture = fixture(pool).await;
    let admin_policy = format!("/Users/{}/Policy", fixture.admin);
    let erin_policy = format!("/Users/{}/Policy", fixture.erin);
    let mut policy = json(
        send(
            &fixture,
            "GET",
            &format!("/Users/{}", fixture.erin),
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await["Policy"]
        .clone();

    let mut demote =
        json(send(&fixture, "GET", "/Users/Me", Some("Admin-a"), None).await).await["Policy"]
            .clone();
    demote["IsAdministrator"] = json!(false);
    let refused = send(
        &fixture,
        "POST",
        &admin_policy,
        Some("Admin-a"),
        Some(demote),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        text(refused).await,
        "\"There must be at least one user in the system with administrative access.\""
    );
    assert_eq!(
        status(
            &fixture,
            "POST",
            &erin_policy,
            Some("erin-a"),
            Some(policy.clone())
        )
        .await,
        StatusCode::FORBIDDEN
    );

    policy["LoginAttemptsBeforeLockout"] = json!(0);
    policy["EnableAllDevices"] = json!(false);
    policy["EnabledDevices"] = json!(["phone"]);
    policy["AccessSchedules"] = json!([{"DayOfWeek": "Weekday", "StartHour": 8, "EndHour": 20, "Id": 99, "UserId": Uuid::nil()}]);
    policy["IsDisabled"] = json!(true);
    assert_eq!(
        status(
            &fixture,
            "POST",
            &erin_policy,
            Some("Admin-a"),
            Some(policy.clone())
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        status(&fixture, "GET", "/Users", Some("erin-a"), None).await,
        StatusCode::UNAUTHORIZED,
        "disabling logs out"
    );
    let stored = json(
        send(
            &fixture,
            "GET",
            &format!("/Users/{}", fixture.erin),
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await["Policy"]
        .clone();
    assert_eq!(stored["LoginAttemptsBeforeLockout"], 3, "0 means 3");
    assert_eq!(stored["IsDisabled"], true);
    assert_eq!(stored["EnableAllDevices"], false);
    assert_eq!(stored["EnabledDevices"], json!(["phone"]));
    assert_eq!(stored["AccessSchedules"][0]["DayOfWeek"], "Weekday");
    assert_eq!(stored["AccessSchedules"][0]["EndHour"], 20.0);
    assert_eq!(stored["AccessSchedules"].as_array().map(Vec::len), Some(1));

    // `[Required(AllowEmptyStrings = false)]`: a blank provider would
    // mean the local password, stored or not.
    let mut blank = policy.clone();
    blank["AuthenticationProviderId"] = json!(" ");
    let refused = send(&fixture, "POST", &erin_policy, Some("Admin-a"), Some(blank)).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let problem: Value = serde_json::from_str(&text(refused).await).expect("JSON");
    assert_eq!(
        problem["errors"]["AuthenticationProviderId"][0],
        "The AuthenticationProviderId field is required."
    );
    let mut missing = policy.clone();
    missing
        .as_object_mut()
        .expect("an object")
        .remove("PasswordResetProviderId");
    assert_eq!(
        status(
            &fixture,
            "POST",
            &erin_policy,
            Some("Admin-a"),
            Some(missing)
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    let kept = json(
        send(
            &fixture,
            "GET",
            &format!("/Users/{}", fixture.erin),
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await["Policy"]["AuthenticationProviderId"]
        .clone();
    assert_eq!(
        kept,
        "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider"
    );

    policy["AccessSchedules"] = json!([{"DayOfWeek": "Sunday", "StartHour": 0, "EndHour": 25}]);
    assert_eq!(
        status(
            &fixture,
            "POST",
            &erin_policy,
            Some("Admin-a"),
            Some(policy)
        )
        .await,
        StatusCode::BAD_REQUEST
    );
}

#[foxden_test_database::test]
async fn passwords(pool: PgPool) {
    let fixture = fixture(pool).await;
    let wrong = send(
        &fixture,
        "POST",
        "/Users/Password",
        Some("erin-a"),
        Some(json!({"CurrentPw": "nope", "NewPw": "better"})),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::FORBIDDEN);
    assert_eq!(text(wrong).await, "\"Invalid user or password entered.\"");
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Password",
            Some("erin-a"),
            Some(json!({"CurrentPw": "secret", "NewPw": "better"}))
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await,
        StatusCode::OK,
        "the caller's token stays"
    );
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", Some("erin-b"), None).await,
        StatusCode::UNAUTHORIZED,
        "other devices are logged out"
    );
    let logged_in = send(
        &fixture,
        "POST",
        &format!("/Users/{}/Authenticate?pw=better", fixture.erin),
        Some("none"),
        None,
    )
    .await;
    assert_eq!(
        logged_in.status(),
        StatusCode::OK,
        "the obsolete login by id"
    );

    // Stricter than Jellyfin: a user resets their own password only with
    // the current one.
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Password",
            Some("erin-a"),
            Some(json!({"ResetPassword": true}))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    let other_admin = format!("/Users/{}/Password", fixture.admin);
    assert_eq!(
        status(
            &fixture,
            "POST",
            &other_admin,
            Some("erin-a"),
            Some(json!({"NewPw": "x"}))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    // An administrator resets another user's password without the current one.
    let other = format!("/Users/Password?userId={}", fixture.erin);
    assert_eq!(
        status(
            &fixture,
            "POST",
            &other,
            Some("Admin-a"),
            Some(json!({"ResetPassword": true}))
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let erin = json(
        send(
            &fixture,
            "GET",
            &format!("/Users/{}", fixture.erin),
            Some("Admin-a"),
            None,
        )
        .await,
    )
    .await;
    assert_eq!(erin["HasPassword"], false);
    assert_eq!(
        status(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await,
        StatusCode::UNAUTHORIZED,
        "a reset logs the user out too"
    );
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Password",
            Some("Admin-a"),
            Some(json!({"ResetPassword": true}))
        )
        .await,
        StatusCode::BAD_REQUEST,
        "administrator passwords must not be empty"
    );
    // M1 review, F: an administrator changing their own password must give
    // the current one, with or without `userId`.
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Password",
            Some("Admin-a"),
            Some(json!({"NewPw": "first"}))
        )
        .await,
        StatusCode::NO_CONTENT,
        "no password yet: the empty current password is right"
    );
    let unchecked = send(
        &fixture,
        "POST",
        "/Users/Password",
        Some("Admin-a"),
        Some(json!({"NewPw": "second"})),
    )
    .await;
    assert_eq!(unchecked.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        text(unchecked).await,
        "\"Invalid user or password entered.\""
    );
    // Three wrong passwords from this address so far: the next check
    // waits a second (a success in between does not reset the count).
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Password",
            Some("Admin-a"),
            Some(json!({"CurrentPw": "first", "NewPw": "second"}))
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        status(
            &fixture,
            "POST",
            &format!("/Users/{}/EasyPassword", fixture.erin),
            Some("Admin-a"),
            Some(json!({}))
        )
        .await,
        StatusCode::FORBIDDEN
    );
}

#[foxden_test_database::test]
async fn configuration_and_rename(pool: PgPool) {
    let fixture = fixture(pool).await;
    let mut me = json(send(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await).await;
    let view = Uuid::new_v4();
    me["Configuration"]["OrderedViews"] = json!([view]);
    me["Configuration"]["SubtitleMode"] = json!("Always");
    me["Configuration"]["CastReceiverId"] = json!("not-listed");
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Configuration",
            Some("erin-a"),
            Some(me["Configuration"].clone())
        )
        .await,
        StatusCode::NO_CONTENT
    );
    let other = format!("/Users/Configuration?userId={}", fixture.admin);
    let refused = send(
        &fixture,
        "POST",
        &other,
        Some("erin-a"),
        Some(me["Configuration"].clone()),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        text(refused).await,
        "\"User configuration update not allowed\""
    );

    me["Name"] = json!("Erin2");
    assert_eq!(
        status(&fixture, "POST", "/Users", Some("erin-a"), Some(me.clone())).await,
        StatusCode::NO_CONTENT
    );
    let stored = json(send(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await).await;
    assert_eq!(stored["Name"], "Erin2");
    assert_eq!(stored["Configuration"]["SubtitleMode"], "Always");
    assert_eq!(
        stored["Configuration"]["OrderedViews"],
        json!([view.simple().to_string()])
    );
    assert!(stored["Configuration"]["CastReceiverId"] != "not-listed");

    me["Name"] = json!("ERIN2");
    assert_eq!(
        status(
            &fixture,
            "POST",
            &format!("/Users/{}", fixture.erin),
            Some("erin-a"),
            Some(me.clone())
        )
        .await,
        StatusCode::BAD_REQUEST,
        "a rename must change more than case"
    );
    me["Name"] = json!("admin");
    assert_eq!(
        status(&fixture, "POST", "/Users", Some("erin-a"), Some(me.clone())).await,
        StatusCode::BAD_REQUEST,
        "taken"
    );
    // M1 review, J: no Configuration is a 400 before anything changes.
    let mut no_config = me;
    no_config["Name"] = json!("Erin3");
    no_config
        .as_object_mut()
        .expect("object")
        .remove("Configuration");
    assert_eq!(
        status(&fixture, "POST", "/Users", Some("erin-a"), Some(no_config)).await,
        StatusCode::BAD_REQUEST
    );
    let unchanged = json(send(&fixture, "GET", "/Users/Me", Some("erin-a"), None).await).await;
    assert_eq!(unchanged["Name"], "Erin2", "not renamed");

    sqlx::query("UPDATE users SET enable_user_preference_access = false WHERE id = $1")
        .bind(fixture.erin)
        .execute(&fixture.pool)
        .await
        .expect("preference access");
    let config = json!({"SubtitleMode": "None"});
    assert_eq!(
        status(
            &fixture,
            "POST",
            "/Users/Configuration",
            Some("erin-a"),
            Some(config.clone())
        )
        .await,
        StatusCode::FORBIDDEN,
        "users without preference access cannot change their own"
    );
    let for_erin = format!("/Users/Configuration?userId={}", fixture.erin);
    assert_eq!(
        status(&fixture, "POST", &for_erin, Some("Admin-a"), Some(config)).await,
        StatusCode::NO_CONTENT,
        "administrators can"
    );
}
