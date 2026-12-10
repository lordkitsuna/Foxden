//! The registered plugins (ADR 0061).

use jf_db::Database;
use jf_db::PluginImage;
use jf_db::PluginRegistration;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

fn registration(id: Uuid, name: &str, version: &str) -> PluginRegistration {
    PluginRegistration {
        id,
        name: name.to_owned(),
        version: version.to_owned(),
        description: "Posts to chat".to_owned(),
        overview: String::new(),
        owner: "someone".to_owned(),
        category: "Notifications".to_owned(),
        changelog: String::new(),
        settings_schema: json!([{"Name": "Url", "Type": "String"}]),
    }
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn register_again_keeps_configuration_image_and_state(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("database");
    let plugins = database.plugins();
    let id = Uuid::new_v4();
    let first = plugins
        .register(&registration(id, "chat", "1.0"))
        .await
        .expect("registered");
    assert_eq!(first.previous_version, None, "new");
    assert!(first.plugin.enabled && !first.plugin.has_image, "{first:?}");
    plugins
        .register(&registration(Uuid::new_v4(), "Archive", "2.0"))
        .await
        .expect("registered");
    let image = PluginImage {
        bytes: vec![1, 2, 3],
        content_type: "image/png".to_owned(),
    };
    assert!(
        plugins.set_image(id, &image).await.expect("image"),
        "exists"
    );
    let configuration = json!({"Url": "https://chat.example"});
    assert!(
        plugins
            .set_configuration(id, &configuration)
            .await
            .expect("set"),
        "exists"
    );
    assert!(
        plugins
            .set_enabled(id, "1.0", false)
            .await
            .expect("disabled"),
        "exists"
    );

    let again = plugins
        .register(&registration(id, "Chat", "1.1"))
        .await
        .expect("registered");
    assert_eq!(again.previous_version.as_deref(), Some("1.0"));
    assert_eq!(again.plugin.configuration, configuration, "kept");
    assert!(again.plugin.has_image && !again.plugin.enabled, "{again:?}");
    assert_eq!(plugins.image(id).await.expect("read"), Some(image));
    let names: Vec<String> = plugins
        .list()
        .await
        .expect("listed")
        .into_iter()
        .map(|plugin| plugin.name)
        .collect();
    assert_eq!(names, ["Archive", "Chat"], "by name");

    assert!(
        !plugins.set_enabled(id, "1.1", false).await.expect("query"),
        "already disabled"
    );
    assert!(
        !plugins
            .set_configuration(id, &configuration)
            .await
            .expect("set"),
        "unchanged"
    );
    assert!(
        !plugins.delete(id, Some("1.0")).await.expect("query"),
        "another version"
    );
    assert!(
        plugins.delete(id, Some("1.1")).await.expect("deleted"),
        "existed"
    );
    assert_eq!(plugins.get(id).await.expect("read"), None);
    assert!(!plugins.delete(id, None).await.expect("deleted"), "gone");
    assert!(
        !plugins.set_enabled(id, "1.1", true).await.expect("query"),
        "gone"
    );
}
