//! Live TV and plugin channels answer as a Jellyfin with nothing set up
//! (ADR 0030).

use axum::http::Method;
use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use crate::common;

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn live_tv_reads_are_empty(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "erin-token", "/LiveTv/Info").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_of(&body),
        json!({"EnabledUsers": [], "IsEnabled": true, "Services": [{
            "HasUpdateAvailable": false, "IsVisible": false, "Name": "Emby",
            "Status": "Ok", "Tuners": []}]}),
        "the built-in service, no user enabled"
    );
    let empty_from = |start: i64| json!({"Items": [], "StartIndex": start, "TotalRecordCount": 0});
    for (uri, expected) in [
        ("/LiveTv/Channels?startIndex=5", empty_from(5)),
        ("/LiveTv/Recordings", empty_from(0)),
        ("/LiveTv/Recordings/Folders", empty_from(0)),
        ("/LiveTv/Programs/Recommended?startIndex=2", empty_from(2)),
        ("/LiveTv/Timers", empty_from(0)),
        ("/LiveTv/SeriesTimers", empty_from(0)),
        ("/LiveTv/TunerHosts/Types", json!([])),
        ("/Channels?startIndex=1", empty_from(1)),
        ("/Channels/Features", json!([])),
        ("/Channels/Items/Latest", empty_from(0)),
    ] {
        let (status, body) = common::get(&f, "erin-token", uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(json_of(&body), expected, "{uri}");
    }
    let (status, body) = common::post(
        &f,
        "erin-token",
        "/LiveTv/Programs",
        &json!({"StartIndex": 3}),
    )
    .await;
    assert_eq!((status, json_of(&body)), (StatusCode::OK, empty_from(3)));
    let id = "00112233445566778899aabbccddeeff";
    for (uri, expected) in [
        (format!("/LiveTv/Channels/{id}"), StatusCode::NOT_FOUND),
        (format!("/LiveTv/Recordings/{id}"), StatusCode::NOT_FOUND),
        ("/LiveTv/Channels/nope".to_owned(), StatusCode::BAD_REQUEST),
        (format!("/LiveTv/Programs/{id}"), StatusCode::BAD_REQUEST),
        ("/LiveTv/Timers/abc".to_owned(), StatusCode::NO_CONTENT),
        ("/LiveTv/SeriesTimers/abc".to_owned(), StatusCode::NOT_FOUND),
        (format!("/Channels/{id}/Items"), StatusCode::BAD_REQUEST),
        (
            "/LiveTv/ListingProviders/Lineups?type=xmltv".to_owned(),
            StatusCode::NOT_FOUND,
        ),
    ] {
        let (status, _) = common::get(&f, "erin-token", &uri).await;
        assert_eq!(status, expected, "{uri}");
    }
    let (_, body) = common::get(&f, "erin-token", "/LiveTv/Timers/Defaults").await;
    let defaults = json_of(&body);
    assert_eq!(defaults["DayPattern"], "Daily", "{defaults}");
    assert_eq!(defaults["ServiceName"], "Emby");
    assert_eq!(defaults["RecordAnyTime"], true);
    let (_, body) = common::get(&f, "erin-token", "/LiveTv/GuideInfo").await;
    let guide = json_of(&body);
    let start: chrono::DateTime<chrono::Utc> = guide["StartDate"]
        .as_str()
        .expect("start")
        .parse()
        .expect("date");
    let end: chrono::DateTime<chrono::Utc> = guide["EndDate"]
        .as_str()
        .expect("end")
        .parse()
        .expect("date");
    assert_eq!((end - start).num_days(), 7, "seven guide days by default");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn live_tv_setup_is_refused(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    // Live TV management is a permission of its own, even for administrators.
    sqlx::query("UPDATE users SET enable_live_tv_management = true WHERE username = 'admin'")
        .execute(&pool)
        .await
        .expect("grants");
    let (status, _) =
        common::send(&f, Method::DELETE, "erin-token", "/LiveTv/Timers/x", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "Live TV management");
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/LiveTv/TunerHosts",
        &json!({"Type": "m3u"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators");
    for (method, uri, body, expected) in [
        (
            Method::POST,
            "/LiveTv/TunerHosts",
            Some(json!({"Type": "m3u", "Url": "x"})),
            StatusCode::NOT_FOUND,
        ),
        (
            Method::POST,
            "/LiveTv/ListingProviders",
            Some(json!({"Type": "xmltv"})),
            StatusCode::NOT_FOUND,
        ),
        (
            Method::POST,
            "/LiveTv/Timers",
            Some(json!({"ProgramId": "1"})),
            StatusCode::BAD_REQUEST,
        ),
        (
            Method::POST,
            "/LiveTv/SeriesTimers/abc",
            Some(json!({})),
            StatusCode::NOT_FOUND,
        ),
        (
            Method::DELETE,
            "/LiveTv/Timers/abc",
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::DELETE,
            "/LiveTv/Recordings/00112233445566778899aabbccddeeff",
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/LiveTv/ChannelMappingOptions?providerId=x",
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::GET,
            "/LiveTv/ListingProviders/SchedulesDirect/Countries",
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            Method::POST,
            "/LiveTv/Tuners/nope_1/Reset",
            None,
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, text) =
            common::send(&f, method.clone(), "admin-token", uri, body.as_ref()).await;
        assert_eq!(status, expected, "{method} {uri}: {text}");
    }
    let service = jf_core::md5_guid("Jellyfin.LiveTv.DefaultLiveTvService").simple();
    let uri = format!("/LiveTv/Tuners/{service}_tuner1/Reset");
    let (status, _) = common::send(&f, Method::POST, "admin-token", &uri, None).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the built-in service's reset does nothing"
    );
    let (_, body) = common::get(&f, "admin-token", "/LiveTv/Tuners/Discover").await;
    assert_eq!(body, "[]");

    let stored =
        json!({"TunerHosts": [{"Id": "AbC", "Type": "m3u"}, {"Id": "keep", "Type": "m3u"}]});
    let (status, _) =
        common::post(&f, "admin-token", "/System/Configuration/livetv", &stored).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        "/LiveTv/TunerHosts?id=abc",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = common::get(&f, "admin-token", "/System/Configuration/livetv").await;
    let hosts: Vec<Value> = json_of(&body)["TunerHosts"]
        .as_array()
        .expect("hosts")
        .clone();
    assert_eq!(hosts.len(), 1, "only the matching id went: {hosts:?}");
    assert_eq!(hosts[0]["Id"], "keep");
}
