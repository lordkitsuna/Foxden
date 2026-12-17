//! `/foxden/Users/{userId}/EqualizerProfiles` (P23.8p): profiles added,
//! imported from AutoEQ's `ParametricEq.txt`, replaced and deleted, each
//! user's own.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

const AUTOEQ: &str = "Preamp: -6.2 dB\n\
    Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
    Filter 2: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53\n\
    Filter 3: OFF PK Fc 900 Hz Gain 2 dB Q 1\n";

#[foxden_test_database::test]
async fn profiles_are_each_users_own(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let list = format!("/foxden/Users/{}/EqualizerProfiles", admin.simple());
    let body = json!({"Name": " Headphones ", "Text": AUTOEQ});
    let (status, answer) = common::post(&f, "admin-token", &format!("{list}/Import"), &body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let imported: Value = serde_json::from_str(&answer).expect("JSON");
    assert_eq!(imported["Name"], "Headphones");
    assert_eq!(imported["Preamp"], -6.2);
    assert_eq!(
        imported["Filters"].as_array().map(Vec::len),
        Some(2),
        "OFF skipped"
    );
    assert_eq!(
        imported["Filters"][0],
        json!({"Type": "LowShelf", "Frequency": 105.0, "Gain": 5.5, "Q": 0.7})
    );
    let id = imported["Id"].as_str().expect("an id").to_owned();

    let bad = json!({"Name": "Odd", "Text": "Preamp: -1 dB\nFilter 1: ON BP Fc 100 Hz Q 1"});
    let (status, answer) = common::post(&f, "admin-token", &format!("{list}/Import"), &bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        answer.contains("line 2: filter type not supported: BP"),
        "{answer}"
    );

    let speakers = json!({
        "Name": "Speakers",
        "Preamp": -2.0,
        "Filters": [{"Type": "HighPass", "Frequency": 40.0, "Gain": 6.0, "Q": 0.71}],
    });
    let (status, answer) = common::post(&f, "admin-token", &list, &speakers).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let added: Value = serde_json::from_str(&answer).expect("JSON");
    assert_eq!(added["Filters"][0]["Gain"], 0.0, "a pass has no gain");
    let loud = json!({"Name": "Loud", "Filters": [{"Type": "Peak", "Frequency": 1000.0, "Gain": 40.0, "Q": 1.0}]});
    let (status, answer) = common::post(&f, "admin-token", &list, &loud).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer.contains("filter 1: the gain"), "{answer}");
    let (status, _) = common::post(&f, "admin-token", &list, &json!({"Name": " "})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no name");

    let one = format!("{list}/{id}");
    let renamed = json!({"Name": "Earbuds", "Preamp": -1.0, "Filters": []});
    let (status, _) = common::post(&f, "admin-token", &one, &renamed).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, answer) = common::get(&f, "admin-token", &list).await;
    let listed: Value = serde_json::from_str(&answer).expect("JSON");
    let names: Vec<&str> = listed
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|profile| profile["Name"].as_str())
        .collect();
    assert_eq!(names, ["Earbuds", "Speakers"], "by name");

    let (status, _) = common::get(&f, "erin-token", &list).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another user's");
    let erins = format!("/foxden/Users/{}/EqualizerProfiles/{id}", erin.simple());
    let (status, _) = common::send(&f, Method::DELETE, "erin-token", &erins, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not hers to delete");
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &one, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "gone");
}
