//! Requests against the fixture's app.

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::UserItemDataDto;
use serde_json::Value;
use tower::ServiceExt;

use super::Fixture;

pub async fn get(fixture: &Fixture, token: &str, uri: &str) -> (StatusCode, String) {
    send(fixture, Method::GET, token, uri, None).await
}

pub async fn post(fixture: &Fixture, token: &str, uri: &str, body: &Value) -> (StatusCode, String) {
    send(fixture, Method::POST, token, uri, Some(body)).await
}

pub async fn send(
    fixture: &Fixture,
    method: Method,
    token: &str,
    uri: &str,
    json: Option<&Value>,
) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri).header(
        header::AUTHORIZATION,
        format!("MediaBrowser Token=\"{token}\""),
    );
    let body = match json {
        Some(json) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let request = builder.body(body).expect("request");
    let response: Response = fixture
        .app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible");
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, String::from_utf8(bytes.to_vec()).expect("UTF-8"))
}

/// The result of a 200 list, checked against the wire model.
pub async fn list(fixture: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = get(fixture, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<BaseItemDtoQueryResult>(&body).expect("a BaseItemDtoQueryResult");
    serde_json::from_str(&body).expect("JSON")
}

pub fn names(result: &Value) -> Vec<&str> {
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["Name"].as_str().expect("name"))
        .collect()
}

/// A 200 user data response, checked against the wire model.
pub async fn user_data(fixture: &Fixture, token: &str, uri: &str, update: Option<&Value>) -> Value {
    let (status, body) = match update {
        Some(update) => post(fixture, token, uri, update).await,
        None => get(fixture, token, uri).await,
    };
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<UserItemDataDto>(&body).expect("a UserItemDataDto");
    serde_json::from_str(&body).expect("JSON")
}
