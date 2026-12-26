//! Guest links (P21.5): a member makes a link, a guest comes in under a
//! name, joins the group over its own socket, reaches the queue's item
//! and nothing else, and is put out when the link is revoked.

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use uuid::Uuid;

use crate::sync_play;
use crate::web_socket;
use crate::web_socket::Fixture;

/// `method uri` with `token` (if any) and a JSON body: status and JSON.
async fn call(
    f: &Fixture,
    method: Method,
    token: Option<&str>,
    uri: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(
            header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{token}\""),
        );
    }
    let body = match body {
        Some(body) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = f
        .app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[foxden_test_database::test]
async fn a_guest_reaches_only_its_group(pool: PgPool) {
    let f = web_socket::fixture(pool.clone()).await;
    tokio::spawn(foxden_api::run_sync_play(
        f.state.clone(),
        CancellationToken::new(),
    ));
    let heat = sync_play::movie(&f).await;
    let mut admin = sync_play::open(&f, "admin").await;
    let (status, group) = sync_play::post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": "film"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let queue = json!({"PlayingQueue": [heat], "PlayingItemPosition": 0, "StartPositionTicks": 0});
    sync_play::post(&f, "admin-token", "/SyncPlay/SetNewQueue", &queue).await;

    let admin_token = Some("admin-token");
    let (status, link) = call(
        &f,
        Method::POST,
        admin_token,
        "/foxden/SyncPlay/GuestLinks",
        Some(&json!({"MaxGuests": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{link}");
    assert_eq!(link["Control"], false, "watch-only by default");
    let code = link["Code"].as_str().expect("a code").to_owned();

    let (status, seen) = call(
        &f,
        Method::GET,
        None,
        &format!("/foxden/SyncPlay/GuestLinks/{code}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        seen,
        json!({"GroupName": "film", "Control": false, "IsFull": false})
    );
    let come_in = format!("/foxden/SyncPlay/GuestLinks/{code}/Guests");
    let (status, access) = call(
        &f,
        Method::POST,
        None,
        &come_in,
        Some(&json!({"Name": " Gus "})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{access}");
    let (status, _) = call(
        &f,
        Method::POST,
        None,
        &come_in,
        Some(&json!({"Name": "Ann"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "one guest at most");
    let (status, _) = call(
        &f,
        Method::POST,
        None,
        &come_in,
        Some(&json!({"Name": "ada\u{202E}tseug"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no control characters");
    let token = access["AccessToken"].as_str().expect("a token").to_owned();
    let guest = Some(token.as_str());

    // The queue's item and its streams; nothing else.
    let other = Uuid::new_v4().simple().to_string();
    for (method, uri, expected) in [
        (Method::GET, format!("/Items/{heat}"), StatusCode::OK),
        (Method::GET, format!("/Items?Ids={heat}"), StatusCode::OK),
        (
            Method::GET,
            format!("/Items/{other}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Items?Ids={heat},{other}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            "/Items?Recursive=true".to_owned(),
            StatusCode::FORBIDDEN,
        ),
        (Method::GET, "/Users/Me".to_owned(), StatusCode::FORBIDDEN),
        (Method::GET, "/Sessions".to_owned(), StatusCode::FORBIDDEN),
        (
            Method::GET,
            "/SyncPlay/List".to_owned(),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::POST,
            "/SyncPlay/Pause".to_owned(),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::POST,
            "/Sessions/Playing".to_owned(),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            "/foxden/SyncPlay/GuestLinks".to_owned(),
            StatusCode::FORBIDDEN,
        ),
        (Method::GET, "/GetUtcTime".to_owned(), StatusCode::OK),
        // Ways around the queue check (security review, 2026-12-13).
        (
            Method::GET,
            format!("/Items?Ids={heat},{heat}&Ids={heat},{heat}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Videos/{heat}/Trickplay/320/tiles.m3u8?mediaSourceId={other}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Videos/{heat}/Trickplay/320/0.jpg?mediaSourceId={other}"),
            StatusCode::FORBIDDEN,
        ),
        // The subtitle routes read `itemId` over the path's item
        // (audit, 2026-12-22).
        (
            Method::GET,
            format!("/Videos/{heat}/{other}/Subtitles/0/Stream.vtt?itemId={other}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Items/{heat}?userId={other}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Users/{other}/Items/{heat}"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Videos/{heat}/hls/x/stream.m3u8"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::GET,
            format!("/Audio/{heat}/hls/x/stream.mp3"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::DELETE,
            "/Videos/ActiveEncodings?deviceId=someone-else&playSessionId=x".to_owned(),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let (status, _) = call(&f, method.clone(), guest, &uri, None).await;
        assert_eq!(status, expected, "{method} {uri}");
    }
    // What the guest's own player asks passes the gate.
    let device = access["DeviceId"].as_str().expect("a device");
    for (method, uri, expected) in [
        (
            Method::GET,
            format!("/Videos/{heat}/Trickplay/320/tiles.m3u8?mediaSourceId={heat}"),
            StatusCode::NOT_FOUND,
        ),
        (
            Method::DELETE,
            format!("/Videos/ActiveEncodings?deviceId={device}&playSessionId=x"),
            StatusCode::NO_CONTENT,
        ),
    ] {
        let (status, _) = call(&f, method.clone(), guest, &uri, None).await;
        assert_eq!(status, expected, "{method} {uri}");
    }
    let (status, info) = call(
        &f,
        Method::POST,
        guest,
        &format!("/Items/{heat}/PlaybackInfo"),
        Some(&json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");

    // The guest's socket and join; the group hears a guest.
    let mut socket = web_socket::connect(&f, &format!("?api_key={token}")).await;
    let first = web_socket::next_json(&mut socket).await;
    assert_eq!(first["MessageType"], "ForceKeepAlive", "bound: {first}");
    let (status, _) = call(
        &f,
        Method::POST,
        guest,
        "/SyncPlay/Join",
        Some(&json!({"GroupId": group["GroupId"]})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        sync_play::next_sync_play(&mut socket).await.0,
        "GroupJoined"
    );
    let mut joined = None;
    while joined.is_none() {
        let (kind, data) = sync_play::next_sync_play(&mut admin).await;
        if kind == "UserJoined" {
            joined = Some(data);
        }
    }
    assert_eq!(joined, Some(json!("Gus (guest)")));

    // Its session has no user: it is not shown as the link's creator.
    let (_, sessions) = call(&f, Method::GET, admin_token, "/Sessions", None).await;
    let sessions = sessions.as_array().expect("sessions");
    let guest_session = sessions
        .iter()
        .find(|session| session["DeviceName"] == "Gus")
        .expect("the guest's session");
    assert!(
        guest_session["UserId"].is_null()
            || guest_session["UserId"] == "00000000000000000000000000000000",
        "{guest_session}"
    );

    // Revoked: the guest leaves the group and its token is unknown.
    let (status, _) = call(
        &f,
        Method::DELETE,
        admin_token,
        &format!("/foxden/SyncPlay/GuestLinks/{code}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let mut left = false;
    while !left {
        left = sync_play::next_sync_play(&mut socket).await.0 == "GroupLeft";
    }
    let (status, _) = call(&f, Method::GET, guest, &format!("/Items/{heat}"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A link letting guests control: they may pause, not queue.
    let (_, link) = call(
        &f,
        Method::POST,
        admin_token,
        "/foxden/SyncPlay/GuestLinks",
        Some(&json!({"Control": true, "MaxGuests": 0})),
    )
    .await;
    assert_eq!(
        link["MaxGuests"],
        Value::Null,
        "no limit given (the ceiling applies)"
    );
    let come_in = format!(
        "/foxden/SyncPlay/GuestLinks/{}/Guests",
        link["Code"].as_str().expect("a code")
    );
    let (_, access) = call(
        &f,
        Method::POST,
        None,
        &come_in,
        Some(&json!({"Name": "Ann"})),
    )
    .await;
    let guest = access["AccessToken"].as_str();
    let (status, _) = call(&f, Method::POST, guest, "/SyncPlay/Pause", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &f,
        Method::POST,
        guest,
        "/SyncPlay/SetNewQueue",
        Some(&queue),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// The codes of a list of links.
fn codes(listed: &Value) -> Vec<&str> {
    listed
        .as_array()
        .expect("links")
        .iter()
        .filter_map(|link| link["Code"].as_str())
        .collect()
}

#[foxden_test_database::test]
async fn links_and_guests_are_shown_only_to_whom_they_concern(pool: PgPool) {
    let f = web_socket::fixture(pool.clone()).await;
    tokio::spawn(foxden_api::run_sync_play(
        f.state.clone(),
        CancellationToken::new(),
    ));
    sync_play::add_user(&f, &pool, "erin").await;
    sync_play::add_user(&f, &pool, "kim").await;
    let _admin = sync_play::open(&f, "admin").await;
    let _erin = sync_play::open(&f, "erin").await;
    let (status, group) = sync_play::post(
        &f,
        "admin-token",
        "/SyncPlay/New",
        &json!({"GroupName": "film"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let join = json!({"GroupId": group["GroupId"]});
    let (status, _) = sync_play::post(&f, "erin-token", "/SyncPlay/Join", &join).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // A link's code lets guests in with its creator's access: only the
    // creator (and administrators) see it.
    let links = "/foxden/SyncPlay/GuestLinks";
    let body = json!({"MaxGuests": 1});
    let (status, admins) = call(&f, Method::POST, Some("admin-token"), links, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{admins}");
    let (status, erins) = call(&f, Method::POST, Some("erin-token"), links, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{erins}");
    let admins_code = admins["Code"].as_str().expect("a code");
    let erins_code = erins["Code"].as_str().expect("a code");
    let (_, listed) = call(&f, Method::GET, Some("erin-token"), links, None).await;
    assert_eq!(codes(&listed), [erins_code], "erin's own link only");
    let (_, listed) = call(&f, Method::GET, Some("admin-token"), links, None).await;
    let mut all = codes(&listed);
    all.sort_unstable();
    let mut expected = vec![admins_code, erins_code];
    expected.sort_unstable();
    assert_eq!(all, expected, "an administrator sees every link");

    // A guest through the administrator's link joins the group.
    let come_in = format!("{links}/{admins_code}/Guests");
    let (status, access) = call(
        &f,
        Method::POST,
        None,
        &come_in,
        Some(&json!({"Name": "Gus"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{access}");
    let token = access["AccessToken"].as_str().expect("a token").to_owned();
    let mut socket = web_socket::connect(&f, &format!("?api_key={token}")).await;
    let first = web_socket::next_json(&mut socket).await;
    assert_eq!(first["MessageType"], "ForceKeepAlive", "bound: {first}");
    let (status, _) = call(
        &f,
        Method::POST,
        Some(&token),
        "/SyncPlay/Join",
        Some(&join),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        sync_play::next_sync_play(&mut socket).await.0,
        "GroupJoined"
    );

    // Its session: shown to the group's users and administrators, not to
    // another user; controlled by the group's users only.
    let guest_session = |sessions: &Value| -> Option<String> {
        sessions
            .as_array()
            .expect("sessions")
            .iter()
            .find(|session| session["DeviceName"] == "Gus")
            .and_then(|session| session["Id"].as_str())
            .map(str::to_owned)
    };
    let (_, sessions) = call(&f, Method::GET, Some("admin-token"), "/Sessions", None).await;
    let guest_id = guest_session(&sessions).expect("the administrator sees it");
    let (_, sessions) = call(&f, Method::GET, Some("erin-token"), "/Sessions", None).await;
    assert_eq!(
        guest_session(&sessions).as_deref(),
        Some(guest_id.as_str()),
        "erin shares the group"
    );
    let (_, sessions) = call(&f, Method::GET, Some("kim-token"), "/Sessions", None).await;
    assert_eq!(guest_session(&sessions), None, "kim is not in the group");
    let message = format!("/Sessions/{guest_id}/Message");
    let text = json!({"Text": "Hi"});
    for (token, expected) in [
        ("kim-token", StatusCode::FORBIDDEN),
        ("erin-token", StatusCode::NO_CONTENT),
    ] {
        let (status, _) = call(&f, Method::POST, Some(token), &message, Some(&text)).await;
        assert_eq!(status, expected, "{token}");
    }
}
