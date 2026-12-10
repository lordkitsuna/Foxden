//! P19.2d: plugins register themselves (`/rs/Plugins`, with an API key)
//! and Jellyfin's `/Plugins` answers from the registrations (ADR 0061).

use crate::common;

use axum::body;
use axum::body::Body;
use axum::http::Method;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

const ID: &str = "5c1e2a5d0b8f4f9a9d1e3b7c6a2f8e41";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really the rest";

fn registration(version: &str) -> Value {
    json!({
        "Id": ID,
        "Name": "Chat notifier",
        "Version": version,
        "Description": "Posts to chat",
        "Owner": "someone",
        "Category": "Notifications",
        "Settings": [
            {"Name": "Url", "Type": "String", "Label": "Chat address"},
            {"Name": "Retries", "Type": "Integer", "Minimum": 0, "Maximum": 5, "Default": 2},
            {"Name": "Token", "Type": "String", "Secret": true},
        ],
    })
}

/// Registers with the API key; the answer.
async fn register(f: &Fixture, body: &Value) -> Value {
    let (status, text) = common::post(f, "key-token", "/rs/Plugins", body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    serde_json::from_str(&text).expect("JSON")
}

/// The types of the plugin events published so far.
fn plugin_events(f: &Fixture) -> Vec<String> {
    let mut types = Vec::new();
    for record in f.events.subscribe(Some(0)).backlog {
        let event = serde_json::to_value(record.as_ref()).expect("serializes");
        let kind = event["Type"].as_str().unwrap_or_default();
        if kind.starts_with("Plugin") {
            assert_eq!(event["Data"]["Id"], ID, "{event}");
            types.push(kind.to_owned());
        }
    }
    types
}

async fn json(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, text) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {text}");
    serde_json::from_str(&text).expect("JSON")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn plugins_register_and_are_listed_as_jellyfin_lists_them(pool: PgPool) {
    let f = common::fixture(pool).await;
    let first = register(&f, &registration("1.0.0")).await;
    assert_eq!(first["Enabled"], true, "{first}");
    assert_eq!(first["Settings"][1]["Default"], 2, "{first}");
    register(&f, &registration("1.0.0")).await;
    register(&f, &registration("1.1.0")).await;
    assert_eq!(
        plugin_events(&f),
        ["PluginInstalled", "PluginUpdated"],
        "the same version again is quiet"
    );

    let plugins = json(&f, "admin-token", "/Plugins").await;
    assert_eq!(
        plugins,
        json!([{
            "CanUninstall": true,
            "Description": "Posts to chat",
            "HasImage": false,
            "Id": ID,
            "Name": "Chat notifier",
            "Status": "Active",
            "Version": "1.1.0",
        }])
    );
    let again = register(&f, &registration("01.1.0")).await;
    assert_eq!(again["Version"], "1.1.0", "as .NET writes it back");
    let listed = json(&f, "admin-token", "/rs/Plugins").await;
    assert_eq!(
        listed[0]["Settings"][0]["Label"], "Chat address",
        "{listed}"
    );
    let one = json(&f, "key-token", &format!("/rs/Plugins/{ID}")).await;
    assert_eq!(one["Owner"], "someone", "{one}");

    let manifest = common::post(
        &f,
        "admin-token",
        &format!("/Plugins/{ID}/Manifest"),
        &json!({}),
    )
    .await;
    assert_eq!(manifest.0, StatusCode::OK);
    let manifest: Value = serde_json::from_str(&manifest.1).expect("JSON");
    assert_eq!(manifest["guid"], ID, "{manifest}");
    assert_eq!(manifest["category"], "Notifications", "{manifest}");
    assert_eq!(manifest["status"], "Active", "{manifest}");
    assert_eq!(manifest["targetAbi"], "10.11.11.0", "{manifest}");

    let bad = json!({
        "Id": "00000000000000000000000000000000",
        "Name": " ",
        "Version": "1",
        "Settings": [{"Name": "a b", "Type": "String"}],
    });
    let (status, text) = common::post(&f, "key-token", "/rs/Plugins", &bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for field in ["Id", "Name", "Version", "\\\"a b\\\""] {
        assert!(text.contains(field), "{field} named: {text}");
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn configuration_follows_the_schema(pool: PgPool) {
    let f = common::fixture(pool).await;
    register(&f, &registration("1.0")).await;
    let path = format!("/Plugins/{ID}/Configuration");
    let defaults = json(&f, "admin-token", &path).await;
    assert_eq!(defaults, json!({"Url": "", "Retries": 2, "Token": ""}));

    let posted = json!({"Url": "https://chat.example", "Retries": 4, "Token": "t", "Unknown": 1});
    let (status, text) = common::post(&f, "admin-token", &path, &posted).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{text}");
    let (status, _) = common::post(&f, "admin-token", &path, &posted).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the same again");
    let saved = json(&f, "key-token", &path).await;
    assert_eq!(
        saved,
        json!({"Url": "https://chat.example", "Retries": 4, "Token": "t"}),
        "the plugin reads it"
    );
    assert_eq!(
        plugin_events(&f),
        ["PluginInstalled", "PluginConfigurationChanged"],
        "an unchanged save is quiet"
    );
    for not_an_object in [json!(null), json!([1])] {
        let (status, _) = common::post(&f, "admin-token", &path, &not_an_object).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{not_an_object}");
    }

    let (status, text) =
        common::post(&f, "admin-token", &path, &json!({"Retries": 9, "Url": 1})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("Retries") && text.contains("Url"), "{text}");

    let mut narrower = registration("1.1");
    narrower["Settings"][1]["Maximum"] = json!(3);
    register(&f, &narrower).await;
    let read = json(&f, "admin-token", &path).await;
    assert_eq!(
        read["Retries"], 2,
        "a value the new schema refuses falls back to the default"
    );
    assert_eq!(read["Url"], "https://chat.example", "the others stay");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn plugins_are_enabled_disabled_imaged_and_uninstalled(pool: PgPool) {
    let f = common::fixture(pool).await;
    register(&f, &registration("1.2.0")).await;
    let disable = format!("/Plugins/{ID}/1.2.0/Disable");
    for _ in 0..2 {
        let (status, _) = common::post(&f, "admin-token", &disable, &json!({})).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let plugins = json(&f, "admin-token", "/Plugins").await;
    assert_eq!(plugins[0]["Status"], "Disabled");
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/Plugins/{ID}/1.2/Enable"),
        &json!({}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "1.2 is not 1.2.0, as .NET compares versions"
    );
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/Plugins/{ID}/one/Enable"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/Plugins/{ID}/1.2.0/Enable"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let again = register(&f, &registration("1.2.0")).await;
    assert_eq!(again["Enabled"], true);

    let image = format!("/Plugins/{ID}/1.2.0/Image");
    let (status, _) = common::get(&f, "", &image).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "none yet");
    assert_eq!(
        upload(&f, "image/jpeg", PNG).await,
        StatusCode::BAD_REQUEST,
        "not what it claims"
    );
    assert_eq!(upload(&f, "image/png", PNG).await, StatusCode::NO_CONTENT);
    let request = Request::get(&image).body(Body::empty()).expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.status(), StatusCode::OK, "anyone may ask");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment"
    );
    let tag = response.headers()[header::ETAG].clone();
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let request = Request::get(&image)
        .header(header::IF_NONE_MATCH, tag)
        .body(Body::empty())
        .expect("request");
    let revalidated = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(
        revalidated.status(),
        StatusCode::NOT_MODIFIED,
        "revalidated"
    );
    assert_eq!(&bytes[..], PNG);
    assert_eq!(
        json(&f, "admin-token", "/Plugins").await[0]["HasImage"],
        true
    );

    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Plugins/{ID}/1.2.0"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(json(&f, "admin-token", "/Plugins").await, json!([]));
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Plugins/{ID}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "forgotten");
    assert_eq!(
        plugin_events(&f),
        [
            "PluginInstalled",
            "PluginDisabled",
            "PluginEnabled",
            "PluginUninstalled"
        ]
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn plugins_are_for_administrators(pool: PgPool) {
    let f = common::fixture(pool).await;
    register(&f, &registration("1.0")).await;
    let (status, _) = common::post(&f, "erin-token", "/rs/Plugins", &registration("1.0")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for path in [
        "/Plugins",
        "/rs/Plugins",
        &format!("/Plugins/{ID}/Configuration"),
    ] {
        let (status, _) = common::get(&f, "erin-token", path).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (status, _) = common::post(
        &f,
        "erin-token",
        &format!("/Plugins/{ID}/1.0/Disable"),
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unknown = "/Plugins/00000000000000000000000000000001/Configuration";
    let (status, _) = common::get(&f, "admin-token", unknown).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::get(&f, "admin-token", "/Plugins/not-an-id/Configuration").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

async fn upload(f: &Fixture, content_type: &str, bytes: &[u8]) -> StatusCode {
    let request = Request::post(format!("/rs/Plugins/{ID}/Image"))
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"key-token\"")
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(bytes.to_vec()))
        .expect("request");
    f.app
        .clone()
        .oneshot(request)
        .await
        .expect("infallible")
        .status()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn packages_are_the_registered_plugins(pool: PgPool) {
    let f = common::fixture(pool).await;
    assert_eq!(json(&f, "admin-token", "/Packages").await, json!([]));
    register(&f, &registration("1.2.0")).await;
    let packages = json(&f, "admin-token", "/Packages").await;
    let package = &packages[0];
    assert_eq!(package["guid"], ID, "{package}");
    assert_eq!(package["name"], "Chat notifier");
    assert_eq!(package["category"], "Notifications");
    assert_eq!(package["versions"][0]["version"], "1.2.0");
    assert_eq!(package["versions"][0]["VersionNumber"], "1.2.0");
    assert_eq!(package["versions"][0]["targetAbi"], "10.11.11.0");
    assert_eq!(
        package["versions"][0]["repositoryName"],
        "Registered plugins"
    );
    assert_eq!(package["versions"][0]["repositoryUrl"], "");
    assert!(package["versions"][0]["timestamp"].is_string(), "{package}");
    assert!(package.get("imageUrl").is_none(), "{package}");
    let by_name = json(&f, "admin-token", "/Packages/chat%20NOTIFIER").await;
    assert_eq!(by_name["guid"], ID, "names match in any case");
    let path = format!("/Packages/other?assemblyGuid={ID}");
    assert_eq!(
        json(&f, "admin-token", &path).await["guid"],
        ID,
        "the GUID wins"
    );
    let (status, _) = common::get(&f, "admin-token", "/Packages/other").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = common::get(&f, "admin-token", "/Packages/x?assemblyGuid=nope").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let installs = [
        (
            "/Packages/Installed/Chat%20notifier",
            StatusCode::NO_CONTENT,
        ),
        (
            "/Packages/Installed/Chat%20notifier?version=1.2.0",
            StatusCode::NO_CONTENT,
        ),
        (
            "/Packages/Installed/Chat%20notifier?version=2.0",
            StatusCode::NOT_FOUND,
        ),
        (
            "/Packages/Installed/Chat%20notifier?repositoryUrl=https%3A%2F%2Frepo.example",
            StatusCode::NOT_FOUND,
        ),
        (
            "/Packages/Installed/Something%20else",
            StatusCode::NOT_FOUND,
        ),
        (
            "/Packages/Installed/CHAT%20NOTIFIER",
            StatusCode::NO_CONTENT,
        ),
        (
            "/Packages/Installed/Chat%20notifier?version=one",
            StatusCode::BAD_REQUEST,
        ),
        (
            "/Packages/Installed/Chat%20notifier?assemblyGuid=00000000000000000000000000000000",
            StatusCode::NO_CONTENT,
        ),
    ];
    for (path, expected) in installs {
        let (status, _) = common::post(&f, "admin-token", path, &json!({})).await;
        assert_eq!(status, expected, "{path}");
    }
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        &format!("/Packages/Installing/{ID}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::send(
        &f,
        Method::DELETE,
        "admin-token",
        "/Packages/Installing/nope",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let repositories =
        json!([{"Name": "Mine", "Url": "https://repo.example/manifest.json", "Enabled": true}]);
    let (status, _) = common::post(&f, "admin-token", "/Repositories", &repositories).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        json(&f, "admin-token", "/Repositories").await,
        repositories,
        "kept"
    );
    let unsaid = json!([{"Name": "Other", "Url": "https://other.example/manifest.json"}]);
    let (status, _) = common::post(&f, "admin-token", "/Repositories", &unsaid).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let kept = json(&f, "admin-token", "/Repositories").await;
    assert_eq!(kept[0]["Enabled"], true, "enabled unless said: {kept}");
    for bad in [json!(null), json!({"Name": "x"})] {
        let (status, _) = common::post(&f, "admin-token", "/Repositories", &bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, _) = common::get(&f, "erin-token", "/Repositories").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = common::get(&f, "erin-token", "/Packages").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn plugins_with_settings_get_a_page_for_jellyfin_web(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut body = registration("1.0");
    body["Name"] = json!("Chat <notifier>");
    body["Settings"][0]["Description"] = json!("Where ${Save} goes");
    body["Settings"][0]["Label"] = json!(r#"Chat "address" ${Save}"#);
    let extra = json!([
        {"Name": "Loud", "Type": "Boolean", "Description": "Ring"},
        {"Name": "Mode", "Type": "String", "Choices": ["a\"b", "c"]},
        {"Name": "Notes", "Type": "String", "Multiline": true},
        {"Name": "Rooms", "Type": "StringList"},
    ]);
    for setting in extra.as_array().expect("array") {
        body["Settings"]
            .as_array_mut()
            .expect("array")
            .push(setting.clone());
    }
    register(&f, &body).await;
    let mut quiet = registration("1.0");
    quiet["Id"] = json!("00000000000000000000000000000002");
    quiet["Name"] = json!("No settings");
    quiet["Settings"] = json!([]);
    register(&f, &quiet).await;

    let values = json!({"Token": "very-secret-token", "Url": "https://chat.example/hook"});
    let (status, _) = common::post(
        &f,
        "admin-token",
        &format!("/Plugins/{ID}/Configuration"),
        &values,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = common::get(&f, "erin-token", "/web/ConfigurationPages").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let pages = json(&f, "admin-token", "/web/ConfigurationPages").await;
    let name = format!("plugin-{ID}");
    assert_eq!(
        pages,
        json!([{
            "DisplayName": "Chat <notifier>",
            "EnableInMainMenu": false,
            "Name": name,
            "PluginId": ID,
        }]),
        "only plugins with settings"
    );
    let menu = json(
        &f,
        "admin-token",
        "/web/ConfigurationPages?enableInMainMenu=true",
    )
    .await;
    assert_eq!(menu, json!([]), "none in the main menu");

    let request = Request::get(format!(
        "/web/ConfigurationPage?name={}",
        name.to_uppercase()
    ))
    .body(Body::empty())
    .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "anonymous, the name in any case"
    );
    assert_eq!(response.headers()[header::CONTENT_TYPE], "text/html");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let page = String::from_utf8(bytes.to_vec()).expect("UTF-8");
    for expected in [
        r#"data-role="page""#,
        &format!(r#"data-controller="__plugin/{name}.js""#),
        &format!(r#"data-plugin-id="{ID}""#),
        "Chat &lt;notifier&gt;",
        r#"data-setting="Url" data-kind="String""#,
        r#"label="Chat &quot;address&quot; &#36;{Save}" type="text""#,
        r#"type="number" step="1" min="0" max="5""#,
        r#"type="password" autocomplete="new-password""#,
        "Where &#36;{Save} goes",
        "<span>${Save}</span>",
        r#"data-refused="${ErrorDefault}""#,
        r#"<input is="emby-checkbox" type="checkbox" id="setting-Loud" data-setting="Loud" data-kind="Boolean"/>"#,
        r#"<div class="fieldDescription checkboxFieldDescription">Ring</div>"#,
        r#"<option value="a&quot;b">a&quot;b</option>"#,
        r#"<textarea is="emby-textarea" id="setting-Notes" data-setting="Notes" data-kind="String""#,
        r#"data-setting="Rooms" data-kind="StringList""#,
    ] {
        assert!(page.contains(expected), "{expected} in {page}");
    }
    for value in ["very-secret-token", "chat.example"] {
        assert!(
            !page.contains(value),
            "no values in the anonymous page: {value}"
        );
    }
    let request = Request::get(format!("/web/ConfigurationPage?name={name}.js"))
        .body(Body::empty())
        .expect("request");
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.headers()[header::CONTENT_TYPE], "text/javascript");
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    assert!(
        String::from_utf8_lossy(&bytes).contains("updatePluginConfiguration"),
        "the controller"
    );
    let (status, _) = common::get(
        &f,
        "",
        "/web/ConfigurationPage?name=plugin-00000000000000000000000000000002",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no settings, no page");
    let (status, _) = common::get(
        &f,
        "",
        "/web/ConfigurationPage?name=plugin-00000000000000000000000000000002.js",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "nor a controller");
    let (status, _) = common::get(&f, "", "/web/ConfigurationPage").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no name");
}
